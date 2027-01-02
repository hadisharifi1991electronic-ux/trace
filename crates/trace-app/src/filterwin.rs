//! The Filter window: a band in, a filter out (`trace_core::filter_any`):
//! dimensions, drawing, response, a check and a correction in 3D, and the
//! copper on the board.

use crate::antwin::card;
use eframe::egui::{self, Color32, Stroke};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::filter::{Band, Shape};
use trace_core::filter_any::{design, lift, run_of, unsettled, Ask, Family, Made, Run};
use trace_core::filter_ladder::{Branch, Ladder, Part};
use trace_core::filter_rods::Cavity;
use trace_core::select::Clip;
use trace_core::{fem3d, Board, LayerKind};

const S11: Color32 = Color32::from_rgb(235, 110, 50);
const S21: Color32 = Color32::from_rgb(60, 140, 230);
const METAL: Color32 = Color32::from_rgb(214, 150, 70);

enum Said {
    Made(Box<Result<Made, String>>),
    /// With a word of care when the mesh had not settled.
    Solved(Box<Result<(Run, Option<String>), String>>),
}

struct Job {
    rx: mpsc::Receiver<Said>,
    stop: Arc<AtomicBool>,
    line: Arc<Mutex<String>>,
    what: &'static str,
}

pub struct FilterWindow {
    pub open: bool,
    ask: Ask,
    ripple: f64,
    made: Option<Made>,
    /// What `made` was made from: the fields may have moved on.
    from: Option<Ask>,
    /// The 3D solves of it and of what it was corrected from.
    runs: Vec<Run>,
    /// Beside each solve: what to beware of.
    care: Vec<Option<String>>,
    job: Option<Job>,
    unknowns: usize,
    min_gap: f64,
    note: Option<String>,
    to_3d: Option<(fem3d::Model, String, f64)>,
    place: Option<Clip>,
    go: bool,
    then_solve: bool,
    /// Asked for the window of those that keep what they reject.
    pub reflectionless: bool,
}

impl Default for FilterWindow {
    fn default() -> Self {
        FilterWindow {
            open: false,
            ask: Ask::new(Family::Printed(
                trace_core::filter_copper::Kind::Interdigital,
            )),
            ripple: 0.1,
            made: None,
            from: None,
            runs: Vec::new(),
            care: Vec::new(),
            job: None,
            unknowns: 250_000,
            min_gap: 0.1,
            note: None,
            to_3d: None,
            place: None,
            go: false,
            then_solve: false,
            reflectionless: false,
        }
    }
}

impl FilterWindow {
    /// `KIND[:LO/HI[:ORDER[:UNKNOWNS]]]`: designed at once, and solved in 3D
    /// when unknowns are given.
    pub fn open_spec(&mut self, spec: &str) {
        self.open = true;
        let v: Vec<&str> = spec.split(':').collect();
        if let Some(f) = Family::all().iter().find(|f| f.0 == v[0]) {
            self.ask = Ask::new(f.1);
        }
        let band = v.get(1).and_then(|b| b.split_once('/'));
        if let Some((Ok(lo), Ok(hi))) = band.map(|(a, b)| (a.parse(), b.parse())) {
            (self.ask.band.lo, self.ask.band.hi) = (lo, hi);
        }
        if let Some(Ok(n)) = v.get(2).map(|n| n.parse()) {
            self.ask.band.order = n;
        }
        if let Some(Ok(n)) = v.get(3).map(|n| n.parse()) {
            self.unknowns = n;
            self.then_solve = true;
        }
        self.go = true;
    }

    pub fn take_3d(&mut self) -> Option<(fem3d::Model, String, f64)> {
        self.to_3d.take()
    }

    /// Copper to put on the board.
    pub fn take_clip(&mut self) -> Option<Clip> {
        self.place.take()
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
                            self.runs.clear();
                            self.care.clear();
                            if std::mem::take(&mut self.then_solve) {
                                self.solve(ctx);
                            }
                        }
                        Err(e) => {
                            self.made = None;
                            self.note = Some(e);
                        }
                    },
                    Said::Solved(r) => match *r {
                        Ok((r, care)) => {
                            self.runs.push(r);
                            self.care.push(care);
                        }
                        Err(e) => self.note = Some(e),
                    },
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

    fn design(&mut self, ctx: &egui::Context) {
        let mut ask = self.ask;
        if let Shape::Chebyshev(r) = &mut ask.band.shape {
            *r = self.ripple;
        }
        self.from = Some(self.ask);
        self.work(ctx, "Designing", move |_| {
            Said::Made(Box::new(design(&ask)))
        });
    }

    fn solve(&mut self, ctx: &egui::Context) {
        let Some(m) = self.made.clone() else {
            return;
        };
        let n = self.unknowns;
        self.work(ctx, "Solving in 3D", move |progress| {
            let r = m
                .solved()
                .and_then(|model| fem3d::solve(&model, &m.setup(n), progress))
                .map(|sol| {
                    let care = unsettled(&sol);
                    (run_of(&m, &sol), care)
                });
            Said::Solved(Box::new(r))
        });
    }

    pub fn show(&mut self, ctx: &egui::Context, board: Option<&Board>) {
        self.listen(ctx);
        if !self.open {
            return;
        }
        if std::mem::take(&mut self.go) {
            self.design(ctx);
        }
        let mut open = self.open;
        egui::Window::new("Filter")
            .open(&mut open)
            .default_size([980.0, 720.0])
            .resizable(true)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(300.0);
                                self.asked(ui, ctx, board);
                            });
                            ui.vertical(|ui| {
                                ui.set_width(ui.available_width().max(420.0));
                                self.answer(ui, ctx, board);
                            });
                        });
                    });
            });
        self.open = open;
    }

    fn asked(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, board: Option<&Board>) {
        let busy = self.job.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            card(ui, "Kind", |ui| {
                let was = self.ask.family;
                let mut now = was;
                type Own = fn(Family) -> bool;
                let rows: [(&str, Own); 10] = [
                    ("Microstrip and stripline", |f| {
                        matches!(f, Family::Printed(_))
                    }),
                    ("SIW", |f| f == Family::Siw),
                    ("Suspended substrate", |f| f == Family::Suspended),
                    ("Thin film", |f| matches!(f, Family::Film(_))),
                    ("LTCC", |f| f == Family::Ltcc),
                    ("Lumped LC", |f| matches!(f, Family::Lc(_))),
                    ("Ceramic resonator", |f| f == Family::Ceramic),
                    ("Cavity", |f| {
                        matches!(f, Family::Cavity(_) | Family::Waveguide | Family::Helical)
                    }),
                    ("Crystal", |f| f == Family::Crystal),
                    ("Reflectionless", |_| false),
                ];
                for (title, own) in rows {
                    ui.label(egui::RichText::new(title).weak());
                    if title == "Reflectionless" {
                        if ui.button("In its own window…").clicked() {
                            self.reflectionless = true;
                        }
                        continue;
                    }
                    ui.horizontal_wrapped(|ui| {
                        for (_, f) in Family::all().into_iter().filter(|f| own(f.1)) {
                            ui.selectable_value(&mut now, f, f.label());
                        }
                    });
                }
                if now != was {
                    // The band stays when it suits both.
                    let old = self.ask;
                    self.ask = Ask::new(now);
                    self.ask.rough = old.rough;
                    if old.same_board(now) {
                        self.ask.sub = old.sub;
                    }
                    self.ask.z0 = old.z0;
                    let printed = |f: Family| matches!(f, Family::Printed(_) | Family::Film(_));
                    if printed(was) && printed(now) && now.low_pass() == was.low_pass() {
                        self.ask.band = old.band;
                    }
                }
            });
            let a = &mut self.ask;
            card(ui, "Response", |ui| {
                egui::Grid::new("filter-band")
                    .num_columns(2)
                    .show(ui, |ui| {
                        if a.family == Family::Crystal {
                            field(ui, "Bandwidth (Hz)", &mut a.width_hz, 10.0, 1.0..=1e6);
                        } else {
                            let v = if a.band.hi < 1.0 { 0.0005 } else { 0.005 };
                            let one = a.family.low_pass();
                            if !one {
                                field(ui, "From (GHz)", &mut a.band.lo, v, 1e-6..=200.0);
                            }
                            if a.family != Family::Lc(trace_core::filter_ladder::Pass::High) {
                                let t = if one { "Up to (GHz)" } else { "To (GHz)" };
                                field(ui, t, &mut a.band.hi, v, 1e-6..=200.0);
                            }
                        }
                        ui.label("Shape");
                        ui.horizontal(|ui| {
                            let flat = a.band.shape == Shape::Butterworth;
                            if ui.selectable_label(!flat, "Equal ripple").clicked() {
                                a.band.shape = Shape::Chebyshev(0.1);
                            }
                            if ui.selectable_label(flat, "Flat").clicked() {
                                a.band.shape = Shape::Butterworth;
                            }
                        });
                        ui.end_row();
                        if a.band.shape != Shape::Butterworth {
                            field(ui, "Ripple (dB)", &mut self.ripple, 0.005, 0.001..=3.0);
                        }
                        let sss = a.family == Family::Suspended;
                        ui.label(if sss { "High-pass's order" } else { "Order" });
                        ui.add(
                            egui::DragValue::new(&mut a.band.order)
                                .range(if sss { 0..=17 } else { 2..=11 })
                                .speed(0.05),
                        );
                        ui.end_row();
                        if sss {
                            ui.label("Low-pass's order").on_hover_text("0: none");
                            ui.add(egui::DragValue::new(&mut a.low).range(0..=17).speed(0.05));
                            ui.end_row();
                        }
                        if a.family == Family::Ltcc {
                            field(
                                ui,
                                "Notch under it (GHz)",
                                &mut a.notch[0],
                                0.005,
                                0.0..=100.0,
                            );
                            field(
                                ui,
                                "Notch over it (GHz)",
                                &mut a.notch[1],
                                0.005,
                                0.0..=100.0,
                            );
                        }
                        if a.family != Family::Crystal {
                            field(ui, "Ports (Ω)", &mut a.z0, 0.5, 5.0..=300.0);
                        }
                    });
                if a.family != Family::Crystal {
                    ui.label(egui::RichText::new(skirt(a, self.ripple)).weak());
                }
            });
            self.parts(ui, board);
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
            self.design(ctx);
        }
        if let Some(n) = &self.note {
            ui.colored_label(ui.visuals().warn_fg_color, n);
        }
    }

    fn parts(&mut self, ui: &mut egui::Ui, board: Option<&Board>) {
        let a = &mut self.ask;
        match a.family {
            Family::Suspended => card(ui, "Board and housing (mm)", |ui| {
                egui::Grid::new("filter-sss").num_columns(2).show(ui, |ui| {
                    field(ui, "Dielectric constant", &mut a.sub.er, 0.01, 1.0..=15.0);
                    field(ui, "Loss tangent", &mut a.sub.tand, 0.0001, 0.0..=0.2);
                    field(ui, "Board", &mut a.sub.h, 0.002, 0.02..=2.0);
                    field(ui, "Height inside", &mut a.housing[1], 0.05, 0.3..=50.0);
                    field(
                        ui,
                        "Width inside (0: choose)",
                        &mut a.housing[0],
                        0.1,
                        0.0..=100.0,
                    );
                    field(ui, "Narrow strips", &mut a.thin, 0.005, 0.05..=3.0);
                });
            }),
            Family::Ltcc => card(ui, "Tape (mm)", |ui| {
                egui::Grid::new("filter-ltcc")
                    .num_columns(2)
                    .show(ui, |ui| {
                        field(ui, "Dielectric constant", &mut a.sub.er, 0.01, 3.0..=100.0);
                        field(ui, "Loss tangent", &mut a.sub.tand, 0.0001, 0.0..=0.1);
                        field(ui, "Between plates", &mut a.sub.h, 0.001, 0.005..=0.2);
                        field(
                            ui,
                            "Room for a part, across",
                            &mut a.room[0],
                            0.01,
                            0.2..=10.0,
                        );
                        field(ui, "Along", &mut a.room[1], 0.01, 0.2..=10.0);
                    });
            }),
            Family::Ceramic => card(ui, "Blocks (mm)", |ui| {
                egui::Grid::new("filter-coax")
                    .num_columns(2)
                    .show(ui, |ui| {
                        field(ui, "Side (0: choose)", &mut a.side, 0.05, 0.0..=20.0);
                    });
                ui.label(
                    egui::RichText::new("The ceramic is chosen for the band: dielectric constant 90, 37, 21 or 10.5.")
                        .weak(),
                );
            }),
            Family::Printed(k) | Family::Film(k) => card(ui, "Board (mm)", |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut a.sub.strip, false, "Microstrip");
                    ui.selectable_value(&mut a.sub.strip, true, "Stripline");
                });
                egui::Grid::new("filter-board")
                    .num_columns(2)
                    .show(ui, |ui| {
                        field(ui, "Dielectric constant", &mut a.sub.er, 0.01, 1.0..=30.0);
                        field(ui, "Loss tangent", &mut a.sub.tand, 0.0001, 0.0..=0.2);
                        let h = if a.sub.strip {
                            "Between the grounds"
                        } else {
                            "Height"
                        };
                        field(ui, h, &mut a.sub.h, 0.005, 0.02..=20.0);
                        field(ui, "Copper", &mut a.sub.t, 0.001, 0.0..=0.5);
                        if k.low_pass() {
                            field(ui, "Narrow lines (Ω)", &mut a.z_hi, 0.5, 30.0..=200.0);
                            field(ui, "Wide lines (Ω)", &mut a.z_lo, 0.5, 5.0..=80.0);
                        } else {
                            field(ui, "Resonators (Ω)", &mut a.zr, 0.5, 15.0..=120.0);
                            field(ui, "Holes to ground", &mut a.via, 0.01, 0.1..=3.0);
                        }
                        field(
                            ui,
                            "Least gap you can make",
                            &mut self.min_gap,
                            0.005,
                            0.02..=1.0,
                        );
                    });
                if let Some(b) = board {
                    if ui
                        .button("Take from the open board")
                        .on_hover_text("Its top copper and the dielectric under it")
                        .clicked()
                    {
                        from_board(b, a);
                    }
                }
            }),
            Family::Siw => card(ui, "Board (mm)", |ui| {
                egui::Grid::new("filter-siw").num_columns(2).show(ui, |ui| {
                    field(ui, "Dielectric constant", &mut a.sub.er, 0.01, 1.0..=30.0);
                    field(ui, "Loss tangent", &mut a.sub.tand, 0.0001, 0.0..=0.2);
                    field(ui, "Height", &mut a.sub.h, 0.005, 0.02..=20.0);
                    field(ui, "Copper", &mut a.sub.t, 0.001, 0.0..=0.5);
                    field(ui, "Via holes", &mut a.via, 0.01, 0.1..=3.0);
                    field(
                        ui,
                        "Via to via (0: choose)",
                        &mut a.siw[1],
                        0.01,
                        0.0..=10.0,
                    );
                    field(
                        ui,
                        "Row to row (0: choose)",
                        &mut a.siw[0],
                        0.05,
                        0.0..=200.0,
                    );
                });
                if let Some(b) = board {
                    if ui
                        .button("Take from the open board")
                        .on_hover_text("Its top copper and the dielectric under it")
                        .clicked()
                    {
                        a.sub.strip = false;
                        from_board(b, a);
                    }
                }
            }),
            Family::Cavity(_) => card(ui, "Box (mm)", |ui| {
                let mut own = a.cavity.is_some();
                if ui.checkbox(&mut own, "My own box and rods").changed() {
                    a.cavity = own.then(|| Cavity::new(a.band.f0()));
                }
                match &mut a.cavity {
                    None => {
                        ui.label(
                            egui::RichText::new("Sized for the band: a twelfth of a wave deep.")
                                .weak(),
                        );
                    }
                    Some(c) => {
                        egui::Grid::new("filter-box").num_columns(2).show(ui, |ui| {
                            field(ui, "Depth", &mut c.b, 0.05, 1.0..=300.0);
                            field(ui, "Rod diameter", &mut c.rod, 0.02, 0.2..=200.0);
                            field(ui, "End rod to side wall", &mut c.wall, 0.05, 0.5..=300.0);
                            field(ui, "Open end to lid", &mut c.gap, 0.02, 0.05..=50.0);
                            field(ui, "Tap wire", &mut c.wire, 0.01, 0.1..=20.0);
                        });
                    }
                }
            }),
            Family::Waveguide => card(ui, "Waveguide (mm)", |ui| {
                let std = trace_core::filter_iris::GUIDES;
                let mut own = a.guide.is_some();
                if ui.checkbox(&mut own, "Choose the guide").changed() {
                    let s = trace_core::filter_iris::IrisSpec::new(a.band);
                    a.guide = own.then_some([s.a, s.b, s.t]);
                }
                match &mut a.guide {
                    None => {
                        ui.label(egui::RichText::new("The standard guide for the band.").weak());
                    }
                    Some(g) => {
                        egui::ComboBox::from_id_salt("filter-guide")
                            .selected_text(
                                (std.iter().find(|s| s.1 == g[0])).map_or("Other", |s| s.0),
                            )
                            .show_ui(ui, |ui| {
                                for s in std {
                                    let t = format!("{}  {} – {} GHz", s.0, s.3, s.4);
                                    if ui.selectable_label(s.1 == g[0], t).clicked() {
                                        (g[0], g[1]) = (s.1, s.2);
                                    }
                                }
                            });
                        egui::Grid::new("filter-wg").num_columns(2).show(ui, |ui| {
                            field(ui, "Width", &mut g[0], 0.05, 0.5..=600.0);
                            field(ui, "Height", &mut g[1], 0.05, 0.2..=300.0);
                            field(ui, "Iris thickness", &mut g[2], 0.02, 0.05..=30.0);
                        });
                    }
                }
            }),
            Family::Helical => card(ui, "Cans (mm)", |ui| {
                egui::Grid::new("filter-can").num_columns(2).show(ui, |ui| {
                    field(ui, "Side inside (0: choose)", &mut a.side, 0.1, 0.0..=300.0);
                });
            }),
            Family::Crystal => card(ui, "Crystals", |ui| {
                let x = &mut a.crystal;
                let (mut fs, mut lm, mut c0) = (x.fs / 1e6, x.lm * 1e3, x.c0 * 1e12);
                egui::Grid::new("filter-x").num_columns(2).show(ui, |ui| {
                    field(ui, "Series resonance (MHz)", &mut fs, 0.0005, 0.03..=300.0);
                    field(ui, "Motional L (mH)", &mut lm, 0.05, 0.001..=1e5);
                    field(ui, "Resistance (Ω)", &mut x.rm, 0.1, 0.1..=1e5);
                    field(ui, "Holder C0 (pF)", &mut c0, 0.02, 0.1..=50.0);
                });
                (x.fs, x.lm, x.c0) = (fs * 1e6, lm * 1e-3, c0 * 1e-12);
                ui.label(
                    egui::RichText::new(format!(
                        "Its two resonances lie {:.1} kHz apart; Q {:.0}.",
                        x.span() / 1e3,
                        x.q()
                    ))
                    .weak(),
                );
            }),
            Family::Lc(_) => card(ui, "Ladder", |ui| {
                ui.radio_value(&mut a.coil, false, "Starts with a branch to ground");
                ui.radio_value(&mut a.coil, true, "Starts with a branch in line");
            }),
        }
        if !matches!(a.family, Family::Crystal | Family::Lc(_) | Family::Ltcc) {
            card(ui, "Metal", |ui| {
                egui::Grid::new("filter-metal")
                    .num_columns(2)
                    .show(ui, |ui| {
                        field(ui, "Roughness (µm RMS)", &mut a.rough, 0.02, 0.0..=20.0);
                    });
                let [lo, hi] = [a.band.lo, a.band.hi];
                let f = if a.family.low_pass() {
                    hi
                } else {
                    (lo * hi).sqrt()
                };
                let k = trace_core::sim::loss::rough(f * 1e9, a.rough);
                ui.label(
                    egui::RichText::new(format!(
                        "Loses {k:.2} times what smooth metal does at {f:.3} GHz. Rolled copper is about 0.3 µm, standard foil 1 to 2.5."
                    ))
                    .weak(),
                );
            });
        }
    }

    fn answer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, board: Option<&Board>) {
        let Some(m) = self.made.clone() else {
            ui.add_space(120.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new("Say the band and press Design.")
                        .weak()
                        .size(16.0),
                );
            });
            return;
        };
        if self.from.is_some_and(|f| f != self.ask) {
            ui.label(
                egui::RichText::new("The fields have changed: Design again to see it.").weak(),
            );
        }
        for w in m.warnings(self.min_gap) {
            ui.colored_label(ui.visuals().warn_fg_color, format!("⚠ {w}"));
        }
        // The 3D solve of this very design, or of the one before it.
        let sizes = m.sizes();
        let solved = (self.runs.iter()).rfind(|r| r.0.sizes() == sizes);
        let own = solved.is_some();
        card(ui, "Response", |ui| {
            plot(ui, &m, solved);
            if let Some(up) = solved.map(|r| lift(&r.0)).filter(|u| *u > 1.0005) {
                ui.label(
                    egui::RichText::new(format!(
                        "The solver has the copper without its thickness: its frequencies are shown {:.1} % up, where the real copper answers.",
                        100.0 * (up - 1.0)
                    ))
                    .weak(),
                );
            }
            let [lo, hi] = m.edges();
            let f = m.sweep(601);
            let r = m.response(&f);
            let band: Vec<&[f64; 2]> = (f.iter().zip(&r))
                .filter(|(f, _)| **f >= lo && **f <= hi)
                .map(|(_, r)| r)
                .collect();
            let far = |k: usize, least: bool| {
                let v = band.iter().map(|r| r[k]);
                if least {
                    v.fold(f64::MAX, f64::min)
                } else {
                    v.fold(f64::MIN, f64::max)
                }
            };
            let stop = m
                .ladder()
                .is_some_and(|_| matches!(m, Made::Lc(trace_core::filter_ladder::Pass::Stop, ..)));
            if !stop && !band.is_empty() {
                ui.label(format!(
                    "In the band: S11 up to {:.1} dB, loss {:.2} to {:.2} dB.",
                    far(0, false),
                    -far(1, false),
                    -far(1, true)
                ));
            }
        });
        if let Some(l) = m.ladder() {
            card(ui, "Circuit", |ui| circuit(ui, l));
        } else if let Some(s) = m.sketch() {
            let title = match &m {
                Made::Printed(p) if p.spec.cavity.is_some() => "Box, seen from its broad side",
                Made::Printed(_) | Made::Siw(_) => "Copper",
                Made::Suspended(_) => "Copper: upper face, and lower face darker",
                Made::Ltcc(_) => "Parts, laid out one by one: coils over their plates",
                Made::Ceramic(_) => "Blocks, grounded at the lower end",
                Made::Waveguide(_) => "Guide, seen from its broad side",
                _ => "Cans, cut through the coils",
            };
            card(ui, title, |ui| drawing(ui, &s));
        }
        card(ui, "Dimensions", |ui| {
            let rows = m.sizes();
            egui::Grid::new("filter-sizes")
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
        let mut back = None;
        let mut loaded = None;
        let model = m.model();
        if let Ok(model) = &model {
            card(ui, "3D check", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Unknowns up to");
                    ui.add(
                        egui::DragValue::new(&mut self.unknowns)
                            .range(30_000..=2_000_000)
                            .speed(1000.0),
                    );
                    if ui
                        .add_enabled(!busy, egui::Button::new("Solve in 3D"))
                        .on_hover_text("The full-wave field solver on this very shape")
                        .clicked()
                    {
                        self.solve(ctx);
                    }
                    if own && matches!(m, Made::Printed(_) | Made::Siw(_) | Made::Suspended(_)) {
                        let b = ui
                            .add_enabled(!busy, egui::Button::new("Correct the dimensions"))
                            .on_hover_text("Moves the dimensions by what the 3D solve showed them to be off, then solves again");
                        if b.clicked() {
                            if let Some(next) = m.corrected(&self.runs) {
                                self.made = Some(next);
                                self.solve(ctx);
                            }
                        }
                    }
                    if matches!(m, Made::Printed(_) | Made::Siw(_) | Made::Suspended(_))
                        && ui
                            .add_enabled(!busy, egui::Button::new("Load S from a file…"))
                            .on_hover_text("A Touchstone file of this same filter, from HFSS or a network analyser: shown beside the design, and the dimensions can be corrected from it")
                            .clicked()
                    {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Touchstone", &["s2p"])
                            .pick_file()
                        {
                            loaded = Some(
                                std::fs::read_to_string(&p)
                                    .map_err(|e| e.to_string())
                                    .and_then(|t| trace_core::filter_any::run_from_file(&m, &t)),
                            );
                        }
                    }
                    if ui.button("Show the model").clicked() {
                        let [lo, hi] = m.edges();
                        let f = if lo <= 0.0 { hi } else { (lo * hi).sqrt() };
                        let whole = m.model_whole().unwrap_or_else(|_| model.clone());
                        self.to_3d = Some((whole, "Filter".into(), f));
                    }
                });
                for (i, r) in self.runs.iter().enumerate() {
                    let [lo, hi] = r.0.edges();
                    let worst = (r.1.iter().zip(&r.2))
                        .filter(|(f, _)| **f >= lo && **f <= hi)
                        .map(|(_, s)| 20.0 * s[0].max(1e-9).log10())
                        .fold(f64::MIN, f64::max);
                    ui.horizontal(|ui| {
                        ui.label(format!(
                            "Solve {}: S11 in the band up to {worst:.1} dB",
                            i + 1
                        ));
                        if r.0.sizes() == sizes {
                            ui.label(egui::RichText::new("shown").weak());
                        } else if ui
                            .add_enabled(!busy, egui::Button::new("Go back to it"))
                            .clicked()
                        {
                            back = Some(r.0.as_board());
                        }
                    });
                    if let Some(c) = &self.care[i] {
                        ui.colored_label(ui.visuals().warn_fg_color, format!("⚠ {c}"));
                    }
                }
            });
        } else if let Err(e) = &model {
            if m.ladder().is_none() {
                ui.label(egui::RichText::new(e).weak());
            }
        }
        match loaded {
            Some(Ok(r)) => {
                self.runs.push(r);
                self.care.push(None);
                self.note = None;
            }
            Some(Err(e)) => self.note = Some(e),
            None => {}
        }
        if back.is_some() {
            self.made = back;
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(sub) = m.laminate() {
                if ui
                    .add_enabled(board.is_some(), egui::Button::new("Place on the board"))
                    .on_hover_text("Its copper and holes hang from the pointer, on the top layer (a stripline's on the second)")
                    .clicked()
                {
                    let n = board.map_or(2, |b| {
                        let cu = |l: &&trace_core::StackLayer| l.kind == LayerKind::Copper;
                        b.stackup.layers.iter().filter(cu).count()
                    });
                    self.place = if sub.strip {
                        m.clip(1, [0, 2.min(n.max(1) as u8 - 1)])
                    } else {
                        m.clip(0, [0, 1.min(n.max(1) as u8 - 1)])
                    };
                }
                if ui.button("Save as a board…").clicked() {
                    self.note = save_board(&m).or(self.note.take());
                }
            }
            if matches!(m, Made::Suspended(_)) && ui.button("Save as a board…").clicked() {
                self.note = save_board(&m).or(self.note.take());
            }
            if model.is_ok() && ui.button("HFSS script…").clicked() {
                if let Some(p) = file("HFSS script", "py", "filter_hfss.py") {
                        match m.hfss(self.unknowns, "Trace filter") {
                            Ok(e) => self.note = Some(put(&p, &e.script)),
                            Err(e) => self.note = Some(e),
                        }
                    }
            }
            if let Some(l) = m.ladder() {
                if ui.button("SPICE deck…").clicked() {
                    if let Some(p) = file("SPICE deck", "cir", "filter.cir") {
                        let f = m.sweep(2);
                        let t = l.deck("Filter designed in Trace", f[0] * 1e9, f[1] * 1e9);
                        self.note = Some(put(&p, &t));
                    }
                }
            }
            if !matches!(m, Made::Helical(_)) && ui.button("Touchstone…").clicked() {
                if let (Some(p), Ok(t)) = (file("Touchstone", "s2p", "filter.s2p"), m.touchstone()) {
                    self.note = Some(put(&p, &t));
                }
            }
        });
    }
}

/// How fast the skirts fall, in words.
fn skirt(a: &Ask, ripple: f64) -> String {
    let shape = match a.band.shape {
        Shape::Butterworth => Shape::Butterworth,
        Shape::Chebyshev(_) => Shape::Chebyshev(ripple),
    };
    let n = a.band.order;
    let one = a.family.low_pass() || a.family == Family::Lc(trace_core::filter_ladder::Pass::High);
    if one {
        return format!("{:.0} dB an octave past the edge.", shape.loss_db(n, 2.0));
    }
    if a.family == Family::Suspended {
        return format!(
            "{:.0} dB down at {:.3} GHz, {:.0} dB at {:.3} GHz.",
            shape.loss_db(n, 1.25),
            a.band.lo / 1.25,
            shape.loss_db(a.low, 1.25),
            a.band.hi * 1.25
        );
    }
    let b = Band { shape, ..a.band };
    if !(b.lo > 0.0 && b.hi > b.lo) {
        return String::new();
    }
    let f = b.hi + (b.hi - b.lo) / 2.0;
    format!(
        "{:.1} % wide; {:.0} dB down at {:.4} GHz.",
        100.0 * b.fbw(),
        shape.loss_db(n, b.to_low_pass(f)),
        f
    )
}

fn field(
    ui: &mut egui::Ui,
    label: &str,
    v: &mut f64,
    speed: f64,
    range: std::ops::RangeInclusive<f64>,
) {
    ui.label(label);
    ui.add(
        egui::DragValue::new(v)
            .speed(speed)
            .range(range)
            .max_decimals(6),
    );
    ui.end_row();
}

/// The board's top copper and the dielectric to the copper next under it.
fn from_board(b: &Board, a: &mut Ask) {
    let l = &b.stackup.layers;
    let cu: Vec<usize> = (0..l.len())
        .filter(|&i| l[i].kind == LayerKind::Copper)
        .collect();
    // A stripline runs on the second copper, between the first and third.
    let (from, to, on) = match (a.sub.strip, cu.as_slice()) {
        (true, [a, s, b, ..]) => (*a, *b, *s),
        (false, [a, b, ..]) => (*a, *b, *a),
        _ => return,
    };
    let mid = &l[from + 1..to];
    let h: f64 = mid.iter().map(|q| q.thickness.mm()).sum();
    let die = || mid.iter().filter(|q| q.dielectric_constant.is_some());
    let sum: f64 = die().map(|q| q.thickness.mm()).sum();
    if h <= 0.0 || sum <= 0.0 {
        return;
    }
    // Layers over each other: thickness over constant adds up.
    let over: f64 = die()
        .map(|q| q.thickness.mm() / q.dielectric_constant.unwrap_or(4.3))
        .sum();
    a.sub.er = sum / over;
    a.sub.tand = die()
        .map(|q| q.thickness.mm() * q.loss_tangent.unwrap_or(0.02))
        .sum::<f64>()
        / sum;
    a.sub.h = h;
    a.sub.t = l[on].thickness.mm();
    if let Some(r) = l[on].roughness_um {
        a.rough = r;
    }
}

fn plot(ui: &mut egui::Ui, m: &Made, solved: Option<&Run>) {
    let w = ui.available_width().clamp(300.0, 900.0);
    let (rect, at) = ui.allocate_exact_size(egui::vec2(w, 260.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let r = egui::Rect::from_min_max(
        rect.min + egui::vec2(40.0, 8.0),
        rect.max - egui::vec2(10.0, 22.0),
    );
    let f = m.sweep((r.width() as usize).clamp(200, 900));
    let (fa, fb) = (f[0], f[f.len() - 1]);
    let s = m.response(&f);
    const LOW: f64 = -60.0;
    let x = |q: f64| r.left() + r.width() * ((q - fa) / (fb - fa)) as f32;
    let y = |d: f64| r.top() + r.height() * (d.clamp(LOW, 0.0) / LOW) as f32;
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let weak = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(11.0);
    let [lo, hi] = m.edges();
    let band = egui::Rect::from_min_max(
        egui::pos2(x(lo.max(fa)), r.top()),
        egui::pos2(x(hi.min(fb)), r.bottom()),
    );
    p.rect_filled(band, 0.0, S21.gamma_multiply(0.08));
    for i in 0..=6 {
        let d = f64::from(-10 * i);
        p.line_segment(
            [egui::pos2(r.left(), y(d)), egui::pos2(r.right(), y(d))],
            grid,
        );
        let at = egui::pos2(r.left() - 4.0, y(d));
        p.text(
            at,
            egui::Align2::RIGHT_CENTER,
            format!("{d:.0}"),
            font.clone(),
            weak,
        );
        let q = fa + (fb - fa) * f64::from(i) / 6.0;
        p.line_segment(
            [egui::pos2(x(q), r.top()), egui::pos2(x(q), r.bottom())],
            grid,
        );
        let at = egui::pos2(x(q), r.bottom() + 3.0);
        let align = if i == 6 {
            egui::Align2::RIGHT_TOP
        } else {
            egui::Align2::CENTER_TOP
        };
        p.text(at, align, hz(q, fb - fa), font.clone(), weak);
    }
    for (k, c) in [(0, S11), (1, S21)] {
        let pts = (f.iter().zip(&s))
            .map(|(f, s)| egui::pos2(x(*f), y(s[k])))
            .collect();
        p.add(egui::Shape::line(pts, Stroke::new(1.8_f32, c)));
        if let Some((_, f3, s3)) = solved {
            for (f, s) in f3.iter().zip(s3) {
                if (fa..=fb).contains(f) {
                    let d = 20.0 * s[k].max(1e-9).log10();
                    p.circle_stroke(egui::pos2(x(*f), y(d)), 2.6, Stroke::new(1.3_f32, c));
                }
            }
        }
    }
    let mut key = egui::pos2(r.left() + 8.0, r.bottom() - 8.0);
    let tail = if solved.is_some() {
        "   lines: design, circles: 3D"
    } else {
        ""
    };
    for (t, c) in [("S11", S11), ("S21", S21), (tail, weak)] {
        let q = p.text(
            key,
            egui::Align2::LEFT_BOTTOM,
            t,
            egui::FontId::proportional(12.0),
            c,
        );
        key.x = q.right() + 10.0;
    }
    if let Some(q) = at.hover_pos().filter(|q| r.contains(*q)) {
        let g = fa + (fb - fa) * f64::from((q.x - r.left()) / r.width());
        let v = m.response(&[g])[0];
        p.line_segment(
            [egui::pos2(q.x, r.top()), egui::pos2(q.x, r.bottom())],
            Stroke::new(1.0_f32, weak),
        );
        at.on_hover_text(format!(
            "{}\nS11 {:.2} dB\nS21 {:.2} dB",
            hz(g, fb - fa),
            v[0],
            v[1]
        ));
    }
}

/// `f` GHz with enough digits for a plot `span` GHz wide.
fn hz(f: f64, span: f64) -> String {
    let (k, u) = if f >= 1.0 { (1.0, "GHz") } else { (1e3, "MHz") };
    let d = (1.7 - (span * k).log10()).ceil().clamp(0.0, 7.0) as usize;
    format!("{:.d$} {u}", f * k)
}

fn drawing(ui: &mut egui::Ui, s: &trace_core::filter_any::Sketch) {
    let f = s.frame;
    let (w, h) = (f[2] - f[0], f[3] - f[1]);
    let wide = ui.available_width().min(900.0);
    let k = (f64::from(wide) - 4.0) / w;
    let k = k.min(260.0 / h) as f32;
    let size = egui::vec2(wide, h as f32 * k + 26.0);
    let (r, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter_at(r);
    let left = r.center().x - w as f32 * k / 2.0;
    let at = |x: f64, y: f64| {
        egui::pos2(
            left + (x - f[0]) as f32 * k,
            r.top() + 2.0 + (f[3] - y) as f32 * k,
        )
    };
    let frame = egui::Rect::from_two_pos(at(f[0], f[1]), at(f[2], f[3]));
    p.rect(
        frame,
        2.0,
        ui.visuals().extreme_bg_color,
        Stroke::new(1.5_f32, ui.visuals().weak_text_color()),
    );
    for m in &s.under {
        p.rect_filled(
            egui::Rect::from_two_pos(at(m[0], m[1]), at(m[2], m[3])),
            0.0,
            METAL.gamma_multiply(0.5),
        );
    }
    for m in &s.metal {
        p.rect_filled(
            egui::Rect::from_two_pos(at(m[0], m[1]), at(m[2], m[3])),
            0.0,
            METAL,
        );
    }
    for v in &s.shapes {
        let v = v.iter().map(|q| at(q[0], q[1])).collect();
        p.add(egui::Shape::convex_polygon(v, METAL, Stroke::NONE));
    }
    // Holes stand out on the copper; a coil's wire is copper itself.
    for q in &s.rounds {
        let on =
            (s.metal.iter()).any(|m| m[0] <= q[0] && q[0] <= m[2] && m[1] <= q[1] && q[1] <= m[3]);
        let c = if on {
            ui.visuals().extreme_bg_color
        } else {
            METAL
        };
        p.circle_filled(at(q[0], q[1]), (q[2] / 2.0) as f32 * k, c);
    }
    p.text(
        egui::pos2(r.center().x, r.bottom()),
        egui::Align2::CENTER_BOTTOM,
        format!("{w:.1} × {h:.1} mm"),
        egui::FontId::proportional(12.0),
        ui.visuals().weak_text_color(),
    );
}

/// The ladder as a circuit: branches in line above, to ground below.
fn circuit(ui: &mut egui::Ui, l: &Ladder) {
    let n = l.branches.len();
    let wide = ui.available_width().min(900.0);
    let step = (wide - 60.0) / n as f32;
    let step = step.min(90.0);
    let (r, _) = ui.allocate_exact_size(egui::vec2(wide, 150.0), egui::Sense::hover());
    let p = ui.painter_at(r);
    let ink = Stroke::new(1.5_f32, ui.visuals().text_color());
    let (rail, low) = (r.top() + 42.0, r.bottom() - 14.0);
    let x0 = r.center().x - step * n as f32 / 2.0;
    let font = egui::FontId::proportional((step / 4.5).clamp(9.0, 12.0));
    let (mut nl, mut nc, mut nx) = (0, 0, 0);
    let dot = |x: f32| {
        p.circle_stroke(egui::pos2(x, rail), 3.0, ink);
    };
    dot(x0 - 14.0);
    dot(x0 + step * n as f32 + 14.0);
    p.line_segment([egui::pos2(x0 - 11.0, rail), egui::pos2(x0, rail)], ink);
    let end = x0 + step * n as f32;
    p.line_segment([egui::pos2(end, rail), egui::pos2(end + 11.0, rail)], ink);
    for (i, b) in l.branches.iter().enumerate() {
        let mid = x0 + step * (i as f32 + 0.5);
        let (a, z) = if b.shunt {
            p.line_segment(
                [
                    egui::pos2(mid - step / 2.0, rail),
                    egui::pos2(mid + step / 2.0, rail),
                ],
                ink,
            );
            (egui::pos2(mid, rail), egui::pos2(mid, low))
        } else {
            (
                egui::pos2(mid - step / 2.0, rail),
                egui::pos2(mid + step / 2.0, rail),
            )
        };
        let mut names = Vec::new();
        part(&p, *b, a, z, ink, &mut |c: char| {
            let k = match c {
                'L' => &mut nl,
                'C' => &mut nc,
                _ => &mut nx,
            };
            *k += 1;
            names.push(format!("{c}{k}"));
        });
        if b.shunt {
            for (w, y) in [(8.0, 0.0), (5.0, 3.0), (2.0, 6.0)] {
                p.line_segment(
                    [egui::pos2(mid - w, low + y), egui::pos2(mid + w, low + y)],
                    ink,
                );
            }
        }
        let tank = matches!(b.part, Part::Tank(..));
        let (at, how) = if b.shunt {
            (
                egui::pos2(mid + if tank { 20.0 } else { 13.0 }, (rail + low) / 2.0),
                egui::Align2::LEFT_CENTER,
            )
        } else {
            (
                egui::pos2(mid, rail - if tank { 18.0 } else { 12.0 }),
                egui::Align2::CENTER_BOTTOM,
            )
        };
        p.text(
            at,
            how,
            names.join("\n"),
            font.clone(),
            ui.visuals().weak_text_color(),
        );
    }
}

/// One branch from `a` to `z`; `name` is told each part's letter.
fn part(
    p: &egui::Painter,
    b: Branch,
    a: egui::Pos2,
    z: egui::Pos2,
    ink: Stroke,
    name: &mut dyn FnMut(char),
) {
    let v = z - a;
    let (len, along) = (v.length(), v.normalized());
    let side = egui::vec2(-along.y, along.x);
    let at = |s: f32, o: f32| a + along * s + side * o;
    // `mid`: where along the branch; `off`: how far beside it.
    let coil = |mid: f32, off: f32| {
        let (n, r) = (4, 3.6);
        let from = mid - n as f32 * r;
        let pts = (0..=48)
            .map(|k| {
                let t = k as f32 / 48.0 * n as f32;
                let q = t.fract() * std::f32::consts::PI;
                let bump = if k == 48 { 0.0 } else { q.sin() };
                at(from + 2.0 * r * t, off - 5.0 * bump)
            })
            .collect();
        p.add(egui::Shape::line(pts, ink));
        (from, mid + n as f32 * r)
    };
    let plates = |mid: f32, off: f32| {
        for s in [-2.5, 2.5] {
            p.line_segment([at(mid + s, off - 7.0), at(mid + s, off + 7.0)], ink);
        }
        (mid - 2.5, mid + 2.5)
    };
    let wire = |s: f32, e: f32, off: f32| {
        p.line_segment([at(s, off), at(e, off)], ink);
    };
    let mid = len / 2.0;
    match b.part {
        Part::L(_) => {
            name('L');
            let (s, e) = coil(mid, 0.0);
            wire(0.0, s, 0.0);
            wire(e, len, 0.0);
        }
        Part::C(_) => {
            name('C');
            let (s, e) = plates(mid, 0.0);
            wire(0.0, s, 0.0);
            wire(e, len, 0.0);
        }
        Part::Series(..) => {
            name('L');
            name('C');
            let (s, e) = coil(len * 0.36, 0.0);
            let (s2, e2) = plates(len * 0.8, 0.0);
            wire(0.0, s, 0.0);
            wire(e, s2, 0.0);
            wire(e2, len, 0.0);
        }
        Part::Tank(..) => {
            name('L');
            name('C');
            let (from, to) = (mid - 20.0, mid + 20.0);
            let (s, e) = coil(mid, -6.0);
            wire(from, s, -6.0);
            wire(e, to, -6.0);
            let (s, e) = plates(mid, 9.0);
            wire(from, s, 9.0);
            wire(e, to, 9.0);
            for s in [from, to] {
                p.line_segment([at(s, -6.0), at(s, 9.0)], ink);
            }
            wire(0.0, from, 0.0);
            wire(to, len, 0.0);
        }
        Part::Crystal(_) => {
            name('X');
            for s in [-6.0, 6.0] {
                p.line_segment([at(mid + s, -7.0), at(mid + s, 7.0)], ink);
            }
            let c = [
                at(mid - 3.0, -8.0),
                at(mid + 3.0, -8.0),
                at(mid + 3.0, 8.0),
                at(mid - 3.0, 8.0),
            ];
            p.add(egui::Shape::closed_line(c.to_vec(), ink));
            wire(0.0, mid - 6.0, 0.0);
            wire(mid + 6.0, len, 0.0);
        }
    }
}

fn file(what: &str, ext: &str, name: &str) -> Option<std::path::PathBuf> {
    rfd::FileDialog::new()
        .add_filter(what, &[ext])
        .set_file_name(name)
        .save_file()
}

fn put(p: &std::path::Path, text: &str) -> String {
    match std::fs::write(p, text) {
        Ok(()) => format!("Wrote {}", p.display()),
        Err(e) => format!("{}: {e}", p.display()),
    }
}

fn save_board(f: &Made) -> Option<String> {
    let p = rfd::FileDialog::new()
        .add_filter("Trace board", &["tracepcb"])
        .add_filter("Altium board", &["PcbDoc"])
        .set_file_name("filter.tracepcb")
        .save_file()?;
    let done = f.to_board().and_then(|b| {
        let ext = p.extension().unwrap_or_default();
        if ext.eq_ignore_ascii_case("PcbDoc") {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            let d = trace_export::to_altium(&b, &name).map_err(|e| e.to_string())?;
            std::fs::write(&p, d).map_err(|e| e.to_string())
        } else {
            trace_core::file::save(&b, &p)
        }
    });
    Some(match done {
        Ok(()) => format!("Wrote {}", p.display()),
        Err(e) => e,
    })
}
