//! The window of couplers: `trace_core::coupler`, two striplines drifting
//! apart, `trace_core::hybrid`, branch-line and ring, and `trace_core::reflectless`, a band-pass
//! that keeps what it rejects. Sizes, copper, response, a check in 3D.

use crate::antwin::card;
use eframe::egui::{self, Color32, Stroke};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::coupler::{self, db};
use trace_core::divider::CHIPS;
use trace_core::fem3d;
use trace_core::filter_line::Sub;
use trace_core::hybrid;
use trace_core::realparts::Kit;
use trace_core::reflectless::{self, What};

const COLORS: [Color32; 5] = [
    Color32::from_rgb(235, 110, 50),
    Color32::from_rgb(60, 140, 230),
    Color32::from_rgb(70, 175, 110),
    Color32::from_rgb(170, 110, 215),
    Color32::from_rgb(130, 135, 145),
];
const METAL: Color32 = Color32::from_rgb(214, 150, 70);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    Coupler,
    Hybrid(hybrid::Kind),
    Filter,
}

#[derive(Clone)]
enum Made {
    Coupler(coupler::Made),
    Hybrid(hybrid::Made),
    Filter(reflectless::Made),
}

/// A response: at each frequency its curves, dB.
type Curves = Vec<(f64, Vec<f64>)>;

enum Solved {
    Coupler(Vec<(f64, coupler::S)>, bool),
    Hybrid(Vec<(f64, hybrid::S)>, bool),
    Filter(reflectless::Raw, bool),
}

enum Said {
    Made(Box<Result<Made, String>>),
    Solved(Result<Solved, String>),
    Fitted(Box<Made>),
}

struct Job {
    rx: mpsc::Receiver<Said>,
    stop: Arc<AtomicBool>,
    line: Arc<Mutex<String>>,
    what: &'static str,
}

pub struct CouplerWindow {
    pub open: bool,
    which: Which,
    coupler: coupler::Ask,
    hybrid: hybrid::Ask,
    filter: reflectless::Ask,
    /// The makers' parts it is to be made of, and the size they were read
    /// for; their ends and solder in the 3D solve too.
    kit: Option<(Arc<Kit>, usize)>,
    solder: bool,
    made: Option<Made>,
    solved: Option<Arc<Solved>>,
    job: Option<Job>,
    unknowns: usize,
    note: Option<String>,
    to_3d: Option<(fem3d::Model, String, f64)>,
    go: bool,
}

impl Default for CouplerWindow {
    fn default() -> Self {
        CouplerWindow {
            open: false,
            which: Which::Coupler,
            coupler: Default::default(),
            hybrid: hybrid::Ask::new(hybrid::Kind::Branch),
            filter: Default::default(),
            kit: None,
            solder: true,
            made: None,
            solved: None,
            job: None,
            unknowns: 300_000,
            note: None,
            to_3d: None,
            go: false,
        }
    }
}

impl Made {
    fn which(&self) -> Which {
        match self {
            Made::Coupler(_) => Which::Coupler,
            Made::Hybrid(m) => Which::Hybrid(m.ask.kind),
            Made::Filter(_) => Which::Filter,
        }
    }

    fn names(&self) -> &'static [&'static str] {
        match self {
            Made::Coupler(_) => &[
                "Coupled, forward",
                "Coupled, reverse",
                "Through",
                "Isolated",
                "S11",
            ],
            Made::Hybrid(_) => &["S11", "S21", "S31", "S41", "S32"],
            Made::Filter(_) => &["S11", "S21", "S22"],
        }
    }

    fn own(&self) -> Curves {
        match self {
            Made::Coupler(m) => of_coupler(&m.own()),
            Made::Hybrid(m) => of_hybrid(&m.own()),
            Made::Filter(m) => of_filter(&m.alone()),
        }
    }

    fn sizes(&self) -> Vec<(String, String)> {
        match self {
            Made::Coupler(m) => m.sizes(),
            Made::Hybrid(m) => m.sizes(),
            Made::Filter(m) => m.sizes(),
        }
    }

    fn warnings(&self) -> Vec<String> {
        match self {
            Made::Coupler(m) => m.warnings(),
            Made::Hybrid(m) => m.warnings(),
            Made::Filter(m) => m.warnings(),
        }
    }

    /// In a sentence, of S found in 3D or its own.
    fn told(&self, solved: Option<&Solved>) -> String {
        match self {
            Made::Coupler(m) => {
                let w = match solved {
                    Some(Solved::Coupler(s, _)) => m.worst(s),
                    _ => m.worst(&m.own()),
                };
                let mut t = format!(
                    "In the band: coupling {:.2} to {:.2} dB, loss up to {:.2} dB",
                    w[0], w[1], w[2]
                );
                if solved.is_some() {
                    t += &format!(
                        ", directivity at least {:.1} dB, S11 up to {:.1} dB",
                        w[3], w[4]
                    );
                }
                t + "."
            }
            Made::Hybrid(m) => {
                let w = match solved {
                    Some(Solved::Hybrid(s, _)) => m.worst(s),
                    _ => m.worst(&m.own()),
                };
                format!(
                    "In the band: sends back {:.1} dB at most, isolation {:.1} dB, halves within {:.2} dB and {:.1}°, loss up to {:.2} dB.",
                    w[0], -w[1], w[2], w[3], w[4]
                )
            }
            Made::Filter(m) => {
                let s = match solved {
                    Some(Solved::Filter(r, _)) => m.filled(r),
                    _ => m.alone(),
                };
                let (w, [ripple, far]) = (m.worst(&s), m.flatness(&s));
                format!(
                    "It sends back {:.1} dB at most from {:.3} to {:.3} GHz, passes {:.3} to {:.3} GHz, {:.2} dB down. Flat within {ripple:.2} dB over six tenths of that; {far:.1} dB at most well beyond.",
                    w[0],
                    0.1 * m.ask.f0,
                    3.0 * m.ask.f0,
                    w[2],
                    w[3],
                    w[1]
                )
            }
        }
    }
}

fn of_coupler(s: &[(f64, coupler::S)]) -> Curves {
    (s.iter())
        .map(|(f, s)| (*f, [s.s31, s.s42, s.s21, s.s41, s.s11].map(db).to_vec()))
        .collect()
}

fn of_hybrid(s: &[(f64, hybrid::S)]) -> Curves {
    let at = [(0, 0), (1, 0), (2, 0), (3, 0), (2, 1)];
    (s.iter())
        .map(|(f, s)| (*f, at.map(|(i, k)| db(s[i][k])).to_vec()))
        .collect()
}

fn of_filter(s: &[(f64, reflectless::S)]) -> Curves {
    (s.iter()).map(|(f, s)| (*f, s.map(db).to_vec())).collect()
}

impl CouplerWindow {
    /// `coupler|branch-line|ring|filter`: designed at once.
    pub fn open_spec(&mut self, spec: &str) {
        self.open = true;
        let hybrid = hybrid::Kind::ALL.iter().find(|k| k.0 == spec);
        self.which = match hybrid {
            Some(k) => Which::Hybrid(k.1),
            None if spec == "filter" => Which::Filter,
            None => Which::Coupler,
        };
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
                    Said::Made(m) => {
                        self.solved = None;
                        match *m {
                            Ok(m) => self.made = Some(m),
                            Err(e) => (self.made, self.note) = (None, Some(e)),
                        }
                    }
                    Said::Fitted(m) => self.made = Some(*m),
                    Said::Solved(Ok(s)) => self.solved = Some(Arc::new(s)),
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

    fn solve(&mut self, ctx: &egui::Context, m: Made) {
        let n = self.unknowns;
        self.work(ctx, "Solving in 3D", move |progress| {
            Said::Solved(match m {
                Made::Coupler(m) => m.solve(n, progress).map(|(s, ok)| Solved::Coupler(s, ok)),
                Made::Hybrid(m) => fem3d::solve(&m.model(), &m.setup(n), progress)
                    .map(|s| Solved::Hybrid(m.solved(&s), s.converged)),
                Made::Filter(m) => fem3d::solve(&m.model(), &m.setup(n), progress)
                    .map(|s| Solved::Filter(m.raw(&s), s.converged)),
            })
        });
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        self.listen(ctx);
        if !self.open {
            return;
        }
        if std::mem::take(&mut self.go) {
            let (w, c, f) = (self.which, self.coupler, self.filter);
            if let Which::Hybrid(k) = w {
                self.hybrid_is(k);
            }
            let h = self.hybrid;
            let (kit, solder) = (self.kit.as_ref().map(|k| k.0.clone()), self.solder);
            self.work(ctx, "Designing", move |_| {
                Said::Made(Box::new(match w {
                    Which::Coupler => coupler::design(&c).map(Made::Coupler),
                    Which::Hybrid(_) => hybrid::design(&h).map(Made::Hybrid),
                    Which::Filter => reflectless::design_of(&f, kit).map(|m| {
                        Made::Filter(reflectless::Made {
                            soldered: solder,
                            ..m
                        })
                    }),
                }))
            });
        }
        let mut open = self.open;
        egui::Window::new("Couplers, hybrids and reflectionless filter")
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

    /// Another sort of hybrid: other laminate, other band.
    fn hybrid_is(&mut self, k: hybrid::Kind) {
        let was = self.hybrid.kind;
        self.hybrid = if was.wide() == k.wide() {
            hybrid::Ask {
                kind: k,
                ..self.hybrid
            }
        } else {
            hybrid::Ask::new(k)
        };
    }

    fn asked(&mut self, ui: &mut egui::Ui) {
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
        let laminate = |ui: &mut egui::Ui, s: &mut Sub, h: &str| {
            card(ui, "Laminate", |ui| {
                egui::Grid::new("cpl-sub").num_columns(2).show(ui, |ui| {
                    field(ui, "Permittivity", &mut s.er, 0.01, [1.0, 12.0]);
                    field(ui, "Loss tangent", &mut s.tand, 0.0001, [0.0, 0.1]);
                    field(ui, h, &mut s.h, 0.005, [0.05, 10.0]);
                    field(ui, "Copper (mm)", &mut s.t, 0.001, [0.0, 0.2]);
                    field(ui, "Roughness (µm)", &mut s.rough, 0.05, [0.0, 10.0]);
                });
            });
        };
        ui.add_enabled_ui(self.job.is_none(), |ui| {
            card(ui, "Kind", |ui| {
                let w = &mut self.which;
                ui.radio_value(w, Which::Coupler, "Directional coupler, wide band");
                for (_, k) in hybrid::Kind::ALL {
                    ui.radio_value(w, Which::Hybrid(k), k.label());
                }
                ui.radio_value(w, Which::Filter, "Reflectionless band-pass");
            });
            if self.which == Which::Coupler {
                let a = &mut self.coupler;
                card(ui, "Coupler", |ui| {
                    egui::Grid::new("cpl-ask").num_columns(2).show(ui, |ui| {
                        field(ui, "From (GHz)", &mut a.lo, 0.01, [0.05, 50.0]);
                        field(ui, "To (GHz)", &mut a.hi, 0.05, [0.06, 60.0]);
                        field(ui, "Coupling (dB down)", &mut a.couple, 0.1, [8.0, 40.0]);
                        field(ui, "Ports (Ω)", &mut a.z0, 0.5, [20.0, 120.0]);
                        field(ui, "Length (mm, 0 auto)", &mut a.len, 0.5, [0.0, 500.0]);
                        field(ui, "Ports apart (mm)", &mut a.apart, 0.1, [5.0, 60.0]);
                        field(ui, "Lines part at (°)", &mut a.lean, 0.5, [10.0, 70.0]);
                        field(ui, "Teeth, deep (mm)", &mut a.teeth, 0.01, [0.0, 2.0]);
                    });
                    let t = "Reads the wave each way: one coupled port for the forward, one for the reverse.";
                    ui.label(egui::RichText::new(t).weak());
                });
                laminate(ui, &mut a.sub, "Between planes (mm)");
            } else if let Which::Hybrid(k) = self.which {
                self.hybrid_is(k);
                let a = &mut self.hybrid;
                card(ui, "Hybrid", |ui| {
                    egui::Grid::new("hyb-ask").num_columns(2).show(ui, |ui| {
                        field(ui, "From (GHz)", &mut a.lo, 0.01, [0.05, 50.0]);
                        field(ui, "To (GHz)", &mut a.hi, 0.01, [0.06, 60.0]);
                        field(ui, "Ports (Ω)", &mut a.z0, 0.5, [20.0, 120.0]);
                        if k == hybrid::Kind::Branch {
                            ui.label("Branches");
                            ui.add(egui::DragValue::new(&mut a.branches).range(2..=4).speed(0.05));
                            ui.end_row();
                        }
                        field(ui, "Isolation wanted (dB)", &mut a.iso, 0.5, [10.0, 40.0]);
                        if k.wide() {
                            ui.label("Sections");
                            ui.horizontal(|ui| {
                                ui.selectable_value(&mut a.branches, 1, "1");
                                ui.selectable_value(&mut a.branches, 3, "3, wider");
                            });
                            ui.end_row();
                            field(ui, "Between strips (mm)", &mut a.mid, 0.001, [0.02, 2.0]);
                        }
                        field(ui, "Narrowest line (mm)", &mut a.least, 0.01, [0.05, 2.0]);
                        field(ui, "Ports' lines (mm)", &mut a.feed, 0.1, [2.0, 60.0]);
                    });
                    let t = match k {
                        hybrid::Kind::Branch => "Port 1's power leaves at 2 and 3, a quarter turn apart; 4 hears nothing.",
                        hybrid::Kind::Ring => "Port 1 gives 2 and 3 alike, port 4 gives them opposite; 1 and 4 do not hear each other.",
                        hybrid::Kind::Wide90 => "Strips over each other between two planes: port 1's power leaves at 2 and 3, a quarter turn apart, over an octave and more; 4 hears nothing.",
                        hybrid::Kind::Wide180 => "The 90° one with a phase shifter after it: port 1 gives 2 and 3 alike, port 4 gives them opposite, over an octave.",
                    };
                    ui.label(egui::RichText::new(t).weak());
                });
                let h = if k.wide() {
                    "Between planes (mm)"
                } else {
                    "Thickness (mm)"
                };
                laminate(ui, &mut a.sub, h);
            } else {
                let a = &mut self.filter;
                card(ui, "Band-pass", |ui| {
                    egui::Grid::new("rfl-ask").num_columns(2).show(ui, |ui| {
                        field(ui, "Middle (GHz)", &mut a.f0, 0.01, [0.01, 20.0]);
                        field(ui, "3 dB width (GHz)", &mut a.band, 0.01, [0.001, 20.0]);
                        field(ui, "Ports (Ω)", &mut a.z0, 0.5, [10.0, 150.0]);
                        ui.label("Top");
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut a.flat, true, "Flat")
                                .on_hover_text("14 parts a section, 14.5 dB beyond the band each");
                            ui.selectable_value(&mut a.flat, false, "Round")
                                .on_hover_text("6 parts a section");
                        });
                        ui.end_row();
                        ui.label("Sections");
                        ui.add(egui::DragValue::new(&mut a.sections).range(1..=6).speed(0.05));
                        ui.end_row();
                    });
                });
                card(ui, "Parts", |ui| {
                    egui::ComboBox::from_label("Size")
                        .selected_text(CHIPS[a.chip].name)
                        .show_ui(ui, |ui| {
                            for (i, c) in CHIPS.iter().enumerate() {
                                ui.selectable_value(&mut a.chip, i, c.name);
                            }
                        });
                    egui::Grid::new("rfl-parts").num_columns(2).show(ui, |ui| {
                        field(ui, "Inductors' Q", &mut a.ql, 0.5, [2.0, 1000.0]);
                        field(ui, "Capacitors' Q", &mut a.qc, 1.0, [2.0, 5000.0]);
                        field(ui, "Their C (pF)", &mut a.cp, 0.005, [0.0, 5.0]);
                        field(ui, "Their L (nH)", &mut a.esl, 0.01, [0.0, 5.0]);
                    });
                    ui.separator();
                    if self.kit.as_ref().is_some_and(|k| k.1 != a.chip) {
                        self.kit = None;
                    }
                    ui.horizontal(|ui| {
                        let t = "Add real parts…";
                        let tip = "A folder of a maker's .s2p files, one a value: coils, capacitors and resistors, one series after the other";
                        if ui.button(t).on_hover_text(tip).clicked() {
                            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                let mut k = (self.kit.as_ref())
                                    .map_or(Kit::default(), |k| (*k.0).clone());
                                match k.add(&d, CHIPS[a.chip].name) {
                                    Ok(_) => {
                                        self.kit = Some((Arc::new(k), a.chip));
                                        self.note = None;
                                    }
                                    Err(e) => self.note = Some(e),
                                }
                            }
                        }
                        if self.kit.is_some() && ui.button("Ideal parts").clicked() {
                            self.kit = None;
                        }
                    });
                    if let Some((k, _)) = &self.kit {
                        let n = |w| k.parts.iter().filter(|p| p.what == w).count();
                        ui.label(format!(
                            "{} coils, {} capacitors, {} resistors: they take the place of the figures above",
                            n(What::L),
                            n(What::C),
                            n(What::R)
                        ));
                        ui.checkbox(&mut self.solder, "Their ends and solder in 3D");
                    }
                });
                laminate(ui, &mut a.sub, "Thickness (mm)");
            }
        });
        ui.add_space(6.0);
        if let Some(j) = &self.job {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(j.what);
                if j.what == "Solving in 3D" && ui.button("Stop").clicked() {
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
        let made = self.made.clone().filter(|m| m.which() == self.which);
        let Some(m) = made else {
            ui.add_space(120.0);
            ui.vertical_centered(|ui| {
                let t = egui::RichText::new("Say what it should do and press Design.");
                ui.label(t.weak().size(16.0));
            });
            return;
        };
        let same = match &m {
            Made::Coupler(m) => m.ask == self.coupler,
            Made::Hybrid(m) => m.ask == self.hybrid,
            Made::Filter(m) => {
                let k = self.kit.as_ref().map(|k| &k.0);
                let kit = match (&m.kit, k) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    (a, b) => a.is_none() && b.is_none(),
                };
                m.ask == self.filter && kit && (m.soldered == self.solder || k.is_none())
            }
        };
        if !same {
            let t = "The fields have changed: Design again to see it.";
            ui.label(egui::RichText::new(t).weak());
        }
        for w in m.warnings() {
            ui.colored_label(ui.visuals().warn_fg_color, format!("⚠ {w}"));
        }
        let solved = self.solved.clone();
        let found = match (&m, solved.as_deref()) {
            (_, Some(Solved::Coupler(s, _))) => Some(of_coupler(s)),
            (_, Some(Solved::Hybrid(s, _))) => Some(of_hybrid(s)),
            (Made::Filter(m), Some(Solved::Filter(r, _))) => Some(of_filter(&m.filled(r))),
            _ => None,
        };
        card(ui, "Response", |ui| {
            plot(ui, &m, found.as_ref());
            ui.label(m.told(solved.as_deref()));
        });
        if let Made::Hybrid(m) = &m {
            card(ui, "Phase", |ui| {
                let s = match solved.as_deref() {
                    Some(Solved::Hybrid(s, _)) => Some(s),
                    _ => None,
                };
                phase(ui, m, s);
            });
        }
        card(ui, "Copper", |ui| drawing(ui, &m));
        card(ui, "Sizes", |ui| {
            let rows = m.sizes();
            egui::Grid::new("cpl-sizes")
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
                let b = ui.add_enabled(!busy, egui::Button::new("Solve in 3D"));
                if b.on_hover_text("The full-wave field solver on this very copper")
                    .clicked()
                {
                    self.solve(ctx, m.clone());
                }
                if ui.button("Show the model").clicked() {
                    self.to_3d = Some(match &m {
                        Made::Coupler(m) => (m.model(), "Coupler".into(), m.ask.hi),
                        Made::Hybrid(m) => (m.model(), m.ask.kind.label().into(), m.ask.hi),
                        Made::Filter(m) => (m.real(), "Reflectionless band-pass".into(), m.ask.f0),
                    });
                }
            });
            let (word, tip) = match &m {
                Made::Coupler(_) => (
                    "Correct the gaps from it",
                    "Tunes the gaps again for what the 3D solve has beyond the lines' own answer. Solve again after it.",
                ),
                Made::Hybrid(_) => (
                    "Correct the sizes from it",
                    "Tunes the lines again for what corners and junctions add. Solve again after it.",
                ),
                Made::Filter(_) => (
                    "Fit the parts to it",
                    "Tunes the parts' values with the copper as solved, to values there are. No new solve is needed.",
                ),
            };
            let b = ui.add_enabled(!busy && solved.is_some(), egui::Button::new(word));
            if b.on_hover_text(tip).clicked() {
                match (&m, &solved) {
                    (Made::Coupler(m), Some(s)) => {
                        if let Solved::Coupler(s, _) = &**s {
                            self.made = Some(Made::Coupler(m.corrected(s)));
                            self.solved = None;
                        }
                    }
                    (Made::Hybrid(m), Some(s)) => {
                        let (m, s) = (m.clone(), s.clone());
                        self.work(ctx, "Correcting the sizes", move |_| {
                            Said::Made(Box::new(Ok(Made::Hybrid(match &*s {
                                Solved::Hybrid(s, _) => m.corrected(s, 0.2),
                                _ => m,
                            }))))
                        });
                    }
                    (Made::Filter(m), Some(s)) => {
                        let (m, s) = (m.clone(), s.clone());
                        self.work(ctx, "Fitting the parts", move |_| {
                            let f = match &*s {
                                Solved::Filter(r, _) => m.fitted(r),
                                _ => m,
                            };
                            Said::Fitted(Box::new(Made::Filter(f)))
                        });
                    }
                    _ => {}
                }
            }
            let settled = match solved.as_deref() {
                Some(Solved::Coupler(_, ok) | Solved::Hybrid(_, ok) | Solved::Filter(_, ok)) => *ok,
                None => true,
            };
            if !settled {
                let t = "⚠ The mesh had not settled: allow more unknowns.";
                ui.colored_label(ui.visuals().warn_fg_color, t);
            }
        });
        let (stem, ports) = match &m {
            Made::Coupler(_) => ("coupler", "s4p"),
            Made::Hybrid(_) => ("hybrid", "s4p"),
            Made::Filter(_) => ("reflectionless", "s2p"),
        };
        let name = |ext: &str| format!("{stem}.{ext}");
        ui.horizontal_wrapped(|ui| {
            use crate::dividerwin::{file, put, save_board};
            if ui.button("Save as a board…").clicked() {
                let b = match &m {
                    Made::Coupler(m) => m.to_board(),
                    Made::Hybrid(m) => m.to_board(),
                    Made::Filter(m) => m.to_board(),
                };
                self.note = save_board(&b, &name("tracepcb")).or(self.note.take());
            }
            if ui.button("HFSS script…").clicked() {
                if let Some(p) = file("HFSS script", "py", &name("py")) {
                    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
                    let e = match &m {
                        Made::Coupler(m) => m.script(&stem, self.unknowns),
                        Made::Hybrid(m) => m.script(&stem, self.unknowns),
                        Made::Filter(m) => m.script(&stem, self.unknowns),
                    };
                    self.note = Some(put(&p, &e.script));
                }
            }
            if let Made::Coupler(m) = &m {
                let b = ui.button("Keysight Momentum…").on_hover_text(
                    "A .bat: a double click on a PC with ADS draws it there, solves it with Momentum and says how it compares",
                );
                if b.clicked() {
                    if let Some(p) = file("ADS starter", "bat", "coupler.bat") {
                        let stem = p.file_stem().unwrap_or_default().to_string_lossy();
                        let own = m.own();
                        let of = match solved.as_deref() {
                            Some(Solved::Coupler(s, _)) => s,
                            _ => &own,
                        };
                        self.note = Some(put(&p, &m.momentum(&stem, of)));
                    }
                }
            }
            if ui.button("Touchstone…").clicked() {
                if let Some(p) = file("Touchstone", ports, &name(ports)) {
                    let t = match (&m, solved.as_deref()) {
                        (Made::Coupler(m), Some(Solved::Coupler(s, _))) => m.touchstone(s),
                        (Made::Coupler(m), _) => m.touchstone(&m.own()),
                        (Made::Hybrid(m), Some(Solved::Hybrid(s, _))) => m.touchstone(s),
                        (Made::Hybrid(m), _) => m.touchstone(&m.own()),
                        (Made::Filter(m), Some(Solved::Filter(r, _))) => m.touchstone(&m.filled(r)),
                        (Made::Filter(m), _) => m.touchstone(&m.alone()),
                    };
                    self.note = Some(put(&p, &t));
                }
            }
        });
    }
}

fn plot(ui: &mut egui::Ui, m: &Made, solved: Option<&Curves>) {
    const LOW: f64 = -60.0;
    let own = m.own();
    let (Some(a), Some(b)) = (own.first(), own.last()) else {
        return;
    };
    let (fa, fb) = (a.0, b.0);
    let w = ui.available_width().clamp(300.0, 900.0);
    let (rect, at) = ui.allocate_exact_size(egui::vec2(w, 280.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let r = egui::Rect::from_min_max(
        rect.min + egui::vec2(36.0, 8.0),
        rect.max - egui::vec2(10.0, 40.0),
    );
    let x = |q: f64| r.left() + r.width() * ((q - fa) / (fb - fa)) as f32;
    let y = |d: f64| r.top() + r.height() * (d.clamp(LOW, 0.0) / LOW) as f32;
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let weak = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(11.0);
    let (lo, hi) = match m {
        Made::Coupler(m) => (m.ask.lo, m.ask.hi),
        Made::Hybrid(m) => (m.ask.lo, m.ask.hi),
        Made::Filter(m) => (m.ask.f0 - m.ask.band / 2.0, m.ask.f0 + m.ask.band / 2.0),
    };
    p.rect_filled(
        egui::Rect::from_min_max(egui::pos2(x(lo), r.top()), egui::pos2(x(hi), r.bottom())),
        0.0,
        COLORS[1].gamma_multiply(0.08),
    );
    for i in 0..=6 {
        let d = f64::from(-10 * i);
        let ends = [egui::pos2(r.left(), y(d)), egui::pos2(r.right(), y(d))];
        p.line_segment(ends, grid);
        let c = egui::pos2(r.left() - 4.0, y(d));
        let align = egui::Align2::RIGHT_CENTER;
        p.text(c, align, format!("{d:.0}"), font.clone(), weak);
        let q = fa + (fb - fa) * f64::from(i) / 6.0;
        let ends = [egui::pos2(x(q), r.top()), egui::pos2(x(q), r.bottom())];
        p.line_segment(ends, grid);
        let align = match i {
            0 => egui::Align2::LEFT_TOP,
            6 => egui::Align2::RIGHT_TOP,
            _ => egui::Align2::CENTER_TOP,
        };
        let c = egui::pos2(x(q), r.bottom() + 3.0);
        p.text(c, align, format!("{q:.2} GHz"), font.clone(), weak);
    }
    let mut key = egui::pos2(r.left() + 2.0, rect.bottom() - 2.0);
    for (k, name) in m.names().iter().enumerate() {
        // (The lines alone have no fourth port's wave, nor a reflection.)
        let none = own.iter().all(|v| v.1[k] < -90.0);
        if none && solved.is_none() {
            continue;
        }
        let c = COLORS[k];
        if !none {
            let pts = own.iter().map(|(f, d)| egui::pos2(x(*f), y(d[k])));
            p.add(egui::Shape::line(pts.collect(), Stroke::new(1.8_f32, c)));
        }
        // At most sixty circles a curve.
        let every = solved.map_or(1, |s| s.len().div_ceil(60).max(1));
        for (f, d) in solved.into_iter().flatten().step_by(every) {
            if (fa..=fb).contains(f) {
                let q = egui::pos2(x(*f), y(d[k]));
                p.circle_stroke(q, 2.6, Stroke::new(1.3_f32, c));
            }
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
        let i = own.partition_point(|v| v.0 < g).min(own.len() - 1);
        let ends = [egui::pos2(q.x, r.top()), egui::pos2(q.x, r.bottom())];
        p.line_segment(ends, Stroke::new(1.0_f32, weak));
        let mut t = format!("{g:.3} GHz");
        for (n, d) in m.names().iter().zip(&own[i].1) {
            if *d > -90.0 {
                t += &format!("\n{n} {d:.2} dB");
            }
        }
        at.on_hover_text(t);
    }
}

/// How far ports 2 and 3 are from the phase they should be apart.
fn phase(ui: &mut egui::Ui, m: &hybrid::Made, solved: Option<&Vec<(f64, hybrid::S)>>) {
    let of = |s: &[(f64, hybrid::S)]| -> Vec<(f64, [f64; 2])> {
        (s.iter()).map(|(f, s)| (*f, m.phases(s))).collect()
    };
    let own = of(&m.own());
    let found = solved.map(|s| of(s));
    let (Some(a), Some(b)) = (own.first(), own.last()) else {
        return;
    };
    let (fa, fb, lo, hi) = (a.0, b.0, m.ask.lo, m.ask.hi);
    // As high as the band asks, in steps one can read.
    let worst = (own.iter().chain(found.iter().flatten()))
        .filter(|v| (lo - 1e-9..=hi + 1e-9).contains(&v.0))
        .flat_map(|v| v.1)
        .fold(0.0, |a: f64, v| a.max(v.abs()));
    let top = ([2.0, 5.0, 10.0, 20.0, 45.0, 90.0].into_iter())
        .find(|t| *t >= 1.15 * worst)
        .unwrap_or(180.0);
    let w = ui.available_width().clamp(300.0, 900.0);
    let (rect, at) = ui.allocate_exact_size(egui::vec2(w, 170.0), egui::Sense::hover());
    let r = egui::Rect::from_min_max(
        rect.min + egui::vec2(36.0, 8.0),
        rect.max - egui::vec2(10.0, 34.0),
    );
    let p = ui.painter_at(rect);
    let x = |q: f64| r.left() + r.width() * ((q - fa) / (fb - fa)) as f32;
    let y = |d: f64| r.center().y - r.height() / 2.0 * (d / top) as f32;
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let weak = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(11.0);
    p.rect_filled(
        egui::Rect::from_min_max(egui::pos2(x(lo), r.top()), egui::pos2(x(hi), r.bottom())),
        0.0,
        COLORS[1].gamma_multiply(0.08),
    );
    for k in [-1.0, -0.5, 0.0, 0.5, 1.0] {
        let d = k * top;
        p.line_segment(
            [egui::pos2(r.left(), y(d)), egui::pos2(r.right(), y(d))],
            grid,
        );
        let c = egui::pos2(r.left() - 4.0, y(d));
        p.text(
            c,
            egui::Align2::RIGHT_CENTER,
            format!("{d}°"),
            font.clone(),
            weak,
        );
    }
    for (q, align) in [
        (fa, egui::Align2::LEFT_TOP),
        (lo, egui::Align2::CENTER_TOP),
        (hi, egui::Align2::CENTER_TOP),
        (fb, egui::Align2::RIGHT_TOP),
    ] {
        let c = egui::pos2(x(q), r.bottom() + 2.0);
        p.text(c, align, format!("{q:.2} GHz"), font.clone(), weak);
    }
    // What runs off the band's scale is cut, not squeezed on the edge.
    let inside = p.with_clip_rect(r);
    let mut key = egui::pos2(r.left() + 2.0, rect.bottom() - 1.0);
    for (i, name) in ["Into port 1", "Into port 4"].into_iter().enumerate() {
        let c = COLORS[i];
        let pts = own.iter().map(|(f, d)| egui::pos2(x(*f), y(d[i])));
        inside.add(egui::Shape::line(pts.collect(), Stroke::new(1.8_f32, c)));
        let every = found.as_ref().map_or(1, |s| s.len().div_ceil(60).max(1));
        for (f, d) in found.iter().flatten().step_by(every) {
            inside.circle_stroke(egui::pos2(x(*f), y(d[i])), 2.6, Stroke::new(1.3_f32, c));
        }
        let big = egui::FontId::proportional(12.0);
        let q = p.text(key, egui::Align2::LEFT_BOTTOM, name, big, c);
        key.x = q.right() + 10.0;
    }
    if let Some(q) = at.hover_pos().filter(|q| r.contains(*q)) {
        let g = fa + (fb - fa) * f64::from((q.x - r.left()) / r.width());
        let v = &own[own.partition_point(|v| v.0 < g).min(own.len() - 1)];
        at.on_hover_text(format!(
            "{g:.3} GHz\nInto port 1: {:.2}°\nInto port 4: {:.2}°",
            v.1[0], v.1[1]
        ));
    }
    let t = match m.ask.kind {
        hybrid::Kind::Branch | hybrid::Kind::Wide90 => {
            "Error from a quarter turn (90°) between ports 2 and 3."
        }
        _ => "Error between ports 2 and 3: from alike (0°, into port 1) and from opposite (180°, into port 4).",
    };
    ui.label(egui::RichText::new(t).weak());
}

fn drawing(ui: &mut egui::Ui, m: &Made) {
    let f = match m {
        Made::Coupler(m) => m.frame(),
        Made::Hybrid(m) => match &m.wide {
            Some(w) => w.plan(false).frame,
            None => m.plan().frame,
        },
        Made::Filter(m) => m.plan().frame,
    };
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
    let ink = ui.visuals().text_color();
    let ground = ui.visuals().extreme_bg_color;
    p.rect(quad(&f), 2.0, ground, Stroke::new(1.5_f32, weak));
    let font = egui::FontId::proportional(11.0);
    let hole = Color32::from_rgb(38, 80, 128);
    let label = |x: f64, y: f64, name: &str| {
        let (dx, align) = if x < (f[0] + f[2]) / 2.0 {
            (4.0, egui::Align2::LEFT_BOTTOM)
        } else {
            (-4.0, egui::Align2::RIGHT_BOTTOM)
        };
        let c = at(x, y) + egui::vec2(dx, -6.0);
        p.text(c, align, name, egui::FontId::proportional(12.0), ink);
    };
    match m {
        Made::Coupler(m) => {
            for v in m.fence() {
                p.circle_filled(at(v[0], v[1]), (0.15 * k).max(0.8), hole);
            }
            // The outline goes out along one edge and back along the other.
            let o = m.line();
            let n = o.len() / 2;
            for s in [1.0, -1.0] {
                for i in 0..n - 1 {
                    let q = [o[i], o[i + 1], o[2 * n - 2 - i], o[2 * n - 1 - i]];
                    let q = q.map(|q| at(q[0], s * q[1])).to_vec();
                    p.add(egui::Shape::convex_polygon(q, METAL, Stroke::NONE));
                }
            }
            let y = m.ask.apart / 2.0 + m.w0 / 2.0;
            label(f[0], y, "1 in");
            label(f[2], y, "2 through");
            // (Below its line: the lines bend together above it.)
            let y = -m.ask.apart / 2.0 - m.w0 / 2.0 - 20.0 / f64::from(k);
            label(f[0], y, "3 forward");
            label(f[2], y, "4 reverse");
        }
        Made::Hybrid(hybrid::Made {
            wide: Some(w), ask, ..
        }) => {
            for v in w.fence(ask.hi) {
                p.circle_filled(at(v[0], v[1]), (0.15 * k).max(0.8), hole);
            }
            let s = w.plan(false);
            // The lower strips first; both seen where they cross.
            for on in [1, 0] {
                let c = if on == 0 { METAL } else { COLORS[0] };
                for (_, _, q) in s.copper.iter().filter(|q| q.0 == on) {
                    let pts: Vec<_> = q.iter().map(|q| at(q[0], q[1])).collect();
                    let mut m = egui::Mesh::default();
                    for q in &pts {
                        m.colored_vertex(*q, c.gamma_multiply(0.8));
                    }
                    for t in crate::schview::triangulate(&pts) {
                        m.add_triangle(t[0] as u32, t[1] as u32, t[2] as u32);
                    }
                    p.add(egui::Shape::mesh(m));
                }
            }
            if let Some(v) = s.via {
                p.circle_filled(at(v[0], v[1]), (0.15 * k).max(1.5), hole);
            }
            for (i, (right, reach, _)) in s.ports.iter().enumerate() {
                let x = if *right { f[2] } else { f[0] };
                label(
                    x,
                    (reach[0] + reach[1] + w.real.w0) / 2.0,
                    &format!("P{}", i + 1),
                );
            }
        }
        Made::Hybrid(m) => {
            let s = m.plan();
            for q in &s.top {
                p.rect_filled(quad(q), 0.0, METAL);
            }
            for (i, (q, side)) in s.ports.iter().enumerate() {
                let up = if *side { m.w0 / 2.0 } else { 0.0 };
                label(q[0], q[1] + up, &format!("P{}", i + 1));
            }
        }
        Made::Filter(m) => {
            let s = m.plan();
            for q in &s.top {
                p.rect_filled(quad(q), 0.0, METAL);
            }
            for q in &s.vias {
                p.circle_filled(at(q[0], q[1]), 0.15 * k, hole);
            }
            for q in &m.parts {
                let b = quad(&q.gap);
                p.rect_filled(b, 0.0, Color32::from_rgb(60, 66, 80));
                let white = Color32::from_rgb(235, 238, 245);
                let font = egui::FontId::proportional(9.0);
                p.text(
                    b.center(),
                    egui::Align2::CENTER_CENTER,
                    &q.name,
                    font,
                    white,
                );
            }
            label(f[0], m.w0 / 2.0, "P1");
            label(f[2], m.w0 / 2.0, "P2");
        }
    }
    p.text(
        egui::pos2(r.center().x, r.bottom()),
        egui::Align2::CENTER_BOTTOM,
        format!("{w:.1} × {h:.1} mm"),
        font,
        weak,
    );
}
