//! The Multiplexer window (`trace_core::mux`): bands in, a microstrip
//! diplexer or triplexer out: every port's response, isolation and delay,
//! the copper, a check in 3D and its correction.

use crate::antwin::card;
use crate::dividerwin::{file, put, save_board};
use eframe::egui::{self, Color32, Stroke};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::fem3d;
use trace_core::mux::{delays, Ask, Channel, Limits, Made, Run, S};

const METAL: Color32 = Color32::from_rgb(214, 150, 70);
const GREY: Color32 = Color32::from_rgb(138, 143, 152);
/// Each output's own.
const INK: [Color32; 3] = [
    Color32::from_rgb(60, 140, 230),
    Color32::from_rgb(235, 110, 50),
    Color32::from_rgb(26, 154, 122),
];

/// What the 3D solves found: each arm's own, and joined GHz and S.
type Solved = (Vec<Run>, Vec<f64>, Vec<S>);

enum Said {
    Made(Result<Box<Made>, String>),
    Solved(Result<Solved, String>),
}

struct Job {
    rx: mpsc::Receiver<Said>,
    stop: Arc<AtomicBool>,
    line: Arc<Mutex<String>>,
    what: &'static str,
}

/// A design and its response.
struct Shown {
    made: Made,
    f: Vec<f64>,
    s: Vec<S>,
    worst: Vec<[f64; 3]>,
    warnings: Vec<String>,
}

impl Shown {
    fn of(made: Made) -> Shown {
        let far = made.setup(0).sweep.last().copied().unwrap_or(1.0);
        let f: Vec<f64> = (1..=700).map(|i| far * f64::from(i) / 700.0).collect();
        let s = made.sweep(&f, true);
        Shown {
            worst: made.worst(&f, &s),
            warnings: made.warnings(),
            made,
            f,
            s,
        }
    }
}

pub struct MuxWindow {
    pub open: bool,
    ask: Ask,
    made: Option<Shown>,
    solved: Option<Solved>,
    job: Option<Job>,
    unknowns: usize,
    lim: Limits,
    starts: usize,
    note: Option<String>,
    to_3d: Option<(fem3d::Model, String, f64)>,
    go: bool,
}

impl Default for MuxWindow {
    fn default() -> Self {
        MuxWindow {
            open: false,
            ask: Ask::default(),
            made: None,
            solved: None,
            job: None,
            unknowns: 700_000,
            lim: Limits::default(),
            starts: 16,
            note: None,
            to_3d: None,
            go: false,
        }
    }
}

impl MuxWindow {
    /// `[LO/HI,LO/HI...]`: designed at once.
    pub fn open_spec(&mut self, spec: &str) {
        self.open = true;
        let l: Vec<Channel> = (spec.split(','))
            .filter_map(|b| {
                let (lo, hi) = b.split_once('/')?;
                Some(Channel {
                    lo: lo.parse().ok()?,
                    hi: hi.parse().ok()?,
                    order: 5,
                })
            })
            .collect();
        if l.len() > 1 {
            self.ask.bands = l;
        }
        self.go = true;
    }

    pub fn take_3d(&mut self) -> Option<(fem3d::Model, String, f64)> {
        self.to_3d.take()
    }

    fn listen(&mut self, ctx: &egui::Context) {
        let Some(j) = &self.job else {
            return;
        };
        match j.rx.try_recv() {
            Ok(said) => {
                self.job = None;
                match said {
                    Said::Made(Ok(m)) => {
                        self.made = Some(Shown::of(*m));
                        self.solved = None;
                    }
                    Said::Solved(Ok(s)) => self.solved = Some(s),
                    Said::Made(Err(e)) | Said::Solved(Err(e)) => self.note = Some(e),
                }
            }
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
            Err(_) => {
                self.job = None;
                self.note = Some("The work stopped unexpectedly.".into());
            }
        }
    }

    fn work(
        &mut self,
        ctx: &egui::Context,
        what: &'static str,
        f: impl FnOnce(&mut dyn FnMut(&str) -> bool) -> Said + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let line = Arc::new(Mutex::new(String::new()));
        let (s, l, c) = (stop.clone(), line.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = f(&mut |m: &str| {
                if let Ok(mut l) = l.lock() {
                    *l = m.to_string();
                }
                c.request_repaint();
                !s.load(Ordering::Relaxed)
            });
            let _ = tx.send(r);
            c.request_repaint();
        });
        self.note = None;
        self.job = Some(Job {
            rx,
            stop,
            line,
            what,
        });
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        self.listen(ctx);
        if !self.open {
            return;
        }
        if std::mem::take(&mut self.go) {
            let a = self.ask.clone();
            self.work(ctx, "Designing", move |_| {
                Said::Made(Made::design(&a).map(Box::new))
            });
        }
        let mut open = self.open;
        egui::Window::new("Diplexer and triplexer")
            .open(&mut open)
            .default_size([1040.0, 820.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(290.0);
                                self.asked(ui);
                            });
                            ui.vertical(|ui| {
                                ui.set_width(ui.available_width().max(420.0));
                                self.answer(ui, ctx);
                            });
                        });
                    });
            });
        self.open = open;
    }

    fn asked(&mut self, ui: &mut egui::Ui) {
        let busy = self.job.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            let a = &mut self.ask;
            let field = |ui: &mut egui::Ui, t: &str, v: &mut f64, by: f64, to: [f64; 2]| {
                ui.label(t);
                ui.add(
                    egui::DragValue::new(v)
                        .speed(by)
                        .range(to[0]..=to[1])
                        .max_decimals(4),
                );
                ui.end_row();
            };
            card(ui, "Bands", |ui| {
                egui::Grid::new("mx-bands").num_columns(4).show(ui, |ui| {
                    for t in ["", "From (GHz)", "To (GHz)", "Stubs"] {
                        ui.label(egui::RichText::new(t).weak());
                    }
                    ui.end_row();
                    for (i, b) in a.bands.iter_mut().enumerate() {
                        ui.colored_label(INK[i.min(2)], format!("Port {}", i + 2));
                        for v in [&mut b.lo, &mut b.hi] {
                            ui.add(
                                egui::DragValue::new(v)
                                    .speed(0.01)
                                    .range(0.0..=40.0)
                                    .max_decimals(4),
                            );
                        }
                        ui.add(egui::DragValue::new(&mut b.order).speed(0.05).range(1..=9));
                        ui.end_row();
                    }
                });
                ui.horizontal(|ui| {
                    if a.bands.len() < 3 && ui.button("Third band").clicked() {
                        let hi = a.bands.last().map_or(4.0, |b| b.hi);
                        a.bands.push(Channel {
                            lo: 1.25 * hi,
                            hi: 2.0 * hi,
                            order: 5,
                        });
                    }
                    if a.bands.len() > 2 && ui.button("Two bands").clicked() {
                        a.bands.truncate(2);
                    }
                });
                let t = "Lowest first. A band from 0 is a low-pass; the others stop everything under them down to DC.";
                ui.label(egui::RichText::new(t).weak());
            });
            card(ui, "Wanted", |ui| {
                egui::Grid::new("mx-want").num_columns(2).show(ui, |ui| {
                    field(ui, "Bands apart (dB)", &mut a.apart, 0.5, [10.0, 80.0]);
                    field(ui, "Over the last band (dB)", &mut a.over, 0.5, [0.0, 80.0]);
                    field(ui, "Ports (Ω)", &mut a.z0, 0.5, [25.0, 100.0]);
                    field(ui, "Narrowest strip (mm)", &mut a.thin, 0.01, [0.05, 2.0]);
                    field(ui, "Widest strip (mm)", &mut a.wide, 0.05, [0.5, 15.0]);
                    field(ui, "Finest gap (mm)", &mut a.gap, 0.005, [0.05, 1.0]);
                    field(ui, "Via (mm)", &mut a.via, 0.01, [0.1, 1.5]);
                });
            });
            card(ui, "Laminate", |ui| {
                egui::Grid::new("mx-sub").num_columns(2).show(ui, |ui| {
                    field(ui, "Permittivity", &mut a.sub.er, 0.01, [1.0, 12.0]);
                    field(ui, "Loss tangent", &mut a.sub.tand, 0.0001, [0.0, 0.1]);
                    field(ui, "Thickness (mm)", &mut a.sub.h, 0.005, [0.05, 5.0]);
                    field(ui, "Copper (mm)", &mut a.sub.t, 0.001, [0.0, 0.2]);
                    field(ui, "Roughness (µm)", &mut a.sub.rough, 0.05, [0.0, 10.0]);
                });
            });
        });
        ui.add_space(6.0);
        if let Some(j) = &self.job {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(j.what);
                if j.what != "Designing" && ui.button("Stop").clicked() {
                    j.stop.store(true, Ordering::Relaxed);
                }
            });
            if let Ok(l) = j.line.lock() {
                ui.label(egui::RichText::new(l.as_str()).weak());
            }
        } else if ui
            .add_sized([290.0, 32.0], egui::Button::new("Design"))
            .clicked()
        {
            self.go = true;
            ui.ctx().request_repaint();
        }
        if let Some(n) = &self.note {
            ui.colored_label(ui.visuals().warn_fg_color, n);
        }
        self.best(ui);
    }

    /// The limits to hold, and the search for the best worst case.
    fn best(&mut self, ui: &mut egui::Ui) {
        let mut go = false;
        let ready = self.job.is_none();
        let made = self.made.as_ref().filter(|m| m.made.ask == self.ask);
        let shares = made.map(|m| {
            m.made
                .share(&Limits {
                    etch: 0.0,
                    er: 0.0,
                    ..self.lim.clone()
                })
                .0
        });
        let bands = self.ask.bands.len();
        let l = &mut self.lim;
        let last = l.loss.last().copied().unwrap_or(1.6);
        l.loss.resize(bands, last);
        card(ui, "Worst case", |ui| {
            ui.add_enabled_ui(ready, |ui| {
                egui::Grid::new("mx-best").num_columns(2).show(ui, |ui| {
                    let mut field = |t: &str, v: &mut f64, by: f64, to: [f64; 2]| {
                        ui.label(t);
                        let d = egui::DragValue::new(v).speed(by).range(to[0]..=to[1]);
                        ui.add(d.max_decimals(3));
                        ui.end_row();
                    };
                    field("Return loss, least (dB)", &mut l.refl, 0.2, [3.0, 40.0]);
                    for (i, v) in l.loss.iter_mut().enumerate() {
                        field(
                            &format!("Loss to port {}, most (dB)", i + 2),
                            v,
                            0.02,
                            [0.05, 10.0],
                        );
                    }
                    field("Isolation, least (dB)", &mut l.apart, 0.5, [5.0, 80.0]);
                    let (mut slack, mut er) = (100.0 * l.slack, 100.0 * l.er);
                    field("Bands wider by (%)", &mut slack, 0.05, [0.0, 5.0]);
                    field("Strips' width ± (mm)", &mut l.etch, 0.001, [0.0, 0.1]);
                    field("Permittivity ± (%)", &mut er, 0.05, [0.0, 10.0]);
                    (l.slack, l.er) = (slack / 100.0, er / 100.0);
                    ui.label("Starts");
                    ui.add(egui::DragValue::new(&mut self.starts).range(1..=200));
                    ui.end_row();
                });
                if let Some(u) = shares {
                    let t = format!(
                        "This design's worst demand: {:.0} % of its limit.",
                        100.0 * u
                    );
                    ui.label(t);
                }
                let b = egui::Button::new("Search for the best worst case");
                go = ui.add_enabled(shares.is_some(), b).clicked();
            });
            let t = "Many starts, each pressed at its worst frequency and at every corner of the tolerances. Under 100 % every limit is held.";
            ui.label(egui::RichText::new(t).weak());
        });
        if let (true, Some(m)) = (go, &self.made) {
            let (m, lim, n) = (m.made.clone(), self.lim.clone(), self.starts);
            let ctx = ui.ctx().clone();
            self.work(&ctx, "Searching", move |p| {
                Said::Made(m.search(&lim, n, p).map(Box::new))
            });
        }
    }

    fn answer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(d) = self.made.take() else {
            ui.add_space(120.0);
            ui.vertical_centered(|ui| {
                let t = egui::RichText::new("Say the bands and press Design.");
                ui.label(t.weak().size(16.0));
            });
            return;
        };
        let m = &d.made;
        let n = m.arms.len() + 1;
        if m.ask != self.ask {
            let t = "The fields have changed: Design again to see it.";
            ui.label(egui::RichText::new(t).weak());
        }
        for w in &d.warnings {
            ui.colored_label(ui.visuals().warn_fg_color, format!("⚠ {w}"));
        }
        let seen = (self.solved.as_ref()).map(|(_, f, s)| m.worst(f, s));
        let late = m.phases(&d.f, &d.s);
        let solid = (self.solved.as_ref()).map(|(_, f, s)| m.phases(f, s));
        egui::Grid::new("mx-worst")
            .num_columns(8)
            .striped(true)
            .show(ui, |ui| {
                for t in [
                    "",
                    "Band",
                    "Reflection",
                    "Loss",
                    "Other outputs",
                    "In 3D",
                    "Delay",
                    "Phase off straight (3D)",
                ] {
                    ui.label(egui::RichText::new(t).weak());
                }
                ui.end_row();
                for (i, (b, w)) in m.ask.bands.iter().zip(&d.worst).enumerate() {
                    ui.colored_label(INK[i.min(2)], format!("Port {}", i + 2));
                    ui.label(format!("{:.2} to {:.2} GHz", b.lo, b.hi));
                    ui.label(format!("{:.1} dB", w[0]));
                    ui.label(format!("{:.2} dB", w[1]));
                    ui.label(format!("{:.0} dB down", w[2]));
                    ui.label(seen.as_ref().map_or("—".into(), |v| {
                        format!("{:.1}, {:.2}, {:.0} dB", v[i][0], v[i][1], v[i][2])
                    }));
                    ui.label(format!("{:.2} to {:.2} ns", late[i][0], late[i][1]));
                    let of = solid.as_ref();
                    let of = of.map_or(String::new(), |v| format!(" ({:.0}°)", v[i][2]));
                    ui.label(format!("{:.0}°{of}", late[i][2]));
                    ui.end_row();
                }
            });
        let db = |s: &S, i: usize, j: usize| {
            20.0 * s[i * n + j].re.hypot(s[i * n + j].im).max(1e-9).log10()
        };
        let curve = |f: &[f64], s: &[S], i: usize, j: usize| -> Vec<(f64, f64)> {
            f.iter().zip(s).map(|(f, s)| (*f, db(s, i, j))).collect()
        };
        let both = |i: usize, j: usize, name: String, ink: Color32| Curve {
            name,
            ink,
            line: curve(&d.f, &d.s, i, j),
            dots: (self.solved.as_ref()).map_or(vec![], |(_, f, s)| curve(f, s, i, j)),
        };
        card(ui, "From the common port (dB)", |ui| {
            let mut v = vec![both(0, 0, "S11".into(), GREY)];
            v.extend((1..n).map(|i| both(i, 0, format!("S{}1", i + 1), INK[i - 1])));
            chart(ui, &v, [-60.0, 0.0]);
        });
        card(ui, "Between the outputs (dB)", |ui| {
            let mut v = Vec::new();
            for i in 1..n {
                for j in 1..i {
                    let name = format!("S{}{}", i + 1, j + 1);
                    v.push(both(i, j, name, INK[(i + j - 3).min(2)]));
                }
            }
            chart(ui, &v, [-100.0, 0.0]);
        });
        card(ui, "Group delay, each in its band (ns)", |ui| {
            let v: Vec<Curve> = (m.ask.bands.iter().enumerate())
                .map(|(k, b)| Curve {
                    name: format!("Port {}", k + 2),
                    ink: INK[k.min(2)],
                    line: delays(
                        &d.f,
                        &d.s.iter().map(|s| s[(k + 1) * n]).collect::<Vec<_>>(),
                    )
                    .into_iter()
                    .filter(|p| p.0 >= b.lo && p.0 <= b.hi)
                    .collect(),
                    dots: vec![],
                })
                .collect();
            let most = v
                .iter()
                .flat_map(|c| &c.line)
                .fold(0.0, |m: f64, p| m.max(p.1));
            chart(ui, &v, [0.0, (most * 1.1).ceil().max(1.0)]);
        });
        card(ui, "Copper", |ui| drawing(ui, m));
        card(ui, "Sizes", |ui| {
            let rows = m.sizes();
            egui::Grid::new("mx-sizes")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for (k, v) in &rows {
                        ui.label(k);
                        ui.label(egui::RichText::new(v).monospace());
                        ui.end_row();
                    }
                });
            if ui.button("Copy").clicked() {
                let t: Vec<String> = rows.iter().map(|(k, v)| format!("{k}\t{v}")).collect();
                ui.ctx().copy_text(t.join("\n"));
            }
        });
        let busy = self.job.is_some();
        let mid = m.ask.bands.last().map_or(1.0, |b| b.hi);
        card(ui, "3D check", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Unknowns up to");
                ui.add(
                    egui::DragValue::new(&mut self.unknowns)
                        .range(100_000..=3_000_000)
                        .speed(1000.0),
                );
                let b = ui.add_enabled(!busy, egui::Button::new("Solve in 3D"));
                let t = "The full-wave field solver on this very copper: each band's filter alone, then joined at the junction. Its answers are the circles above. On more unknowns than said here if the finest gaps need them.";
                if b.on_hover_text(t).clicked() {
                    let (n, m) = (self.unknowns, m.clone());
                    self.work(ctx, "Solving in 3D", move |p| {
                        Said::Solved(m.solve_arms(n, &[], p, &mut |_, _| Ok(())).and_then(|r| {
                            let far = m.setup(0).sweep.last().copied().unwrap_or(1.0);
                            let f: Vec<f64> = (1..=160).map(|i| far * f64::from(i) / 160.0).collect();
                            let (s, _) = m.as_solved(&r, &f).ok_or("The field solver gave no answer.")?;
                            Ok((r, f, s))
                        }))
                    });
                }
                let can = !busy && self.solved.is_some();
                let b = ui.add_enabled(can, egui::Button::new("Correct by it"));
                let t = "Learns from the 3D answer what each strip really counts as, and sizes them all again.";
                if b.on_hover_text(t).clicked() {
                    if let Some((run, ..)) = self.solved.clone() {
                        let m = m.clone();
                        self.work(ctx, "Correcting", move |_| {
                            Said::Made(Ok(Box::new(m.corrected_by_arms(&[run]))))
                        });
                    }
                }
                let b = ui.add_enabled(!busy, egui::Button::new("Correct by a file…"));
                let t = "The same from a Touchstone file of this very copper, solved in HFSS or measured; port 1 the common one.";
                if b.on_hover_text(t).clicked() {
                    let p = rfd::FileDialog::new()
                        .add_filter("Touchstone", &[format!("s{n}p").as_str()])
                        .pick_file();
                    if let Some(p) = p {
                        let r = trace_core::touchstone::read(&p).and_then(|t| {
                            let s = trace_core::mux::from_network(&t, n)?;
                            Ok((m.clone(), t.f, s))
                        });
                        match r {
                            Ok(run) => {
                                let m = m.clone();
                                self.work(ctx, "Correcting", move |_| {
                                    Said::Made(Ok(Box::new(m.corrected(&[run]))))
                                });
                            }
                            Err(e) => self.note = Some(e),
                        }
                    }
                }
                if ui.button("Show the model").clicked() {
                    self.to_3d = Some((m.model(), m.label().into(), mid));
                }
            });
            if m.miss > 0.0 {
                ui.label(format!(
                    "Corrected: the calculation is within {:.3} of what was solved (S as a size, rms).",
                    m.miss
                ));
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Save as a board…").clicked() {
                self.note = save_board(&m.to_board(), "multiplexer.tracepcb").or(self.note.take());
            }
            if ui.button("HFSS script…").clicked() {
                if let Some(p) = file("HFSS script", "py", "multiplexer.py") {
                    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
                    self.note = Some(put(&p, &m.script(&stem).script));
                }
            }
            if ui.button("Touchstone…").clicked() {
                let ext = format!("s{n}p");
                if let Some(p) = file("Touchstone", &ext, &format!("multiplexer.{ext}")) {
                    let (f, s) = (self.solved.as_ref()).map_or((&d.f, &d.s), |s| (&s.1, &s.2));
                    self.note = Some(put(&p, &m.touchstone(f, s)));
                }
            }
        });
        // (A design that came meanwhile stays.)
        self.made.get_or_insert(d);
    }
}

struct Curve {
    name: String,
    ink: Color32,
    line: Vec<(f64, f64)>,
    dots: Vec<(f64, f64)>,
}

fn chart(ui: &mut egui::Ui, of: &[Curve], span: [f64; 2]) {
    ui.horizontal(|ui| {
        for c in of {
            ui.colored_label(c.ink, format!("— {}", c.name));
        }
        if of.iter().any(|c| !c.dots.is_empty()) {
            ui.label(egui::RichText::new("circles: in 3D").weak());
        }
    });
    let w = ui.available_width().clamp(300.0, 900.0);
    let (rect, at) = ui.allocate_exact_size(egui::vec2(w, 210.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let r = egui::Rect::from_min_max(
        rect.min + egui::vec2(36.0, 8.0),
        rect.max - egui::vec2(14.0, 20.0),
    );
    let far = (of.iter().flat_map(|c| &c.line)).fold(0.1, |m: f64, p| m.max(p.0));
    let x = |f: f64| r.left() + r.width() * (f / far) as f32;
    let y = |v: f64| {
        let v = v.clamp(span[0], span[1]);
        r.bottom() - r.height() * ((v - span[0]) / (span[1] - span[0])) as f32
    };
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let weak = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(11.0);
    for i in 0..=5 {
        let t = f64::from(i) / 5.0;
        let (v, f) = (span[0] + (span[1] - span[0]) * t, far * t);
        let line = [egui::pos2(r.left(), y(v)), egui::pos2(r.right(), y(v))];
        p.line_segment(line, grid);
        let q = egui::pos2(r.left() - 4.0, y(v));
        let (a, b) = (egui::Align2::RIGHT_CENTER, format!("{v:.1}"));
        p.text(q, a, b.trim_end_matches(".0"), font.clone(), weak);
        let line = [egui::pos2(x(f), r.top()), egui::pos2(x(f), r.bottom())];
        p.line_segment(line, grid);
        let align = match i {
            0 => egui::Align2::LEFT_TOP,
            5 => egui::Align2::RIGHT_TOP,
            _ => egui::Align2::CENTER_TOP,
        };
        let q = egui::pos2(x(f), r.bottom() + 3.0);
        p.text(q, align, format!("{f:.2} GHz"), font.clone(), weak);
    }
    for c in of {
        let line = c.line.iter().map(|(f, v)| egui::pos2(x(*f), y(*v)));
        let line = egui::Shape::line(line.collect(), Stroke::new(1.8_f32, c.ink));
        p.add(line);
        for (f, v) in &c.dots {
            p.circle_stroke(egui::pos2(x(*f), y(*v)), 2.4, Stroke::new(1.2_f32, c.ink));
        }
    }
    let Some(q) = at.hover_pos().filter(|q| r.contains(*q)) else {
        return;
    };
    let line = [egui::pos2(q.x, r.top()), egui::pos2(q.x, r.bottom())];
    p.line_segment(line, Stroke::new(1.0_f32, weak));
    let f = f64::from((q.x - r.left()) / r.width()) * far;
    let mut t = format!("{f:.3} GHz");
    for c in of {
        let near = (c.line.iter()).min_by(|a, b| (a.0 - f).abs().total_cmp(&(b.0 - f).abs()));
        if let Some(v) = near.filter(|v| (v.0 - f).abs() < 0.02 * far) {
            t += &format!("\n{}: {:.2}", c.name, v.1);
        }
    }
    at.on_hover_text(t);
}

fn drawing(ui: &mut egui::Ui, m: &Made) {
    let plan = m.plan();
    let f = plan.frame;
    let (w, h) = (f[2] - f[0], f[3] - f[1]);
    let wide = ui.available_width().min(900.0);
    let k = ((f64::from(wide) - 4.0) / w).min(380.0 / h) as f32;
    let size = egui::vec2(wide, h as f32 * k + 24.0);
    let (r, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter_at(r);
    let left = r.center().x - w as f32 * k / 2.0;
    let at = |x: f64, y: f64| {
        egui::pos2(
            left + (x - f[0]) as f32 * k,
            r.top() + 2.0 + (f[3] - y) as f32 * k,
        )
    };
    let quad = |q: &[f64; 4]| egui::Rect::from_two_pos(at(q[0], q[1]), at(q[2], q[3]));
    let weak = ui.visuals().weak_text_color();
    let line = Stroke::new(1.5_f32, weak);
    p.rect(quad(&f), 2.0, ui.visuals().extreme_bg_color, line);
    for q in &plan.top {
        p.rect_filled(quad(q), 0.0, METAL);
    }
    let hole = (m.ask.via / 2.0) as f32 * k;
    for v in &plan.vias {
        p.circle_filled(at(v[0], v[1]), hole.max(1.0), ui.visuals().extreme_bg_color);
    }
    let font = egui::FontId::proportional(12.0);
    for (i, (q, side)) in plan.ports.iter().enumerate() {
        let c = at(q[0], q[1]);
        // Beside its line, inside the board.
        let (a, by) = match (*side, q[0] < 0.0) {
            (true, true) => (egui::Align2::LEFT_BOTTOM, egui::vec2(3.0, -6.0)),
            (true, false) => (egui::Align2::RIGHT_BOTTOM, egui::vec2(-3.0, -6.0)),
            _ if i == 0 => (egui::Align2::LEFT_BOTTOM, egui::vec2(8.0, -3.0)),
            _ => (egui::Align2::LEFT_TOP, egui::vec2(8.0, 3.0)),
        };
        let t = if i == 0 {
            "common".to_string()
        } else {
            format!("port {}", i + 1)
        };
        p.text(c + by, a, t, font.clone(), ui.visuals().text_color());
    }
    p.text(
        egui::pos2(r.center().x, r.bottom()),
        egui::Align2::CENTER_BOTTOM,
        format!("{w:.0} × {h:.0} mm"),
        font,
        weak,
    );
}
