//! The Splitter and balun window (`trace_core::divider`): a band in, a
//! Wilkinson splitter or a Marchand balun out: sizes, copper, response, what
//! its resistors take, and a check in 3D.

use crate::antwin::card;
use eframe::egui::{self, Color32, Stroke};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::divider::{design, Ask, Kind, Made, CHIPS, S};
use trace_core::fem3d;

const COLORS: [Color32; 4] = [
    Color32::from_rgb(235, 110, 50),
    Color32::from_rgb(60, 140, 230),
    Color32::from_rgb(70, 175, 110),
    Color32::from_rgb(170, 110, 215),
];
const METAL: Color32 = Color32::from_rgb(214, 150, 70);
const PART: Color32 = Color32::from_rgb(60, 66, 80);

type Solved = Vec<(f64, S)>;
/// What 3D found, whether it settled, and the same copper with the resistors
/// that suit it better.
type Found = (Solved, bool, Option<Box<(Made, Solved)>>);

enum Said {
    Made(Box<Result<Made, String>>),
    Solved(Result<Found, String>),
}

struct Job {
    rx: mpsc::Receiver<Said>,
    stop: Arc<AtomicBool>,
    line: Arc<Mutex<String>>,
    what: &'static str,
}

pub struct DividerWindow {
    pub open: bool,
    ask: Ask,
    made: Option<Made>,
    solved: Option<Found>,
    job: Option<Job>,
    unknowns: usize,
    note: Option<String>,
    to_3d: Option<(fem3d::Model, String, f64)>,
    go: bool,
    then_solve: bool,
}

impl Default for DividerWindow {
    fn default() -> Self {
        DividerWindow {
            open: false,
            ask: Ask::new(Kind::Wilkinson),
            made: None,
            solved: None,
            job: None,
            unknowns: 150_000,
            note: None,
            to_3d: None,
            go: false,
            then_solve: false,
        }
    }
}

impl DividerWindow {
    /// `splitter|balun[:LO/HI[:UNKNOWNS]]`: designed at once, and solved in
    /// 3D when unknowns are given.
    pub fn open_spec(&mut self, spec: &str) {
        self.open = true;
        let v: Vec<&str> = spec.split(':').collect();
        if let Some(k) = Kind::ALL.iter().find(|k| k.0 == v[0]) {
            self.ask = Ask::new(k.1);
        }
        let band = v.get(1).and_then(|b| b.split_once('/'));
        if let Some((Ok(lo), Ok(hi))) = band.map(|(a, b)| (a.parse(), b.parse())) {
            (self.ask.lo, self.ask.hi) = (lo, hi);
        }
        if let Some(Ok(n)) = v.get(2).map(|n| n.parse()) {
            self.unknowns = n;
            self.then_solve = true;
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
                    Said::Made(m) => match *m {
                        Ok(m) => {
                            self.made = Some(m);
                            self.solved = None;
                            if std::mem::take(&mut self.then_solve) {
                                self.solve(ctx);
                            }
                        }
                        Err(e) => {
                            self.made = None;
                            self.note = Some(e);
                        }
                    },
                    Said::Solved(Ok(s)) => self.solved = Some(s),
                    Said::Solved(Err(e)) => self.note = Some(e),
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

    fn solve(&mut self, ctx: &egui::Context) {
        let Some(m) = self.made.clone() else {
            return;
        };
        let n = self.unknowns;
        self.work(ctx, "Solving in 3D", move |progress| {
            let n = n.max(m.enough());
            Said::Solved(fem3d::solve(&m.model(), &m.setup(n), progress).map(|sol| {
                let t = m.retuned(&sol);
                let better = (t.keys() != m.keys()).then(|| {
                    let s = t.solved(&sol);
                    Box::new((t, s))
                });
                (m.solved(&sol), sol.converged, better)
            }))
        });
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        self.listen(ctx);
        if !self.open {
            return;
        }
        if std::mem::take(&mut self.go) {
            let a = self.ask;
            self.work(ctx, "Designing", move |_| Said::Made(Box::new(design(&a))));
        }
        let mut open = self.open;
        egui::Window::new("Splitter and balun")
            .open(&mut open)
            .default_size([980.0, 720.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(300.0);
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
            card(ui, "Kind", |ui| {
                let was = a.kind;
                let mut now = was;
                for (_, k) in Kind::ALL {
                    ui.radio_value(&mut now, k, k.label());
                }
                if now != was {
                    *a = Ask {
                        sections: Ask::new(now).sections,
                        kind: now,
                        ..*a
                    };
                }
            });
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
            card(ui, "Band", |ui| {
                egui::Grid::new("div-band").num_columns(2).show(ui, |ui| {
                    field(ui, "From (GHz)", &mut a.lo, 0.01, [0.05, 50.0]);
                    field(ui, "To (GHz)", &mut a.hi, 0.01, [0.06, 60.0]);
                    field(ui, "Ports (Ω)", &mut a.z0, 0.5, [10.0, 150.0]);
                    ui.label("Sections");
                    ui.add(egui::DragValue::new(&mut a.sections).range(1..=6).speed(0.05));
                    ui.end_row();
                });
            });
            if a.kind.isolates() {
                card(ui, "Resistors", |ui| {
                    egui::ComboBox::from_label("Size")
                        .selected_text(CHIPS[a.chip].name)
                        .show_ui(ui, |ui| {
                            for (i, c) in CHIPS.iter().enumerate() {
                                ui.selectable_value(&mut a.chip, i, c.name);
                            }
                        });
                    egui::Grid::new("div-w").num_columns(2).show(ui, |ui| {
                        field(ui, "Into each arm (W)", &mut a.watts, 0.1, [0.001, 500.0]);
                    });
                    ui.label(
                        egui::RichText::new(
                            "Combining: with one input off, half of the other's power ends in the resistors.",
                        )
                        .weak(),
                    );
                });
            }
            card(ui, "Laminate", |ui| {
                egui::Grid::new("div-sub").num_columns(2).show(ui, |ui| {
                    field(ui, "Permittivity", &mut a.sub.er, 0.01, [1.0, 12.0]);
                    field(ui, "Loss tangent", &mut a.sub.tand, 0.0001, [0.0, 0.1]);
                    field(ui, "Thickness (mm)", &mut a.sub.h, 0.005, [0.05, 5.0]);
                    field(ui, "Copper (mm)", &mut a.sub.t, 0.001, [0.0, 0.2]);
                    field(ui, "Roughness (µm)", &mut a.sub.rough, 0.05, [0.0, 10.0]);
                    field(ui, "Narrowest (mm)", &mut a.least, 0.01, [0.05, 2.0]);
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
            .add_sized([300.0, 32.0], egui::Button::new("Design"))
            .clicked()
        {
            self.go = true;
            ui.ctx().request_repaint();
        }
        if let Some(n) = &self.note {
            ui.colored_label(ui.visuals().warn_fg_color, n);
        }
    }

    fn answer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(m) = self.made.clone() else {
            ui.add_space(120.0);
            ui.vertical_centered(|ui| {
                let t = egui::RichText::new("Say the band and press Design.");
                ui.label(t.weak().size(16.0));
            });
            return;
        };
        if m.ask != self.ask {
            let t = "The fields have changed: Design again to see it.";
            ui.label(egui::RichText::new(t).weak());
        }
        for w in m.warnings() {
            ui.colored_label(ui.visuals().warn_fg_color, format!("⚠ {w}"));
        }
        let solved = self.solved.as_ref().map(|s| &s.0);
        card(ui, "Response", |ui| {
            plot(ui, &m, solved);
            let w = m.worst();
            let t = if m.ask.kind.isolates() {
                format!(
                    "In the band: S11 up to {:.1} dB, S22 {:.1} dB, isolation at least {:.1} dB, loss up to {:.2} dB over the half.",
                    w[0], w[1], -w[2], w[3]
                )
            } else {
                format!(
                    "In the band: S11 up to {:.1} dB, loss up to {:.2} dB over the half; the outputs are opposite by the shape itself.",
                    w[0], w[3]
                )
            };
            ui.label(t);
        });
        card(ui, "Copper", |ui| drawing(ui, &m));
        card(ui, "Sizes", |ui| {
            let rows = m.sizes();
            egui::Grid::new("div-sizes")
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
        let mid = (m.ask.lo * m.ask.hi).sqrt();
        card(ui, "3D check", |ui| {
            ui.horizontal(|ui| {
                ui.label("Unknowns up to");
                ui.add(
                    egui::DragValue::new(&mut self.unknowns)
                        .range(30_000..=2_000_000)
                        .speed(1000.0),
                );
                let b = ui.add_enabled(!busy, egui::Button::new("Solve in 3D"));
                if b.on_hover_text(
                    "The full-wave field solver on this very copper, its resistors in place. It takes more unknowns than given when the copper's edges need them.",
                )
                .clicked()
                {
                    self.solve(ctx);
                }
                if ui.button("Show the model").clicked() {
                    self.to_3d = Some((m.real(), m.ask.kind.label().into(), mid));
                }
            });
            ui.horizontal(|ui| {
                let b = ui.add_enabled(
                    !busy && self.solved.is_some(),
                    egui::Button::new("Correct the sizes from it"),
                );
                let t = "Tunes the sizes again with what the 3D solve has beyond the design's own lines (corners, gaps, vias). Solve again after it; two or three rounds.";
                if b.on_hover_text(t).clicked() {
                    if let Some((s, ..)) = self.solved.take() {
                        self.made = Some(m.corrected(&s, 0.15));
                    }
                }
                let better = matches!(&self.solved, Some((_, _, Some(_))));
                if m.ask.kind.splits() {
                    let b = ui.add_enabled(
                        !busy && better,
                        egui::Button::new("Tune the resistors to it"),
                    );
                    let t = "Other resistors on the same copper, the best for the outputs' match and isolation. Each resistor is a port of the 3D solve, so nothing is solved again.";
                    if b.on_hover_text(t).clicked() {
                        if let Some((_, settled, Some(b))) = self.solved.take() {
                            let (m, s) = *b;
                            (self.made, self.solved) = (Some(m), Some((s, settled, None)));
                        }
                    }
                }
                let b = ui.add_enabled(!busy, egui::Button::new("From a .s3p…"));
                let t = "The same from HFSS's answer for this design, or a measurement of it";
                if b.on_hover_text(t).clicked() {
                    let p = rfd::FileDialog::new().add_filter("Touchstone", &["s3p"]);
                    if let Some(p) = p.pick_file() {
                        let s = trace_core::touchstone::read(&p)
                            .and_then(|n| trace_core::divider::from_network(&n));
                        match s {
                            Ok(s) => {
                                self.made = Some(m.corrected(&s, 0.15));
                                self.solved = None;
                            }
                            Err(e) => self.note = Some(e),
                        }
                    }
                }
            });
            if let Some((_, settled, _)) = &self.solved {
                if !settled {
                    let t = "⚠ The mesh had not settled: allow more unknowns.";
                    ui.colored_label(ui.visuals().warn_fg_color, t);
                }
            }
        });
        let word = m.ask.kind;
        let name = |ext: &str| {
            let k = Kind::ALL.iter().find(|k| k.1 == word).map_or("", |k| k.0);
            format!("{k}.{ext}")
        };
        ui.horizontal_wrapped(|ui| {
            if ui.button("Save as a board…").clicked() {
                self.note = save_board(&m.to_board(), &name("tracepcb")).or(self.note.take());
            }
            if ui.button("HFSS script…").clicked() {
                if let Some(p) = file("HFSS script", "py", &name("py")) {
                    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
                    let t = m.script(&stem, self.unknowns).script;
                    self.note = Some(put(&p, &t));
                }
            }
            if ui.button("Touchstone…").clicked() {
                if let Some(p) = file("Touchstone", "s3p", &name("s3p")) {
                    let t = match &self.solved {
                        Some((s, ..)) => m.touchstone(s),
                        None => m.touchstone(&m.own()),
                    };
                    self.note = Some(put(&p, &t));
                }
            }
        });
    }
}

/// What is plotted of S, dB, with its name.
fn curves(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Marchand => &["S11", "S21"],
        _ => &["S11", "S21", "S22", "S32"],
    }
}

fn dbs(s: &S) -> [f64; 4] {
    [s.s11, s.s21, s.s22, s.s32].map(|v| 20.0 * v.re.hypot(v.im).max(1e-9).log10())
}

fn plot(ui: &mut egui::Ui, m: &Made, solved: Option<&Solved>) {
    const LOW: f64 = -50.0;
    let w = ui.available_width().clamp(300.0, 900.0);
    let (rect, at) = ui.allocate_exact_size(egui::vec2(w, 260.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let r = egui::Rect::from_min_max(
        rect.min + egui::vec2(36.0, 8.0),
        rect.max - egui::vec2(10.0, 22.0),
    );
    let ends = m.setup(0).sweep;
    let (fa, fb) = (ends[0], ends[ends.len() - 1]);
    let x = |q: f64| r.left() + r.width() * ((q - fa) / (fb - fa)) as f32;
    let y = |d: f64| r.top() + r.height() * (d.clamp(LOW, 0.0) / LOW) as f32;
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let weak = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(11.0);
    p.rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(x(m.ask.lo), r.top()),
            egui::pos2(x(m.ask.hi), r.bottom()),
        ),
        0.0,
        COLORS[1].gamma_multiply(0.08),
    );
    for i in 0..=5 {
        let d = f64::from(-10 * i);
        p.line_segment(
            [egui::pos2(r.left(), y(d)), egui::pos2(r.right(), y(d))],
            grid,
        );
        p.text(
            egui::pos2(r.left() - 4.0, y(d)),
            egui::Align2::RIGHT_CENTER,
            format!("{d:.0}"),
            font.clone(),
            weak,
        );
        let q = fa + (fb - fa) * f64::from(i) / 5.0;
        p.line_segment(
            [egui::pos2(x(q), r.top()), egui::pos2(x(q), r.bottom())],
            grid,
        );
        let align = match i {
            0 => egui::Align2::LEFT_TOP,
            5 => egui::Align2::RIGHT_TOP,
            _ => egui::Align2::CENTER_TOP,
        };
        let t = format!("{q:.2} GHz");
        p.text(
            egui::pos2(x(q), r.bottom() + 3.0),
            align,
            t,
            font.clone(),
            weak,
        );
    }
    let names = curves(m.ask.kind);
    let design: Vec<(f64, [f64; 4])> = (0..=300)
        .map(|i| fa + (fb - fa) * f64::from(i) / 300.0)
        .map(|f| (f, dbs(&m.s(f))))
        .collect();
    let mut key = egui::pos2(r.left() + 8.0, r.bottom() - 6.0);
    for (k, name) in names.iter().enumerate() {
        let c = COLORS[k];
        let pts = design.iter().map(|(f, d)| egui::pos2(x(*f), y(d[k])));
        p.add(egui::Shape::line(pts.collect(), Stroke::new(1.8_f32, c)));
        for (f, s) in solved.into_iter().flatten() {
            p.circle_stroke(
                egui::pos2(x(*f), y(dbs(s)[k])),
                2.6,
                Stroke::new(1.3_f32, c),
            );
        }
        let big = egui::FontId::proportional(12.0);
        let q = p.text(key, egui::Align2::LEFT_BOTTOM, name, big, c);
        key.x = q.right() + 10.0;
    }
    if solved.is_some() {
        let t = "lines: design, circles: 3D";
        p.text(key, egui::Align2::LEFT_BOTTOM, t, font, weak);
    }
    if let Some(q) = at.hover_pos().filter(|q| r.contains(*q)) {
        let g = fa + (fb - fa) * f64::from((q.x - r.left()) / r.width());
        let d = dbs(&m.s(g));
        p.line_segment(
            [egui::pos2(q.x, r.top()), egui::pos2(q.x, r.bottom())],
            Stroke::new(1.0_f32, weak),
        );
        let mut t = format!("{g:.3} GHz");
        for (n, d) in names.iter().zip(d) {
            t += &format!("\n{n} {d:.2} dB");
        }
        at.on_hover_text(t);
    }
}

fn drawing(ui: &mut egui::Ui, m: &Made) {
    let s = m.plan();
    let f = s.frame;
    let (w, h) = (f[2] - f[0], f[3] - f[1]);
    let wide = ui.available_width().min(900.0);
    let k = ((f64::from(wide) - 4.0) / w).min(300.0 / h) as f32;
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
    p.rect(
        quad(&f),
        2.0,
        ui.visuals().extreme_bg_color,
        Stroke::new(1.5_f32, weak),
    );
    let blue = Color32::from_rgb(38, 80, 128);
    if let Some(q) = &s.window {
        p.rect_filled(quad(q), 0.0, blue);
    }
    for q in s.slots.iter().flatten() {
        p.rect_filled(quad(q), 0.0, blue);
    }
    for q in &s.under {
        p.rect_filled(quad(q), 0.0, ui.visuals().extreme_bg_color);
    }
    for q in &s.top {
        p.rect_filled(quad(q), 0.0, METAL);
    }
    let font = egui::FontId::proportional(11.0);
    for (q, d) in &s.vias {
        p.circle_filled(at(q[0], q[1]), *d as f32 / 2.0 * k, blue);
    }
    for (i, (q, _)) in s.resistors.iter().enumerate() {
        p.rect_filled(quad(q), 0.0, PART);
        let t = format!("R{}", i + 1);
        let c = quad(q).right_center() + egui::vec2(3.0, 0.0);
        p.text(c, egui::Align2::LEFT_CENTER, t, font.clone(), weak);
    }
    for (name, q, side) in &s.ports {
        let c = at(q[0], q[1]);
        let (off, align) = if *side {
            (egui::vec2(4.0, -8.0), egui::Align2::LEFT_BOTTOM)
        } else if q[1] > 0.0 {
            (egui::vec2(9.0, 3.0), egui::Align2::LEFT_TOP)
        } else {
            (egui::vec2(9.0, -3.0), egui::Align2::LEFT_BOTTOM)
        };
        let ink = ui.visuals().text_color();
        p.text(c + off, align, name, egui::FontId::proportional(12.0), ink);
    }
    let mut t = format!("{w:.1} × {h:.1} mm");
    if s.window.is_some() {
        t += "; blue: the window in the ground under it";
    } else if !s.slots.is_empty() {
        t += "; blue: the slots in the ground under it";
    }
    p.text(
        egui::pos2(r.center().x, r.bottom()),
        egui::Align2::CENTER_BOTTOM,
        t,
        egui::FontId::proportional(12.0),
        weak,
    );
}

pub fn file(what: &str, ext: &str, name: &str) -> Option<std::path::PathBuf> {
    rfd::FileDialog::new()
        .add_filter(what, &[ext])
        .set_file_name(name)
        .save_file()
}

pub fn put(p: &std::path::Path, text: &str) -> String {
    match std::fs::write(p, text) {
        Ok(()) => format!("Wrote {}", p.display()),
        Err(e) => format!("{}: {e}", p.display()),
    }
}

pub fn save_board(b: &trace_core::Board, name: &str) -> Option<String> {
    let p = rfd::FileDialog::new()
        .add_filter("Trace board", &["tracepcb"])
        .add_filter("Altium board", &["PcbDoc"])
        .set_file_name(name)
        .save_file()?;
    let done = if (p.extension().unwrap_or_default()).eq_ignore_ascii_case("PcbDoc") {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        trace_export::to_altium(b, &name)
            .map_err(|e| e.to_string())
            .and_then(|d| std::fs::write(&p, d).map_err(|e| e.to_string()))
    } else {
        trace_core::file::save(b, &p)
    };
    Some(match done {
        Ok(()) => format!("Wrote {}", p.display()),
        Err(e) => e,
    })
}
