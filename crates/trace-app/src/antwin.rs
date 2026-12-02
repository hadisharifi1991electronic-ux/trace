//! The Antenna window: a parametric antenna (patch, stacked patch,
//! dipole, monopole) from its starting dimensions, solved with the 3D FEM:
//! S11, the far field's figures and polar cuts, a planar array of it, the
//! 3D model, and the HFSS / openEMS scripts and pattern page.

use eframe::egui::{self, Color32, Stroke};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::antenna::{band_score, band_sweep, Antenna};
use trace_core::farfield::{self, db, ArraySpec, FarField, Taper};
use trace_core::fem3d::{self, Model, Solution};
use trace_core::optimize::{self, Method, Space};

const C0: f64 = 299_792_458.0;

/// A finished solve: the antenna as solved (tuned, maybe), its S11 sweep
/// and the element's far field, with the tuning steps.
struct Done {
    ant: Antenna,
    sol: Solution,
    ff: FarField,
    steps: Vec<(String, f64, f64)>,
}

struct Run {
    rx: mpsc::Receiver<Result<Done, String>>,
    line: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
}

pub struct AntennaWindow {
    pub open: bool,
    kind: usize,
    f_ghz: f64,
    er: f64,
    tand: f64,
    h: f64,
    ant: Antenna,
    dof: usize,
    /// Element order of the 3D FEM: 1 gives a finer mesh for the same
    /// unknowns (an SMA's pin, thin gaps).
    order: usize,
    tune: usize,
    run: Option<Run>,
    done: Option<Done>,
    /// The element's pattern, or the array's.
    shown: Option<FarField>,
    array_on: bool,
    nx: usize,
    ny: usize,
    dx: f64,
    dy: f64,
    steer: (f64, f64),
    taper: Taper,
    note: Option<String>,
    /// A model for the 3D window, taken by the app.
    to_3d: Option<(Model, String, f64)>,
    /// Solve on the next frame (`TRACE_OPEN=antenna:...`).
    autostart: bool,
    opt: Opt,
    /// Optimise this dimension on the next frame (tests).
    opt_key: Option<String>,
    /// Dimensions to tick, with limits, once the list is made
    /// (`TRACE_OPEN=...:vary=...`), and whether to start then.
    opt_vary: Option<Vec<(String, f64, f64)>>,
    opt_go: bool,
    /// Show the Optimise section open.
    opt_open: bool,
}

/// The Optimise section: method, budget, band, what to vary.
struct Opt {
    method: Method,
    budget: usize,
    band: (f64, f64),
    two: bool,
    /// The goal: S11 at or below this (dB) over the band.
    goal: f64,
    /// Per dimension: varied, and its limits (mm).
    vary: Vec<(String, bool, f64, f64)>,
    run: Option<OptRun>,
    /// One line per solve.
    log: Arc<Mutex<Vec<String>>>,
    /// Every solve's S11, for the goal view.
    trials: Arc<Mutex<Vec<Trial>>>,
}

/// One optimiser solve, for the goal view.
struct Trial {
    dims: String,
    /// Worst (highest) S11 in the band, dB; NaN when the solve failed.
    worst: f64,
    score: f64,
    /// S11 (GHz, dB).
    curve: Vec<(f64, f64)>,
}

struct OptRun {
    rx: mpsc::Receiver<Result<Antenna, String>>,
    stop: Arc<AtomicBool>,
}

impl Opt {
    fn new() -> Opt {
        Opt {
            method: Method::Bayes,
            budget: 20,
            band: (0.0, 0.0),
            two: false,
            goal: -10.0,
            vary: Vec::new(),
            run: None,
            log: Arc::new(Mutex::new(Vec::new())),
            trials: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl Default for AntennaWindow {
    fn default() -> Self {
        let f = 2.45;
        AntennaWindow {
            open: false,
            kind: 0,
            f_ghz: f,
            er: 4.4,
            tand: 0.02,
            h: 1.6,
            ant: Antenna::new(Antenna::KINDS[0], f, 4.4, 0.02, 1.6).expect("kind"),
            dof: 350_000,
            order: 2,
            tune: 0,
            run: None,
            done: None,
            shown: None,
            array_on: false,
            nx: 4,
            ny: 4,
            dx: C0 / (f * 1e9) / 2.0 * 1e3,
            dy: C0 / (f * 1e9) / 2.0 * 1e3,
            steer: (0.0, 0.0),
            taper: Taper::Uniform,
            note: None,
            to_3d: None,
            autostart: false,
            opt: Opt::new(),
            opt_key: None,
            opt_vary: None,
            opt_go: false,
            opt_open: false,
        }
    }
}

impl AntennaWindow {
    /// A model the user asked to see in the 3D window (taken once).
    pub fn take_3d(&mut self) -> Option<(Model, String, f64)> {
        self.to_3d.take()
    }

    /// Opens on `KIND:GHZ[:UNKNOWNS]` and solves (for tests and
    /// screenshots).
    pub fn open_spec(&mut self, spec: &str) {
        let mut it = spec.split(':');
        if let Some(i) = it
            .next()
            .and_then(|k| Antenna::KINDS.iter().position(|x| *x == k))
        {
            self.kind = i;
        }
        if let Some(f) = it.next().and_then(|v| v.parse().ok()) {
            self.f_ghz = f;
        }
        if let Some(n) = it.next().and_then(|v| v.parse().ok()) {
            self.dof = n;
        }
        self.restart();
        self.open = true;
        // Then: opt=KEY,BUDGET optimises KEY (±10%) instead of solving;
        // order=1|2; nosolve; any other KEY=MM sets a dimension.
        let mut solve = true;
        for o in it {
            if let Some((key, budget)) = o.strip_prefix("opt=").and_then(|o| o.split_once(',')) {
                self.opt.budget = budget.parse().unwrap_or(4);
                self.opt_key = Some(key.to_string());
                solve = false;
            } else if o == "nosolve" {
                solve = false;
            } else if let Some(list) = o.strip_prefix("vary=") {
                // vary=KEY/LO/HI+KEY/LO/HI...: those ticked, with limits;
                // band=LO/HI GHz, budget=N, two=1, goal=DB, method=NAME; optimise=1
                // starts it.
                let v: Vec<(String, f64, f64)> = list
                    .split('+')
                    .filter_map(|e| {
                        let p: Vec<&str> = e.split('/').collect();
                        match (
                            p.first(),
                            p.get(1).and_then(|x| x.parse().ok()),
                            p.get(2).and_then(|x| x.parse().ok()),
                        ) {
                            (Some(k), Some(lo), Some(hi)) => Some((k.to_string(), lo, hi)),
                            _ => None,
                        }
                    })
                    .collect();
                self.opt_vary = Some(v);
                solve = false;
            } else if let Some(b) = o.strip_prefix("band=") {
                if let Some((lo, hi)) = b.split_once('/') {
                    if let (Ok(lo), Ok(hi)) = (lo.parse(), hi.parse()) {
                        self.opt.band = (lo, hi);
                    }
                }
            } else if let Some(m) = o.strip_prefix("method=") {
                if let Some(m) = Method::parse(m) {
                    self.opt.method = m;
                }
            } else if let Some((k, v)) = o.split_once('=') {
                match (k, v.parse::<f64>()) {
                    ("order", Ok(n)) if n == 1.0 || n == 2.0 => self.order = n as usize,
                    ("budget", Ok(n)) if n >= 2.0 => self.opt.budget = n as usize,
                    ("two", Ok(n)) => self.opt.two = n != 0.0,
                    ("goal", Ok(g)) => self.opt.goal = -g.abs(),
                    ("optimise", Ok(n)) => self.opt_go = n != 0.0,
                    (_, Ok(x)) => {
                        self.ant.set(k, x);
                    }
                    _ => {}
                }
            }
        }
        self.autostart = solve;
    }

    fn kind_name(&self) -> &'static str {
        Antenna::KINDS[self.kind]
    }

    fn restart(&mut self) {
        if let Some(a) = Antenna::new(self.kind_name(), self.f_ghz, self.er, self.tand, self.h) {
            self.ant = a;
        }
        let half = C0 / (self.f_ghz * 1e9) / 2.0 * 1e3;
        self.dx = (half * 10.0).round() / 10.0;
        self.dy = self.dx;
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        if std::mem::take(&mut self.autostart) {
            self.start(ctx);
        }
        if let Some(r) = &self.opt.run {
            match r.rx.try_recv() {
                Ok(Ok(best)) => {
                    // Show the best design solved in full.
                    self.ant = best;
                    self.opt.run = None;
                    self.start(ctx);
                }
                Ok(Err(e)) => {
                    self.note = Some(e);
                    self.opt.run = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(500))
                }
                Err(mpsc::TryRecvError::Disconnected) => self.opt.run = None,
            }
        }
        if let Some(r) = &self.run {
            match r.rx.try_recv() {
                Ok(Ok(d)) => {
                    self.ant = d.ant;
                    self.done = Some(d);
                    self.run = None;
                    self.reshape();
                }
                Ok(Err(e)) => {
                    self.note = Some(e);
                    self.run = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(250))
                }
                Err(mpsc::TryRecvError::Disconnected) => self.run = None,
            }
        }
        let mut open = self.open;
        egui::Window::new("Antenna")
            .open(&mut open)
            .default_pos([60.0, 70.0])
            .default_size([760.0, 720.0])
            .vscroll(true)
            .show(ctx, |ui| self.body(ui, ctx));
        self.open = open;
    }

    /// The pattern shown: the element's, or the array's of it.
    fn reshape(&mut self) {
        self.shown = self.done.as_ref().map(|d| {
            if self.array_on {
                d.ff.array(&self.spec())
            } else {
                d.ff.clone()
            }
        });
    }

    fn spec(&self) -> ArraySpec {
        ArraySpec {
            nx: self.nx.max(1),
            ny: self.ny.max(1),
            dx: self.dx * 1e-3,
            dy: self.dy * 1e-3,
            steer: self.steer,
            taper: self.taper,
        }
    }

    fn body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let busy = self.run.is_some() || self.opt.run.is_some();
        ui.horizontal_wrapped(|ui| {
            ui.label("Kind");
            let before = self.kind;
            egui::ComboBox::from_id_salt("ant-kind")
                .selected_text(label(self.kind_name()))
                .show_ui(ui, |ui| {
                    for (i, k) in Antenna::KINDS.iter().enumerate() {
                        ui.selectable_value(&mut self.kind, i, label(k));
                    }
                });
            ui.label("at");
            ui.add(
                egui::DragValue::new(&mut self.f_ghz)
                    .speed(0.01)
                    .range(0.1..=100.0)
                    .suffix(" GHz"),
            );
            if self.kind_name() == "patch_inset" {
                ui.label("on εr");
                ui.add(
                    egui::DragValue::new(&mut self.er)
                        .speed(0.01)
                        .range(1.0..=20.0),
                );
                ui.label("tan δ");
                ui.add(
                    egui::DragValue::new(&mut self.tand)
                        .speed(0.001)
                        .range(0.0..=0.1),
                );
                ui.label("h");
                ui.add(
                    egui::DragValue::new(&mut self.h)
                        .speed(0.01)
                        .range(0.05..=10.0)
                        .suffix(" mm"),
                );
            }
            if self.kind != before
                || ui
                    .button("Starting dimensions")
                    .on_hover_text("From the textbook formulas for this frequency (and laminate)")
                    .clicked()
            {
                self.restart();
                self.done = None;
                self.shown = None;
            }
        });
        ui.collapsing("Dimensions (mm)", |ui| {
            egui::Grid::new("ant-dims").num_columns(6).show(ui, |ui| {
                for (i, k) in self.ant.keys().iter().enumerate() {
                    let mut v = self.ant.get(k).unwrap_or(0.0);
                    ui.label(*k);
                    let changed = if matches!(*k, "sma" | "parasitic" | "standoffs") {
                        let mut b = v != 0.0;
                        let c = ui.checkbox(&mut b, "").changed();
                        v = b as u8 as f64;
                        c
                    } else {
                        ui.add(egui::DragValue::new(&mut v).speed(0.05).max_decimals(3))
                            .changed()
                    };
                    if changed {
                        self.ant.set(k, v);
                    }
                    if i % 3 == 2 {
                        ui.end_row();
                    }
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.dof)
                    .speed(10_000)
                    .range(50_000..=2_000_000)
                    .prefix("up to ")
                    .suffix(" unknowns"),
            )
            .on_hover_text("Mesh limit of the 3D FEM: about 10 kB of memory each");
            egui::ComboBox::from_id_salt("ant_order")
                .selected_text(if self.order == 1 {
                    "order 1"
                } else {
                    "order 2"
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.order, 1, "order 1")
                        .on_hover_text(
                            "First-order elements: a finer mesh, for coax feeds and thin parts",
                        );
                    ui.selectable_value(&mut self.order, 2, "order 2");
                })
                .response
                .on_hover_text("Element order of the 3D FEM");
            ui.add(
                egui::DragValue::new(&mut self.tune)
                    .range(0..=6)
                    .prefix("tune ")
                    .suffix(" solves"),
            )
            .on_hover_text(
                "Before the final solve, up to this many solves that move the resonant size \
                 until the S11 dip sits on the frequency (0: solve as it is)",
            );
            if ui
                .add_enabled(!busy, egui::Button::new("Solve (3D FEM)"))
                .clicked()
            {
                self.start(ctx);
            }
            if let Some(r) = &self.run {
                ui.spinner();
                if ui.button("Stop").clicked() {
                    r.stop.store(true, Ordering::Relaxed);
                }
                if let Ok(l) = r.line.lock() {
                    ui.weak(l.as_str());
                }
            }
            if ui.button("3D model").clicked() {
                match self.ant.model() {
                    Ok(m) => {
                        self.to_3d = Some((m, label(self.kind_name()).to_string(), self.f_ghz))
                    }
                    Err(e) => self.note = Some(e),
                }
            }
        });
        self.optimise_ui(ui, ctx);
        if let Some(n) = &self.note {
            ui.colored_label(Color32::from_rgb(230, 120, 100), n);
        }
        let Some(d) = &self.done else {
            ui.weak("Solve to see S11, the pattern and the gain.");
            self.exports(ui, false);
            return;
        };
        for (i, (dims, f, s)) in d.steps.iter().enumerate() {
            ui.weak(format!("tune {}: {dims}: dip {f:.3} GHz {s:.1} dB", i + 1));
        }
        s11_plot(ui, &d.sol, self.f_ghz);
        ui.label(s11_summary(&d.sol));
        // The array.
        ui.separator();
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            changed |= ui.checkbox(&mut self.array_on, "Array of it").changed();
            if self.array_on {
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut self.nx)
                            .range(1..=64)
                            .prefix("nx "),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut self.ny)
                            .range(1..=64)
                            .prefix("ny "),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut self.dx)
                            .speed(0.1)
                            .prefix("dx ")
                            .suffix(" mm"),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut self.dy)
                            .speed(0.1)
                            .prefix("dy ")
                            .suffix(" mm"),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut self.steer.0)
                            .range(0.0..=90.0)
                            .prefix("steer θ ")
                            .suffix("°"),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut self.steer.1)
                            .range(0.0..=359.0)
                            .prefix("φ ")
                            .suffix("°"),
                    )
                    .changed();
                egui::ComboBox::from_id_salt("ant-taper")
                    .selected_text(format!("{:?} taper", self.taper))
                    .show_ui(ui, |ui| {
                        for t in [Taper::Uniform, Taper::Cosine, Taper::Cosine2] {
                            changed |= ui
                                .selectable_value(&mut self.taper, t, format!("{t:?}"))
                                .changed();
                        }
                    });
            }
        });
        if self.array_on && self.spec().grating_lobe(self.f_ghz) {
            ui.colored_label(
                Color32::from_rgb(230, 160, 60),
                "The spacing lets a grating lobe into real space at this steering.",
            );
        }
        if self.array_on {
            ui.weak("Pattern multiplication of the isolated element: mutual coupling left out.");
        }
        if changed {
            self.reshape();
        }
        if let Some(ff) = &self.shown {
            ui.label(ff_summary(ff));
            ui.horizontal(|ui| {
                for cut in [0.0, 90.0] {
                    polar(ui, ff, cut);
                }
            });
        }
        self.exports(ui, true);
    }

    fn exports(&mut self, ui: &mut egui::Ui, solved: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Export");
            let title = format!("Trace {}", label(self.kind_name()));
            let setup = fem3d::Setup {
                f_adapt: self.f_ghz,
                sweep: sweep(self.f_ghz),
                max_unknowns: self.dof,
                order: self.order,
                ..fem3d::Setup::default()
            };
            if ui.button("HFSS script…").clicked() {
                if let Some(p) = save("HFSS script", "py", "antenna_hfss.py") {
                    self.note = Some(match self.ant.model() {
                        Ok(m) => write(&p, &trace_core::hfss::script(&m, &setup, &title).script),
                        Err(e) => e,
                    });
                }
            }
            if ui.button("openEMS script…").clicked() {
                if let Some(p) = save("openEMS script", "py", "antenna_openems.py") {
                    let stem = p
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("antenna")
                        .to_string();
                    self.note =
                        Some(
                            match self.ant.model().and_then(|m| {
                                trace_core::openems3d::script(&m, &setup, &title, &stem)
                            }) {
                                Ok(e) => write(&p, &e.script),
                                Err(e) => e,
                            },
                        );
                }
            }
            if solved {
                if ui.button("Pattern page (HTML)…").clicked() {
                    if let (Some(ff), Some(p)) = (
                        &self.shown,
                        save("Pattern page", "html", "antenna_pattern.html"),
                    ) {
                        let m = self.ant.model().ok();
                        self.note = Some(write(&p, &ff.html(&title, m.as_ref())));
                    }
                }
                if ui.button("Pattern (CSV)…").clicked() {
                    if let (Some(ff), Some(p)) =
                        (&self.shown, save("CSV", "csv", "antenna_gain.csv"))
                    {
                        self.note = Some(write(&p, &ff.csv(0)));
                    }
                }
                if ui.button("S11 (Touchstone)…").clicked() {
                    if let (Some(d), Some(p)) =
                        (&self.done, save("Touchstone", "s1p", "antenna.s1p"))
                    {
                        self.note = Some(write(&p, &d.sol.touchstone()));
                    }
                }
            }
        });
    }

    fn optimise_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // The dimensions offered, kept per kind: ±10% about the current.
        let keys = self.ant.keys();
        if self.opt.vary.len() != keys.len()
            || self.opt.vary.iter().zip(keys).any(|(v, k)| v.0 != *k)
        {
            self.opt.vary = keys
                .iter()
                .map(|k| {
                    let v = self.ant.get(k).unwrap_or(0.0);
                    (k.to_string(), false, r2(v * 0.9), r2(v * 1.1))
                })
                .collect();
        }
        if self.opt.band.1 <= self.opt.band.0 {
            self.opt.band = (r2(self.f_ghz * 0.97), r2(self.f_ghz * 1.03));
        }
        if let Some(v) = self.opt_vary.take() {
            for row in self.opt.vary.iter_mut() {
                row.1 = false;
                if let Some((_, lo, hi)) = v.iter().find(|x| x.0 == row.0) {
                    *row = (row.0.clone(), true, *lo, *hi);
                }
            }
            self.opt_open = true;
        }
        let busy = self.opt.run.is_some() || self.run.is_some();
        if (self.opt_key.is_some() || self.opt_go) && !busy {
            self.opt_go = false;
            self.optimise(ctx);
        }
        egui::CollapsingHeader::new("Optimise")
            .default_open(self.opt.run.is_some() || self.opt_open)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("ant-opt-method")
                        .selected_text(self.opt.method.name())
                        .show_ui(ui, |ui| {
                            for m in Method::ALL {
                                ui.selectable_value(&mut self.opt.method, m, m.name());
                            }
                        });
                    ui.add(
                        egui::DragValue::new(&mut self.opt.budget)
                            .range(2..=500)
                            .prefix("up to ")
                            .suffix(" solves"),
                    );
                    ui.label("band");
                    ui.add(
                        egui::DragValue::new(&mut self.opt.band.0)
                            .speed(0.01)
                            .suffix(" GHz"),
                    );
                    ui.label("to");
                    ui.add(
                        egui::DragValue::new(&mut self.opt.band.1)
                            .speed(0.01)
                            .suffix(" GHz"),
                    );
                    ui.checkbox(&mut self.opt.two, "two resonances")
                        .on_hover_text(
                            "Reward designs with two S11 resonances spread over the band \
                         (stacked patches)",
                        );
                    ui.label("goal S11 ≤");
                    ui.add(
                        egui::DragValue::new(&mut self.opt.goal)
                            .range(-60.0..=0.0)
                            .speed(0.1)
                            .suffix(" dB"),
                    );
                });
                ui.weak(
                    "Maximises the worst return loss over the band (plus a fifth of its mean). \
                     Tick the dimensions to vary and set their limits (mm).",
                );
                egui::Grid::new("ant-opt-vary")
                    .num_columns(8)
                    .show(ui, |ui| {
                        for (i, (k, on, lo, hi)) in self.opt.vary.iter_mut().enumerate() {
                            if matches!(k.as_str(), "sma" | "parasitic" | "standoffs" | "edge") {
                                continue;
                            }
                            ui.checkbox(on, k.as_str());
                            if *on {
                                ui.add(egui::DragValue::new(lo).speed(0.05).max_decimals(2));
                                ui.add(egui::DragValue::new(hi).speed(0.05).max_decimals(2));
                            } else {
                                ui.label("");
                                ui.label("");
                            }
                            if i % 2 == 1 {
                                ui.end_row();
                            }
                        }
                    });
                ui.horizontal(|ui| {
                    let any = self.opt.vary.iter().any(|v| v.1 && v.3 > v.2);
                    if ui
                        .add_enabled(!busy && any, egui::Button::new("Optimise"))
                        .clicked()
                    {
                        self.optimise(ctx);
                    }
                    if let Some(r) = &self.opt.run {
                        ui.spinner();
                        if ui.button("Stop").clicked() {
                            r.stop.store(true, Ordering::Relaxed);
                        }
                    }
                });
                if let Ok(t) = self.opt.trials.lock() {
                    goal_view(ui, &t, self.opt.band, self.opt.goal);
                }
                if let Ok(log) = self.opt.log.lock() {
                    for l in log.iter().rev().take(12) {
                        ui.weak(l.as_str());
                    }
                }
            });
    }

    fn optimise(&mut self, ctx: &egui::Context) {
        if let Some(k) = self.opt_key.take() {
            for v in self.opt.vary.iter_mut() {
                v.1 = v.0 == k;
            }
        }
        let chosen: Vec<&(String, bool, f64, f64)> =
            self.opt.vary.iter().filter(|v| v.1 && v.3 > v.2).collect();
        let space = Space {
            names: chosen.iter().map(|v| v.0.clone()).collect(),
            lo: chosen.iter().map(|v| v.2).collect(),
            hi: chosen.iter().map(|v| v.3).collect(),
            step: vec![0.05; chosen.len()],
        };
        let start: Vec<f64> = space
            .names
            .iter()
            .map(|k| self.ant.get(k).unwrap_or(0.0))
            .collect();
        let (base, method, budget, (lo, hi), two) = (
            self.ant,
            self.opt.method,
            self.opt.budget,
            self.opt.band,
            self.opt.two,
        );
        let setup = fem3d::Setup {
            f_adapt: (lo + hi) / 2.0,
            sweep: band_sweep(lo, hi),
            max_unknowns: self.dof,
            order: self.order,
            ..fem3d::Setup::default()
        };
        let log = self.opt.log.clone();
        if let Ok(mut l) = log.lock() {
            l.clear();
        }
        let trials = self.opt.trials.clone();
        if let Ok(mut t) = trials.lock() {
            t.clear();
        }
        // Also to a file, to follow a long run from outside the app.
        let file = std::env::temp_dir().join("trace-optimise.log");
        let _ = std::fs::write(&file, "");
        let note = move |line: &str| {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&file) {
                let _ = writeln!(f, "{line}");
            }
        };
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (s2, c) = (stop.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut count = 0;
            let mut objective = |p: &[f64]| -> Option<f64> {
                if s2.load(Ordering::Relaxed) {
                    return None;
                }
                count += 1;
                let mut a = base;
                for (k, v) in space.names.iter().zip(p) {
                    a.set(k, *v);
                }
                let dims = space
                    .names
                    .iter()
                    .zip(p)
                    .map(|(k, v)| format!("{k} {v:.2}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let r = a
                    .model()
                    .and_then(|m| fem3d::solve(&m, &setup, |_| !s2.load(Ordering::Relaxed)));
                let curve = r.as_ref().map(s11_db).unwrap_or_default();
                let line = match r.as_ref().ok().and_then(|r| band_score(r, lo, hi, two)) {
                    Some(sc) => {
                        let res = sc
                            .resonances
                            .iter()
                            .map(|q| format!("{:.3}", q.0))
                            .collect::<Vec<_>>()
                            .join(" ");
                        (
                            format!(
                                "{count}: {dims}: worst {:.1} dB, mean {:.1} dB, dips at [{res}] GHz, score {:.2}",
                                sc.worst, sc.mean, sc.value
                            ),
                            sc.value,
                        )
                    }
                    None if s2.load(Ordering::Relaxed) => return None,
                    None => (
                        format!("{count}: {dims}: {}", r.err().unwrap_or_default()),
                        -50.0,
                    ),
                };
                let worst = curve
                    .iter()
                    .filter(|q| q.0 >= lo - 1e-9 && q.0 <= hi + 1e-9)
                    .map(|q| q.1)
                    .fold(f64::NAN, f64::max);
                note(&line.0);
                if let Ok(mut t) = trials.lock() {
                    t.push(Trial {
                        dims: dims.clone(),
                        worst,
                        score: line.1,
                        curve,
                    });
                }
                if let Ok(mut l) = log.lock() {
                    l.push(line.0);
                }
                c.request_repaint();
                Some(line.1)
            };
            let o = optimize::run(
                method,
                &space,
                Some(&start),
                &[],
                budget,
                11,
                &mut objective,
            );
            let mut best = base;
            for (k, v) in space.names.iter().zip(&o.best.params) {
                best.set(k, *v);
            }
            let last = format!(
                "best after {} solves (score {:.2}): {}",
                o.history.len(),
                o.best.value,
                best.describe()
            );
            note(&last);
            if let Ok(mut l) = log.lock() {
                l.push(last);
            }
            let _ = tx.send(Ok(best));
            c.request_repaint();
        });
        self.note = None;
        self.opt.run = Some(OptRun { rx, stop });
    }

    fn start(&mut self, ctx: &egui::Context) {
        let (ant, f, dof, tune, order) = (self.ant, self.f_ghz, self.dof, self.tune, self.order);
        let (tx, rx) = mpsc::channel();
        let line = Arc::new(Mutex::new("meshing".to_string()));
        let stop = Arc::new(AtomicBool::new(false));
        let (l2, s2, c) = (line.clone(), stop.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut progress = |m: &str| {
                if let Ok(mut l) = l2.lock() {
                    *l = m.to_string();
                }
                c.request_repaint();
                !s2.load(Ordering::Relaxed)
            };
            let r = (|| -> Result<Done, String> {
                let mut ant = ant;
                let base = fem3d::Setup {
                    max_unknowns: dof,
                    order,
                    ..fem3d::Setup::default()
                };
                let steps = if tune > 0 {
                    ant.tune(f, &base, tune, &mut progress)?
                } else {
                    Vec::new()
                };
                let model = ant.model()?;
                let setup = fem3d::Setup {
                    f_adapt: f,
                    sweep: sweep(f),
                    fields: Some(fem3d::FieldAsk {
                        f_ghz: f,
                        port: 0,
                        points: 2_000_000,
                    }),
                    ..base
                };
                let sol = fem3d::solve(&model, &setup, &mut progress)?;
                let g = sol.fields.as_ref().ok_or("no fields kept")?;
                let k = (0..sol.f.len())
                    .min_by(|&a, &b| (sol.f[a] - f).abs().total_cmp(&(sol.f[b] - f).abs()))
                    .ok_or("no sweep")?;
                let ff = farfield::compute(&model, g, Some(sol.s[k][0].norm()), 2.0)?;
                Ok(Done {
                    ant,
                    sol,
                    ff,
                    steps,
                })
            })();
            let _ = tx.send(r);
            c.request_repaint();
        });
        self.note = None;
        self.run = Some(Run { rx, line, stop });
    }
}

/// Rounds to 0.01.
fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn label(kind: &str) -> &'static str {
    match kind {
        "patch_inset" => "Inset-fed patch",
        "patch_probe" => "Probe-fed patch (SMA)",
        "stacked_patch" => "Stacked patch (SMA)",
        "dipole" => "Dipole",
        _ => "Monopole",
    }
}

/// f ± 15%, 61 points.
fn sweep(f: f64) -> Vec<f64> {
    (0..61).map(|i| f * (0.85 + 0.005 * i as f64)).collect()
}

fn save(what: &str, ext: &str, name: &str) -> Option<std::path::PathBuf> {
    rfd::FileDialog::new()
        .add_filter(what, &[ext])
        .set_file_name(name)
        .save_file()
}

fn write(p: &std::path::Path, text: &str) -> String {
    match std::fs::write(p, text) {
        Ok(()) => format!("Wrote {}", p.display()),
        Err(e) => format!("{}: {e}", p.display()),
    }
}

fn s11_db(sol: &Solution) -> Vec<(f64, f64)> {
    sol.f
        .iter()
        .zip(&sol.s)
        .map(|(f, s)| (*f, 20.0 * s[0].norm().max(1e-9).log10()))
        .collect()
}

fn s11_summary(sol: &Solution) -> String {
    let c = s11_db(sol);
    let Some(&(fd, sd)) = c.iter().min_by(|a, b| a.1.total_cmp(&b.1)) else {
        return String::new();
    };
    let band: Vec<f64> = c.iter().filter(|p| p.1 <= -10.0).map(|p| p.0).collect();
    let bw = match (band.first(), band.last()) {
        (Some(a), Some(b)) => format!(
            "; below -10 dB {a:.3}-{b:.3} GHz ({:.1}%)",
            100.0 * (b - a) / fd
        ),
        _ => "; nowhere below -10 dB".into(),
    };
    format!("S11 dip {fd:.3} GHz, {sd:.1} dB{bw}")
}

fn ff_summary(ff: &FarField) -> String {
    let k = ff.peak();
    let n = ff.phi.len();
    let bw = |c: f64| ff.beamwidth(c).map_or("-".into(), |b| format!("{b:.0}°"));
    format!(
        "Peak at θ {} φ {}: directivity {:.2} dBi, gain {:.2} dBi, realised {:.2} dBi; efficiency {:.1}%; beamwidth {} (φ 0), {} (φ 90)",
        ff.theta[k / n],
        ff.phi[k % n],
        db(ff.directivity(k)),
        db(ff.gain(k)),
        db(ff.realised_gain(k)),
        100.0 * ff.efficiency(),
        bw(0.0),
        bw(90.0)
    )
}

/// Green when S11 meets the goal (`miss` <= 0 dB), through amber to red
/// 10 dB or more above it.
fn goal_colour(miss: f64) -> Color32 {
    if !miss.is_finite() {
        return Color32::GRAY;
    }
    if miss <= 0.0 {
        return Color32::from_rgb(40, 170, 70);
    }
    let t = (miss / 10.0).min(1.0) as f32;
    let mix = |a: u8, b: u8, t: f32| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    let (a, b, t) = if t < 0.5 {
        ((120, 190, 60), (235, 170, 40), t * 2.0)
    } else {
        ((235, 170, 40), (215, 50, 45), t * 2.0 - 1.0)
    };
    Color32::from_rgb(mix(a.0, b.0, t), mix(a.1, b.1, t), mix(a.2, b.2, t))
}

/// The optimiser against its goal, as ADS shows it: a coloured meter
/// (green met, red far), the trend, the S11 of the best and latest solves
/// with the goal over the band, and every solve's worst in-band S11.
fn goal_view(ui: &mut egui::Ui, t: &[Trial], band: (f64, f64), goal: f64) {
    let ok: Vec<(usize, &Trial)> = t
        .iter()
        .enumerate()
        .filter(|q| q.1.worst.is_finite())
        .collect();
    let Some(&(bi, best)) = ok.iter().max_by(|a, b| a.1.score.total_cmp(&b.1.score)) else {
        return;
    };
    let Some(last) = t.last() else {
        return;
    };
    let green = Color32::from_rgb(40, 170, 70);
    let red = Color32::from_rgb(215, 50, 45);
    let miss = best.worst - goal;
    let col = goal_colour(miss);
    // Trend: the last solve against the best before it.
    let before = ok
        .iter()
        .filter(|q| q.0 + 1 < t.len())
        .map(|q| q.1.worst)
        .fold(f64::INFINITY, f64::min);
    ui.horizontal_wrapped(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 8.0, col);
        let head = if miss <= 0.0 {
            format!("Goal met: worst S11 {:.1} dB ≤ {goal:.1} dB", best.worst)
        } else {
            format!(
                "Best so far: worst S11 {:.1} dB, {miss:.1} dB above the goal ({goal:.1} dB)",
                best.worst
            )
        };
        ui.colored_label(col, egui::RichText::new(head).strong());
        if last.worst.is_finite() && before.is_finite() {
            let d = last.worst - before;
            if d < -0.05 {
                ui.colored_label(green, format!("▲ last solve {:.1} dB closer", -d));
            } else if d > 0.05 {
                ui.colored_label(red, format!("▼ last solve {d:.1} dB further than the best"));
            } else {
                ui.weak("= level with the best");
            }
        }
    });
    // The meter: 0 dB at the left to 10 dB past the goal at the right.
    let w = ui.available_width().clamp(300.0, 720.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 16.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let span = (-goal + 10.0).max(1.0);
    let n = 60;
    for i in 0..n {
        let a = i as f32 / n as f32;
        let db = -(a as f64) * span;
        let r = egui::Rect::from_min_max(
            egui::pos2(rect.left() + rect.width() * a, rect.top() + 4.0),
            egui::pos2(
                rect.left() + rect.width() * (a + 1.0 / n as f32) + 0.5,
                rect.bottom() - 4.0,
            ),
        );
        p.rect_filled(r, 0.0, goal_colour(db - goal).gamma_multiply(0.5));
    }
    let xg = rect.left() + rect.width() * (-goal / span) as f32;
    let strong = ui.visuals().strong_text_color();
    p.line_segment(
        [egui::pos2(xg, rect.top()), egui::pos2(xg, rect.bottom())],
        Stroke::new(2.0_f32, strong),
    );
    let xb = rect.left() + rect.width() * (-best.worst / span).clamp(0.0, 1.0) as f32;
    p.circle_filled(egui::pos2(xb, rect.center().y), 6.0, col);
    p.circle_stroke(
        egui::pos2(xb, rect.center().y),
        6.0,
        Stroke::new(1.0_f32, strong),
    );
    ui.weak(format!("best: solve {}: {}", bi + 1, best.dims));

    let grid = ui.visuals().widgets.noninteractive.bg_stroke.color;
    let text = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(10.0);
    ui.columns(2, |cols| {
        // S11 of the best (bold) and the latest (thin), the goal over the band.
        let c = &best.curve;
        if c.len() >= 2 {
            let ui = &mut cols[0];
            let w = ui.available_width().max(200.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 200.0), egui::Sense::hover());
            let p = ui.painter_at(rect);
            let plot = rect
                .shrink2(egui::vec2(28.0, 16.0))
                .translate(egui::vec2(10.0, -2.0));
            let (fa, fb) = (c[0].0, c[c.len() - 1].0);
            let lo = -40.0_f64;
            let x = |f: f64| plot.left() + plot.width() * ((f - fa) / (fb - fa)) as f32;
            let y = |d: f64| plot.top() + plot.height() * (d.clamp(lo, 0.0) / lo) as f32;
            p.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x(band.0), plot.top()),
                    egui::pos2(x(band.1), plot.bottom()),
                ),
                0.0,
                col.gamma_multiply(0.15),
            );
            for d in [0.0, -10.0, -20.0, -30.0, -40.0] {
                p.line_segment(
                    [
                        egui::pos2(plot.left(), y(d)),
                        egui::pos2(plot.right(), y(d)),
                    ],
                    Stroke::new(1.0_f32, grid),
                );
                p.text(
                    egui::pos2(plot.left() - 3.0, y(d)),
                    egui::Align2::RIGHT_CENTER,
                    format!("{d:.0}"),
                    font.clone(),
                    text,
                );
            }
            for f in [fa, band.0, band.1, fb] {
                p.text(
                    egui::pos2(x(f), plot.bottom() + 2.0),
                    egui::Align2::CENTER_TOP,
                    format!("{f:.2}"),
                    font.clone(),
                    text,
                );
            }
            p.line_segment(
                [
                    egui::pos2(x(band.0), y(goal)),
                    egui::pos2(x(band.1), y(goal)),
                ],
                Stroke::new(3.0_f32, col),
            );
            if !std::ptr::eq(last, best) && last.curve.len() >= 2 {
                let pts: Vec<egui::Pos2> = last
                    .curve
                    .iter()
                    .map(|q| egui::pos2(x(q.0), y(q.1)))
                    .collect();
                p.add(egui::Shape::line(
                    pts,
                    Stroke::new(1.2_f32, goal_colour(last.worst - goal)),
                ));
            }
            let pts: Vec<egui::Pos2> = c.iter().map(|q| egui::pos2(x(q.0), y(q.1))).collect();
            p.add(egui::Shape::line(pts, Stroke::new(2.2_f32, strong)));
            p.text(
                plot.left_top() + egui::vec2(4.0, 2.0),
                egui::Align2::LEFT_TOP,
                "S11 dB: best bold, latest thin; goal over the band",
                font.clone(),
                text,
            );
        }

        // Every solve's worst in-band S11, coloured by distance to the
        // goal; the best so far as a line; the goal's side shaded green.
        let ui = &mut cols[1];
        let w = ui.available_width().max(200.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 200.0), egui::Sense::hover());
        let p = ui.painter_at(rect);
        let plot = rect
            .shrink2(egui::vec2(28.0, 16.0))
            .translate(egui::vec2(10.0, -2.0));
        let n = t.len().max(2) as f64;
        let top = ok.iter().map(|q| q.1.worst).fold(0.0_f64, f64::max).ceil();
        let bot = ok
            .iter()
            .map(|q| q.1.worst)
            .fold(goal - 5.0, f64::min)
            .floor();
        let x = |i: f64| plot.left() + plot.width() * ((i - 1.0) / (n - 1.0)) as f32;
        let y = |d: f64| plot.top() + plot.height() * ((top - d) / (top - bot).max(1.0)) as f32;
        p.rect_filled(
            egui::Rect::from_min_max(egui::pos2(plot.left(), y(goal)), plot.right_bottom()),
            0.0,
            green.gamma_multiply(0.15),
        );
        p.line_segment(
            [
                egui::pos2(plot.left(), y(goal)),
                egui::pos2(plot.right(), y(goal)),
            ],
            Stroke::new(1.5_f32, green),
        );
        for d in [top, goal, bot] {
            p.text(
                egui::pos2(plot.left() - 3.0, y(d)),
                egui::Align2::RIGHT_CENTER,
                format!("{d:.0}"),
                font.clone(),
                text,
            );
        }
        p.text(
            egui::pos2(plot.right(), plot.bottom() + 2.0),
            egui::Align2::RIGHT_TOP,
            format!("solve {}", t.len()),
            font.clone(),
            text,
        );
        let mut run = f64::INFINITY;
        let mut line = Vec::new();
        for (i, q) in &ok {
            run = run.min(q.worst);
            line.push(egui::pos2(x(*i as f64 + 1.0), y(run)));
        }
        if line.len() >= 2 {
            p.add(egui::Shape::line(line, Stroke::new(1.5_f32, strong)));
        }
        for (i, q) in &ok {
            p.circle_filled(
                egui::pos2(x(*i as f64 + 1.0), y(q.worst)),
                4.0,
                goal_colour(q.worst - goal),
            );
        }
        p.text(
            plot.left_top() + egui::vec2(4.0, 2.0),
            egui::Align2::LEFT_TOP,
            "worst in-band S11 per solve; line: best so far",
            font,
            text,
        );
    });
}

fn s11_plot(ui: &mut egui::Ui, sol: &Solution, f0: f64) {
    let c = s11_db(sol);
    if c.len() < 2 {
        return;
    }
    let w = ui.available_width().clamp(300.0, 720.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 220.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let plot = rect
        .shrink2(egui::vec2(36.0, 18.0))
        .translate(egui::vec2(14.0, -4.0));
    let (fa, fb) = (c[0].0, c[c.len() - 1].0);
    let lo = (c.iter().map(|q| q.1).fold(0.0f64, f64::min).max(-50.0) / 10.0).floor() * 10.0 - 0.0;
    let lo = lo.min(-20.0);
    let x = |f: f64| plot.left() + plot.width() * ((f - fa) / (fb - fa)) as f32;
    let y = |d: f64| plot.top() + plot.height() * (d.clamp(lo, 0.0) / lo) as f32;
    let grid = ui.visuals().widgets.noninteractive.bg_stroke.color;
    let text = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(11.0);
    let mut d = 0.0;
    while d >= lo - 1e-9 {
        let s = if (d + 10.0).abs() < 1e-9 {
            Stroke::new(1.2_f32, Color32::from_rgb(120, 170, 120))
        } else {
            Stroke::new(1.0_f32, grid)
        };
        p.line_segment(
            [
                egui::pos2(plot.left(), y(d)),
                egui::pos2(plot.right(), y(d)),
            ],
            s,
        );
        p.text(
            egui::pos2(plot.left() - 4.0, y(d)),
            egui::Align2::RIGHT_CENTER,
            format!("{d:.0}"),
            font.clone(),
            text,
        );
        d -= 10.0;
    }
    for i in 0..=6 {
        let f = fa + (fb - fa) * i as f64 / 6.0;
        p.line_segment(
            [
                egui::pos2(x(f), plot.top()),
                egui::pos2(x(f), plot.bottom()),
            ],
            Stroke::new(1.0_f32, grid),
        );
        p.text(
            egui::pos2(x(f), plot.bottom() + 2.0),
            egui::Align2::CENTER_TOP,
            format!("{f:.3}"),
            font.clone(),
            text,
        );
    }
    p.line_segment(
        [
            egui::pos2(x(f0), plot.top()),
            egui::pos2(x(f0), plot.bottom()),
        ],
        Stroke::new(1.0_f32, Color32::from_rgb(150, 150, 220)),
    );
    let pts: Vec<egui::Pos2> = c.iter().map(|q| egui::pos2(x(q.0), y(q.1))).collect();
    p.add(egui::Shape::line(
        pts,
        Stroke::new(1.8_f32, Color32::from_rgb(235, 110, 50)),
    ));
    p.text(
        egui::pos2(plot.right() - 4.0, plot.top() + 4.0),
        egui::Align2::RIGHT_TOP,
        "|S11| dB against GHz",
        egui::FontId::proportional(12.0),
        Color32::from_rgb(235, 110, 50),
    );
}

/// Gain (dBi) in the plane φ = `cut` (right half) and φ + 180 (left),
/// θ from the top, 40 dB under the peak at the centre.
fn polar(ui: &mut egui::Ui, ff: &FarField, cut: f64) {
    let size = 260.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size + 18.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let c = rect.center() + egui::vec2(0.0, 8.0);
    let r0 = size * 0.42;
    let n = ff.phi.len();
    let Some(j0) = ff.phi.iter().position(|&v| (v - cut).abs() < 1e-6) else {
        return;
    };
    let j1 = ff
        .phi
        .iter()
        .position(|&v| (v - (cut + 180.0) % 360.0).abs() < 1e-6)
        .unwrap_or(j0);
    let top = db(ff.gain(ff.peak()));
    let range = 40.0;
    let rad = |g: f64| r0 * ((db(g) - top + range).clamp(0.0, range) / range) as f32;
    let grid = ui.visuals().widgets.noninteractive.bg_stroke.color;
    let text = ui.visuals().weak_text_color();
    for k in 0..=4 {
        p.circle_stroke(c, r0 * k as f32 / 4.0, Stroke::new(1.0_f32, grid));
    }
    for a in (0..360).step_by(30) {
        let t = (a as f32).to_radians();
        p.line_segment(
            [c, c + egui::vec2(t.sin(), -t.cos()) * r0],
            Stroke::new(1.0_f32, grid),
        );
    }
    for k in 1..=4 {
        p.text(
            c + egui::vec2(2.0, -r0 * k as f32 / 4.0),
            egui::Align2::LEFT_BOTTOM,
            format!("{:.0}", top - range + range * k as f64 / 4.0),
            egui::FontId::proportional(10.0),
            text,
        );
    }
    let mut pts = Vec::new();
    for (i, th) in ff.theta.iter().enumerate() {
        let t = (*th as f32).to_radians();
        let r = rad(ff.gain(i * n + j0));
        pts.push(c + egui::vec2(t.sin(), -t.cos()) * r);
    }
    for (i, th) in ff.theta.iter().enumerate().rev() {
        let t = (*th as f32).to_radians();
        let r = rad(ff.gain(i * n + j1));
        pts.push(c + egui::vec2(-t.sin(), -t.cos()) * r);
    }
    p.add(egui::Shape::closed_line(
        pts,
        Stroke::new(1.8_f32, Color32::from_rgb(70, 140, 240)),
    ));
    p.text(
        rect.left_top(),
        egui::Align2::LEFT_TOP,
        format!("Gain, φ = {cut:.0}° (dBi; θ 0 up)"),
        egui::FontId::proportional(12.0),
        ui.visuals().text_color(),
    );
}
