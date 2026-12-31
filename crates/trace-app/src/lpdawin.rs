//! The Log-periodic antenna window (`trace_core::lpda`): a band in, dipoles
//! on a board out: match, gain, beam and copper, and a check in 3D.

use crate::antwin::card;
use crate::dividerwin::{file, put, save_board};
use eframe::egui::{self, Color32, Stroke};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::fem3d;
use trace_core::lpda::{design, Ask, At, Made, Solved};

const BLUE: Color32 = Color32::from_rgb(60, 140, 230);
const ORANGE: Color32 = Color32::from_rgb(235, 110, 50);
const METAL: Color32 = Color32::from_rgb(214, 150, 70);
const UNDER: Color32 = Color32::from_rgb(70, 120, 185);

enum Said {
    Made(Result<(Box<Made>, Vec<At>), String>),
    Solved(Result<Solved, String>),
}

struct Job {
    rx: mpsc::Receiver<Said>,
    stop: Arc<AtomicBool>,
    line: Arc<Mutex<String>>,
    what: &'static str,
}

pub struct LpdaWindow {
    pub open: bool,
    ask: Ask,
    made: Option<(Made, Vec<At>)>,
    solved: Option<Solved>,
    /// Which of the frequencies the beam is shown at.
    look: usize,
    job: Option<Job>,
    unknowns: usize,
    note: Option<String>,
    to_3d: Option<(fem3d::Model, String, f64)>,
    go: bool,
}

impl Default for LpdaWindow {
    fn default() -> Self {
        LpdaWindow {
            open: false,
            ask: Ask::default(),
            made: None,
            solved: None,
            look: 0,
            job: None,
            unknowns: 450_000,
            note: None,
            to_3d: None,
            go: false,
        }
    }
}

impl LpdaWindow {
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
                        self.look = v.len() / 2;
                        self.made = Some((*m, v));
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
            let a = self.ask;
            self.work(ctx, "Designing", move |_| {
                Said::Made(design(&a).map(|m| {
                    let v = m.over(&m.sweep(m.points()));
                    (Box::new(m), v)
                }))
            });
        }
        let mut open = self.open;
        egui::Window::new("Log-periodic antenna")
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
                egui::Grid::new("lp-band").num_columns(2).show(ui, |ui| {
                    field(ui, "From (GHz)", &mut a.lo, 0.01, [0.03, 40.0]);
                    field(ui, "To (GHz)", &mut a.hi, 0.01, [0.05, 59.0]);
                    field(ui, "Port (Ω)", &mut a.z0, 0.5, [25.0, 150.0]);
                });
            });
            card(ui, "Shape", |ui| {
                egui::Grid::new("lp-shape").num_columns(2).show(ui, |ui| {
                    field(ui, "Tau", &mut a.tau, 0.002, [0.7, 0.97]);
                    field(ui, "Sigma", &mut a.sigma, 0.001, [0.03, 0.25]);
                    field(ui, "Dipole length / width", &mut a.slim, 0.5, [5.0, 200.0]);
                    field(ui, "Narrowest strip (mm)", &mut a.least, 0.01, [0.05, 5.0]);
                });
                let t = "Tau is each dipole's length over the one behind it, sigma their spacing over twice its length. Both up: more gain, a longer antenna.";
                ui.label(egui::RichText::new(t).weak());
            });
            card(ui, "Laminate", |ui| {
                egui::Grid::new("lp-sub").num_columns(2).show(ui, |ui| {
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
        if m.ask != self.ask {
            let t = "The fields have changed: Design again to see it.";
            ui.label(egui::RichText::new(t).weak());
        }
        for w in m.warnings() {
            ui.colored_label(ui.visuals().warn_fg_color, format!("⚠ {w}"));
        }
        let w = Made::worst(&v);
        let [long, wide] = m.size();
        ui.label(format!(
            "{} dipoles, {long:.0} × {wide:.0} mm. In the band: VSWR up to {:.2}, gain {:.1} to {:.1} dBi.",
            m.rods.len(),
            w[0],
            w[1],
            w[2]
        ));
        self.look = self.look.min(v.len().saturating_sub(1));
        card(ui, "Match (VSWR)", |ui| {
            let pts: Vec<(f64, f64)> = v.iter().map(|a| (a.f, a.vswr())).collect();
            let dots: Vec<(f64, f64)> = (self.solved.iter())
                .flat_map(|s| &s.s11)
                .map(|(f, s)| {
                    let r = s.re.hypot(s.im).min(0.999);
                    (*f, (1.0 + r) / (1.0 - r))
                })
                .collect();
            if let Some(i) = chart(ui, &pts, &dots, [1.0, 3.0], BLUE, self.look) {
                self.look = i;
            }
        });
        card(ui, "Gain ahead (dBi)", |ui| {
            let pts: Vec<(f64, f64)> = v.iter().map(|a| (a.f, a.gain)).collect();
            let top = (w[2] / 2.0).ceil() * 2.0;
            if let Some(i) = chart(ui, &pts, &[], [top - 10.0, top], ORANGE, self.look) {
                self.look = i;
            }
            let t = "Click a frequency to see the beam there.";
            ui.label(egui::RichText::new(t).weak());
        });
        if let Some(at) = v.get(self.look) {
            card(ui, &format!("Beam at {:.3} GHz", at.f), |ui| {
                beam(ui, &m, at)
            });
        }
        card(ui, "Copper", |ui| drawing(ui, &m));
        card(ui, "Sizes", |ui| {
            let rows = m.sizes();
            egui::Grid::new("lp-sizes")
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
                        .range(100_000..=2_000_000)
                        .speed(1000.0),
                );
                let b = ui.add_enabled(!busy, egui::Button::new("Solve in 3D"));
                let t = "The full-wave field solver on this very copper. The gain is worked out at the frequency chosen above.";
                if b.on_hover_text(t).clicked() {
                    let (n, m) = (self.unknowns, m.clone());
                    let at = v.get(self.look).map_or(mid, |a| a.f);
                    self.work(ctx, "Solving in 3D", move |p| {
                        Said::Solved(m.solve(n, at, p))
                    });
                }
                if ui.button("Show the model").clicked() {
                    self.to_3d = Some((m.model(), "Log-periodic antenna".into(), mid));
                }
            });
            if let Some(s) = &self.solved {
                ui.label(format!(
                    "In 3D: gain {:.1} dBi, front to back {:.1} dB; circles above are its match.",
                    s.gain, s.front_back
                ));
                if s.moved > 0.03 {
                    let t = "⚠ The mesh had not settled: allow more unknowns.";
                    ui.colored_label(ui.visuals().warn_fg_color, t);
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Save as a board…").clicked() {
                self.note = save_board(&m.to_board(), "log-periodic.tracepcb").or(self.note.take());
            }
            if ui.button("HFSS script…").clicked() {
                if let Some(p) = file("HFSS script", "py", "log-periodic.py") {
                    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
                    self.note = Some(put(&p, &m.script(&stem).script));
                }
            }
            if ui.button("Touchstone…").clicked() {
                if let Some(p) = file("Touchstone", "s1p", "log-periodic.s1p") {
                    let own = || v.iter().map(|a| (a.f, a.s11)).collect::<Vec<_>>();
                    let s = self.solved.as_ref().map_or_else(own, |s| s.s11.clone());
                    self.note = Some(put(&p, &m.touchstone(&s)));
                }
            }
        });
    }
}

/// One curve over the band, frequency in the logarithm: a click tells the
/// nearest point.
pub fn chart(
    ui: &mut egui::Ui,
    pts: &[(f64, f64)],
    dots: &[(f64, f64)],
    span: [f64; 2],
    ink: Color32,
    look: usize,
) -> Option<usize> {
    let w = ui.available_width().clamp(300.0, 900.0);
    let (rect, at) = ui.allocate_exact_size(egui::vec2(w, 170.0), egui::Sense::click());
    let p = ui.painter_at(rect);
    let r = egui::Rect::from_min_max(
        rect.min + egui::vec2(36.0, 8.0),
        rect.max - egui::vec2(14.0, 20.0),
    );
    let (fa, fb) = (pts.first()?.0, pts.last()?.0);
    let x = |f: f64| r.left() + r.width() * ((f / fa).ln() / (fb / fa).ln()) as f32;
    let y = |v: f64| {
        r.bottom()
            - r.height() * ((v.clamp(span[0], span[1]) - span[0]) / (span[1] - span[0])) as f32
    };
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let weak = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(11.0);
    for i in 0..=4 {
        let v = span[0] + (span[1] - span[0]) * f64::from(i) / 4.0;
        p.line_segment(
            [egui::pos2(r.left(), y(v)), egui::pos2(r.right(), y(v))],
            grid,
        );
        let q = egui::pos2(r.left() - 4.0, y(v));
        p.text(
            q,
            egui::Align2::RIGHT_CENTER,
            format!("{v:.1}"),
            font.clone(),
            weak,
        );
        let f = fa * (fb / fa).powf(f64::from(i) / 4.0);
        p.line_segment(
            [egui::pos2(x(f), r.top()), egui::pos2(x(f), r.bottom())],
            grid,
        );
        let align = match i {
            0 => egui::Align2::LEFT_TOP,
            4 => egui::Align2::RIGHT_TOP,
            _ => egui::Align2::CENTER_TOP,
        };
        let q = egui::pos2(x(f), r.bottom() + 3.0);
        p.text(q, align, format!("{f:.2} GHz"), font.clone(), weak);
    }
    if let Some((f, _)) = pts.get(look) {
        p.line_segment(
            [egui::pos2(x(*f), r.top()), egui::pos2(x(*f), r.bottom())],
            Stroke::new(1.5_f32, weak),
        );
    }
    let line = pts.iter().map(|(f, v)| egui::pos2(x(*f), y(*v))).collect();
    p.add(egui::Shape::line(line, Stroke::new(1.8_f32, ink)));
    for (f, v) in dots {
        p.circle_stroke(
            egui::pos2(x(*f), y(*v)),
            2.6,
            Stroke::new(1.3_f32, ui.visuals().text_color()),
        );
    }
    let q = at.hover_pos().filter(|q| r.contains(*q))?;
    let near = |q: egui::Pos2| {
        let d = |i: &usize| (x(pts[*i].0) - q.x).abs();
        (0..pts.len()).min_by(|a, b| d(a).total_cmp(&d(b)))
    };
    let i = near(q)?;
    let hit = at.clicked();
    at.on_hover_text(format!("{:.3} GHz: {:.2}", pts[i].0, pts[i].1));
    hit.then_some(i)
}

/// The beam in the board's plane and square to it, 10 dB a ring.
fn beam(ui: &mut egui::Ui, m: &Made, at: &At) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(270.0, 250.0), egui::Sense::hover());
        let p = ui.painter_at(rect);
        let (c, big) = (rect.center(), 110.0_f32);
        let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
        let weak = ui.visuals().weak_text_color();
        let font = egui::FontId::proportional(10.0);
        for i in 1..=3 {
            p.circle_stroke(c, big * i as f32 / 3.0, grid);
        }
        p.line_segment([c - egui::vec2(big, 0.0), c + egui::vec2(big, 0.0)], grid);
        p.line_segment([c - egui::vec2(0.0, big), c + egui::vec2(0.0, big)], grid);
        let q = c + egui::vec2(big + 2.0, 0.0);
        p.text(q, egui::Align2::LEFT_CENTER, "beam", font.clone(), weak);
        let top = m.cut(at, false, 0.0);
        for (across, ink) in [(false, BLUE), (true, ORANGE)] {
            let ring = (0..=180)
                .map(|i| {
                    let d = 2.0 * f64::from(i);
                    let r = ((m.cut(at, across, d) - top + 30.0) / 30.0).clamp(0.0, 1.05) as f32;
                    let t = d.to_radians() as f32;
                    c + egui::vec2(t.cos(), -t.sin()) * big * r
                })
                .collect();
            p.add(egui::Shape::line(ring, Stroke::new(1.8_f32, ink)));
        }
        ui.vertical(|ui| {
            ui.add_space(30.0);
            ui.colored_label(
                BLUE,
                format!("In the board's plane: {:.0}° wide", at.beam[0]),
            );
            ui.colored_label(ORANGE, format!("Square to it: {:.0}° wide", at.beam[1]));
            ui.label(format!("Gain {:.1} dBi", at.gain));
            ui.label(format!("Directivity {:.1} dBi", at.directivity));
            ui.label(format!("Efficiency {:.0} %", at.efficiency * 100.0));
            ui.label(format!("Front to back {:.1} dB", at.front_back));
            ui.label(format!("VSWR {:.2}", at.vswr()));
            ui.label(egui::RichText::new("10 dB from ring to ring").weak());
        });
    });
}

fn drawing(ui: &mut egui::Ui, m: &Made) {
    let f = m.frame();
    let (w, h) = (f[2] - f[0], f[3] - f[1]);
    let wide = ui.available_width().min(900.0);
    let k = ((f64::from(wide) - 4.0) / w).min(320.0 / h) as f32;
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
    let [top, under] = m.copper();
    for (of, ink) in [(under, UNDER), (top, METAL)] {
        for q in &of {
            // (No strip thinner than a pixel.)
            let mut q = quad(q);
            if q.width() < 1.0 {
                q = q.expand2(egui::vec2(0.5, 0.0));
            }
            p.rect_filled(q, 0.0, ink);
        }
    }
    let font = egui::FontId::proportional(12.0);
    let ink = ui.visuals().text_color();
    let c = at(f[2], 0.0) + egui::vec2(5.0, 0.0);
    p.text(
        c,
        egui::Align2::LEFT_CENTER,
        "port, beam →",
        font.clone(),
        ink,
    );
    p.text(
        egui::pos2(r.center().x, r.bottom()),
        egui::Align2::CENTER_BOTTOM,
        format!("{w:.0} × {h:.0} mm; gold: top copper, blue: bottom copper"),
        font,
        weak,
    );
}
