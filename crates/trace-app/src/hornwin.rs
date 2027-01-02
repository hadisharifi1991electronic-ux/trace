//! The Quad-ridged horn window (`trace_core::qrhorn`): a band in, the horn's
//! sizes out, its match in seconds, and match and gain in 3D.

use crate::antwin::card;
use crate::dividerwin::{file, put};
use crate::lpdawin::chart;
use eframe::egui::{self, Color32, Stroke};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::fem3d;
use trace_core::qrhorn::{design, Ask, At, Gain, Made, Share, Solved};

const BLUE: Color32 = Color32::from_rgb(60, 140, 230);
const METAL: Color32 = Color32::from_rgb(214, 150, 70);
const WALL: Color32 = Color32::from_rgb(130, 140, 155);

enum Said {
    Made(Result<(Made, Vec<At>), String>),
    Solved(Result<Solved, String>),
    Gains(Result<Vec<Gain>, String>),
}

struct Job {
    rx: mpsc::Receiver<Said>,
    stop: Arc<AtomicBool>,
    line: Arc<Mutex<String>>,
    what: &'static str,
}

pub struct HornWindow {
    pub open: bool,
    ask: Ask,
    made: Option<(Made, Vec<At>)>,
    solved: Option<Solved>,
    gains: Vec<Gain>,
    job: Option<Job>,
    unknowns: usize,
    /// S11 in 3D up to here, and the gain there, GHz.
    top: f64,
    at: f64,
    note: Option<String>,
    to_3d: Option<(fem3d::Model, String, f64)>,
    go: bool,
}

impl Default for HornWindow {
    fn default() -> Self {
        HornWindow {
            open: false,
            ask: Ask::default(),
            made: None,
            solved: None,
            gains: Vec::new(),
            job: None,
            unknowns: 250_000,
            top: 2.0,
            at: 1.0,
            note: None,
            to_3d: None,
            go: false,
        }
    }
}

impl HornWindow {
    /// `[LO/HI]`: designed at once.
    pub fn open_spec(&mut self, spec: &str) {
        self.open = true;
        if let Some((Ok(lo), Ok(hi))) = (spec.split_once('/')).map(|(a, b)| (a.parse(), b.parse()))
        {
            (self.ask.lo, self.ask.hi) = (lo, hi);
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
                    Said::Made(Ok((m, v))) => {
                        self.made = Some((m, v));
                        self.solved = None;
                        self.gains.clear();
                    }
                    Said::Solved(Ok(s)) => self.solved = Some(s),
                    Said::Gains(Ok(g)) => {
                        self.gains
                            .retain(|o| g.iter().all(|n| (n.f - o.f).abs() > 1e-6));
                        self.gains.extend(g);
                        self.gains.sort_by(|a, b| a.f.total_cmp(&b.f));
                    }
                    Said::Made(Err(e)) | Said::Solved(Err(e)) | Said::Gains(Err(e)) => {
                        self.note = Some(e);
                    }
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
            let a = self.ask;
            self.work(ctx, "Designing", move |_| {
                Said::Made(design(&a).map(|m| {
                    let v = m.sweep(241);
                    (m, v)
                }))
            });
        }
        let mut open = self.open;
        egui::Window::new("Quad-ridged horn")
            .open(&mut open)
            .default_size([1000.0, 820.0])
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
            card(ui, "Band", |ui| {
                egui::Grid::new("qr-band").num_columns(2).show(ui, |ui| {
                    field(ui, "From (GHz)", &mut a.lo, 0.01, [0.05, 40.0]);
                    field(ui, "To (GHz)", &mut a.hi, 0.02, [0.1, 60.0]);
                    field(ui, "Port (Ω)", &mut a.z0, 0.5, [25.0, 150.0]);
                });
            });
            card(ui, "Horn", |ui| {
                egui::Grid::new("qr-horn").num_columns(2).show(ui, |ui| {
                    field(ui, "Mouth (mm)", &mut a.side, 1.0, [0.0, 5000.0]);
                    field(ui, "Length (mm)", &mut a.long, 1.0, [0.0, 5000.0]);
                    field(ui, "Walls (mm)", &mut a.wall, 0.05, [0.2, 20.0]);
                });
                let t = "0: half a wave at the band's low end. A tenth more matches better there.";
                ui.label(egui::RichText::new(t).weak());
            });
            card(ui, "Ridges", |ui| {
                egui::Grid::new("qr-ridge").num_columns(2).show(ui, |ui| {
                    field(ui, "Thickness (mm)", &mut a.ridge, 0.1, [0.5, 100.0]);
                    field(ui, "Tip (mm)", &mut a.tip, 0.05, [0.1, 50.0]);
                });
                let t = "Each ridge is cut at 45° down to its tip, so that all four meet with little between them.";
                ui.label(egui::RichText::new(t).weak());
            });
            card(ui, "Feed and cavity", |ui| {
                ui.checkbox(&mut a.coax, "Fed by coax, as it is built");
                if a.coax {
                    a.tip = a.tip.max(1.8);
                }
                egui::Grid::new("qr-feed").num_columns(2).show(ui, |ui| {
                    field(ui, "Absorber (mm)", &mut a.foam, 0.5, [0.0, 500.0]);
                });
                let t = "0.085 inch semi-rigid coax through a ridge, its wire across the gap: 3D then takes half the horn. Absorber on the cavity's back wall stops it ringing.";
                ui.label(egui::RichText::new(t).weak());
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
    }

    fn answer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some((m, v)) = self.made.clone() else {
            ui.add_space(120.0);
            ui.vertical_centered(|ui| {
                let t = egui::RichText::new("Say the band and press Design.");
                ui.label(t.weak().size(16.0));
            });
            return;
        };
        for w in m.warnings() {
            ui.colored_label(ui.visuals().warn_fg_color, format!("⚠ {w}"));
        }
        let worst = v.iter().map(|a| a.vswr()).fold(1.0, f64::max);
        let good = v.iter().filter(|a| a.vswr() < 2.5).count() as f64 / v.len().max(1) as f64;
        ui.label(format!(
            "VSWR under 2.5 over {:.0} % of the band, {worst:.1} at worst, by the quick calculation: a guide to the sizes, for 3D to check.",
            100.0 * good
        ));
        card(ui, "Match (VSWR)", |ui| {
            let pts: Vec<(f64, f64)> = v.iter().map(|a| (a.f, a.vswr())).collect();
            let dots: Vec<(f64, f64)> = (self.solved.iter())
                .flat_map(|s| &s.s11)
                .map(|(f, s)| {
                    let r = s.re.hypot(s.im).min(0.999);
                    (*f, (1.0 + r) / (1.0 - r))
                })
                .collect();
            chart(ui, &pts, &dots, [1.0, 5.0], BLUE, usize::MAX);
        });
        card(ui, "Cut along the horn", |ui| drawing(ui, &m));
        card(ui, "Sizes", |ui| {
            let rows = m.sizes();
            egui::Grid::new("qr-sizes")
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
        card(ui, "3D check", |ui| {
            ui.horizontal(|ui| {
                ui.label("Unknowns up to");
                ui.add(
                    egui::DragValue::new(&mut self.unknowns)
                        .range(60_000..=2_000_000)
                        .speed(1000.0),
                );
                if ui.button("Show the model").clicked() {
                    let model = m.model(Share::Whole, m.ask.lo);
                    let f = (m.ask.lo * m.ask.hi).sqrt();
                    self.to_3d = Some((model, "Quad-ridged horn".into(), f));
                }
            });
            let (n, to) = (self.unknowns, m.ask.lo * 1.05..=m.ask.hi);
            ui.horizontal(|ui| {
                ui.label("Match up to (GHz)");
                let d = egui::DragValue::new(&mut self.top).range(to.clone());
                ui.add(d.speed(0.02));
                let b = ui.add_enabled(!busy, egui::Button::new("Solve the match"));
                let t = "The full-wave field solver on a quarter of this horn (half with a coax), one piece of the band after the other. The higher, the longer: above ten times the low end it takes an hour or more.";
                if b.on_hover_text(t).clicked() {
                    let (m, top) = (m.clone(), self.top);
                    self.work(ctx, "Solving the match in 3D", move |p| {
                        Said::Solved(m.solve(n, &m.bands(top), p))
                    });
                }
            });
            ui.horizontal(|ui| {
                ui.label("Gain at (GHz)");
                let d = egui::DragValue::new(&mut self.at).range(to);
                ui.add(d.speed(0.02));
                if (ui.add_enabled(!busy, egui::Button::new("Solve the gain"))).clicked() {
                    let (m, at) = (m.clone(), self.at);
                    self.work(ctx, "Solving the gain in 3D", move |p| {
                        Said::Gains(m.gains(n, &[at], p))
                    });
                }
            });
            if let Some(s) = &self.solved {
                ui.label("The circles above are the match in 3D.");
                if s.moved > 0.05 {
                    let t = "⚠ The mesh had not settled: allow more unknowns.";
                    ui.colored_label(ui.visuals().warn_fg_color, t);
                }
            }
            for g in &self.gains {
                let w = g.beam.map(|b| b.map_or("–".into(), |b| format!("{b:.0}°")));
                ui.label(format!(
                    "{:.3} GHz: {:.1} dBi, beam {} in the field's plane, {} square to it",
                    g.f, g.gain, w[0], w[1]
                ));
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("HFSS script…").clicked() {
                if let Some(p) = file("HFSS script", "py", "horn.py") {
                    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
                    self.note = Some(put(&p, &m.script(&stem, f64::INFINITY).script));
                }
            }
            if ui.button("Ridge profile…").clicked() {
                if let Some(p) = file("CSV", "csv", "ridge.csv") {
                    self.note = Some(put(&p, &m.profile()));
                }
            }
            if ui.button("Touchstone…").clicked() {
                if let Some(p) = file("Touchstone", "s1p", "horn.s1p") {
                    let own = || v.iter().map(|a| (a.f, a.s11)).collect::<Vec<_>>();
                    let s = self.solved.as_ref().map_or_else(own, |s| s.s11.clone());
                    self.note = Some(put(&p, &m.touchstone(&s)));
                }
            }
        });
    }
}

/// The horn cut along its middle: walls, two ridges, cavity, pin.
fn drawing(ui: &mut egui::Ui, m: &Made) {
    let (a, d) = (&m.ask, &m.dials);
    let (w, h) = (a.long + d.depth + a.wall, a.side + 2.0 * a.wall);
    let wide = ui.available_width().min(900.0);
    let k = ((f64::from(wide) - 8.0) / w).min(340.0 / h);
    let size = egui::vec2(wide, (h * k) as f32 + 28.0);
    let (r, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter_at(r);
    let left = r.center().x - (w * k) as f32 / 2.0;
    let mid = r.top() + 4.0 + (h * k) as f32 / 2.0;
    let at = |z: f64, y: f64| {
        egui::pos2(
            left + ((z + d.depth + a.wall) * k) as f32,
            mid - (y * k) as f32,
        )
    };
    let least = (a.wall * k).max(1.5) as f32;
    for up in [1.0, -1.0] {
        // Between neighbouring outlines the ridge is a convex piece.
        const N: usize = 80;
        let z = |i: usize| a.long * i as f64 / N as f64;
        for i in 0..N {
            let (p0, p1) = (z(i), z(i + 1));
            let quad = vec![
                at(p0, up * m.half_gap(p0)),
                at(p1, up * m.half_gap(p1)),
                at(p1, up * m.half_side(p1)),
                at(p0, up * m.half_side(p0)),
            ];
            p.add(egui::Shape::convex_polygon(
                quad,
                METAL,
                Stroke::new(1.0_f32, METAL),
            ));
        }
        let t = d.throat / 2.0;
        let wall = [
            at(-d.depth, 0.0),
            at(-d.depth, up * t),
            at(0.0, up * t),
            at(a.long, up * a.side / 2.0),
        ];
        let ink = Stroke::new(least, WALL);
        p.add(egui::Shape::line(wall.to_vec(), ink));
    }
    let ink = ui.visuals().text_color();
    let g = m.half_gap(d.feed);
    let (lo, hi) = (at(d.feed, -g), at(d.feed, g));
    p.circle_filled(lo + (hi - lo) / 2.0, 3.5, BLUE);
    let font = egui::FontId::proportional(12.0);
    p.text(
        egui::pos2(r.center().x, r.bottom()),
        egui::Align2::CENTER_BOTTOM,
        format!(
            "{:.0} mm long, mouth {:.0} mm; blue: the feed, beam to the right",
            a.long + d.depth,
            a.side
        ),
        font,
        ink,
    );
}
