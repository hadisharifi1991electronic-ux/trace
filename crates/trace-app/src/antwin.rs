//! The Antenna window: a parametric antenna (patch, stacked patch,
//! dipole, monopole) from its starting dimensions, solved with the 3D FEM:
//! S11, the far field's figures and polar cuts, a planar array of it, the
//! 3D model, and the HFSS / openEMS scripts and pattern page.

use eframe::egui::{self, Color32, Stroke};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::antenna::{band_score, band_sweep, goal_fit, Antenna, GoalFit, S11Goal};
use trace_core::farfield::{self, db, ArraySpec, FarField, Taper};
use trace_core::fem3d::{self, Model, Solution};
use trace_core::optimize::{self, Method, Space};

const C0: f64 = 299_792_458.0;

/// For the 3D window: the model, its title, the frequency (GHz), the
/// pattern and the fields, when solved.
type To3d = (
    Model,
    String,
    f64,
    Option<FarField>,
    Option<fem3d::FieldGrid>,
);

/// A finished solve: the antenna as solved (tuned, maybe), its S11 sweep
/// and the element's far field, with the tuning steps.
struct Done {
    ant: Antenna,
    sol: Box<Solution>,
    ff: FarField,
    steps: Vec<(String, f64, f64)>,
}

/// A coupled array solved whole: one port per element, the S-matrix at
/// the design frequency and each element's embedded pattern, for the
/// array geometry it was solved for.
struct Coupled {
    geom: (usize, usize, f64, f64),
    f_ghz: f64,
    s: Vec<trace_core::fem3d::c64>,
    each: Vec<FarField>,
}

struct CoupledRun {
    rx: mpsc::Receiver<Result<Coupled, String>>,
    line: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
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
    /// The array solved whole, and a run of it.
    coupled: Option<Coupled>,
    coupled_run: Option<CoupledRun>,
    /// Solve the array whole once the element is solved (`TRACE_OPEN`).
    auto_coupled: bool,
    note: Option<String>,
    /// A model for the 3D window, taken by the app.
    to_3d: Option<To3d>,
    /// Open the 3D window with the pattern once solved (`TRACE_OPEN=...:3d`).
    auto_3d: bool,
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
    fields: crate::fieldwin::FieldWindow,
}

/// The Optimise section: method, budget, goals, what to vary.
struct Opt {
    method: Method,
    budget: usize,
    /// ADS-style goals: S11 at or below a level over a band, weighted.
    goals: Vec<S11Goal>,
    /// Per dimension: varied, and its limits (mm).
    vary: Vec<(String, bool, f64, f64)>,
    run: Option<OptRun>,
    /// One line per solve.
    log: Arc<Mutex<Vec<String>>>,
    /// Every solve's S11, for the goal view.
    trials: Arc<Mutex<Vec<Trial>>>,
}

/// One optimiser solve, for the goal view.
pub(crate) struct Trial {
    pub dims: String,
    /// Against the goals; None when the solve failed.
    pub fit: Option<GoalFit>,
    /// S11 (GHz, dB).
    pub curve: Vec<(f64, f64)>,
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
            goals: Vec::new(),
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
            dof: trace_core::fem3d::unknowns_for_memory(350_000),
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
            coupled: None,
            coupled_run: None,
            auto_coupled: false,
            note: None,
            to_3d: None,
            auto_3d: false,
            autostart: false,
            opt: Opt::new(),
            opt_key: None,
            opt_vary: None,
            opt_go: false,
            opt_open: false,
            fields: Default::default(),
        }
    }
}

impl AntennaWindow {
    /// The fields window, beside this one.
    pub fn show_fields(&mut self, ctx: &egui::Context) {
        self.fields.show(ctx, self.f_ghz);
    }

    /// Opens a field map file (screenshots): `PATH[|view]`.
    pub fn open_fields(&mut self, spec: &str) {
        let (p, view) = spec.split_once('|').unwrap_or((spec, ""));
        self.fields.load(std::path::Path::new(p), self.f_ghz);
        self.fields.preset(view);
    }

    /// The last solve's fields, while the antenna is still the one solved.
    fn solved_fields(&self) -> Option<fem3d::FieldGrid> {
        let d = self.done.as_ref()?;
        (format!("{:?}", d.ant) == format!("{:?}", self.ant))
            .then(|| d.sol.fields.clone())
            .flatten()
    }

    /// A model the user asked to see in the 3D window (taken once).
    pub fn take_3d(&mut self) -> Option<To3d> {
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
            } else if o == "3d" {
                self.auto_3d = true;
            } else if o == "nosolve" {
                solve = false;
            } else if let Some((nx, ny)) = o.strip_prefix("array=").and_then(|a| a.split_once('x'))
            {
                // array=NXxNY: the array section on, solved whole (coupled)
                // once the element is solved.
                if let (Ok(nx), Ok(ny)) = (nx.parse(), ny.parse()) {
                    (self.nx, self.ny) = (nx, ny);
                    self.array_on = true;
                    self.auto_coupled = true;
                }
            } else if let Some(t) = o.strip_prefix("steer=").and_then(|t| t.parse().ok()) {
                self.steer.0 = t;
            } else if let Some(list) = o.strip_prefix("vary=") {
                // vary=KEY/LO/HI+KEY/LO/HI...: those ticked, with limits;
                // band=LO/HI GHz, goal=DB (one goal) or goals=LO/HI/DB[/W]+...,
                // budget=N, method=NAME; optimise=1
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
                        let g = self.first_goal();
                        (g.lo, g.hi) = (lo, hi);
                    }
                }
            } else if let Some(list) = o.strip_prefix("goals=") {
                // goals=LO/HI/DB[/WEIGHT]+...
                self.opt.goals = list
                    .split('+')
                    .filter_map(|e| {
                        let v: Vec<f64> = e.split('/').filter_map(|x| x.parse().ok()).collect();
                        (v.len() >= 3).then(|| S11Goal {
                            lo: v[0],
                            hi: v[1],
                            db: -v[2].abs(),
                            weight: v.get(3).copied().unwrap_or(1.0),
                        })
                    })
                    .collect();
            } else if let Some(m) = o.strip_prefix("method=") {
                if let Some(m) = Method::parse(m) {
                    self.opt.method = m;
                }
            } else if let Some((k, v)) = o.split_once('=') {
                match (k, v.parse::<f64>()) {
                    ("order", Ok(n)) if n == 1.0 || n == 2.0 => self.order = n as usize,
                    ("dof", Ok(n)) if n >= 10_000.0 => self.dof = n as usize,
                    ("budget", Ok(n)) if n >= 2.0 => self.opt.budget = n as usize,
                    // Two resonances: the goals over the band ask for that now.
                    ("two", Ok(_)) => {}
                    ("goal", Ok(g)) => self.first_goal().db = -g.abs(),
                    ("optimise", Ok(n)) => self.opt_go = n != 0.0,
                    // Made-up solves, to look at the Progress card.
                    ("optdemo", Ok(n)) if n > 0.0 => {
                        self.opt_open = true;
                        self.first_goal();
                        let goals = self.opt.goals.clone();
                        let vars: Vec<(String, f64, f64)> =
                            self.opt_vary.iter().flatten().cloned().collect();
                        if let Ok(mut t) = self.opt.trials.lock() {
                            *t = demo_trials(&goals, &vars, n as usize);
                        }
                    }
                    (_, Ok(x)) => {
                        self.ant.set(k, x);
                    }
                    _ => {}
                }
            }
        }
        self.autostart = solve;
    }

    /// The first goal, made (S11 <= -10 dB over f ± 3%) if there is none.
    fn first_goal(&mut self) -> &mut S11Goal {
        if self.opt.goals.is_empty() {
            self.opt.goals.push(S11Goal {
                lo: r2(self.f_ghz * 0.97),
                hi: r2(self.f_ghz * 1.03),
                db: -10.0,
                weight: 1.0,
            });
        }
        &mut self.opt.goals[0]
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
                Ok(Ok(mut d)) => {
                    if let Some(m) = d.sol.map.take() {
                        self.fields.set(m);
                    }
                    self.ant = d.ant;
                    self.done = Some(d);
                    self.run = None;
                    self.reshape();
                    if std::mem::take(&mut self.auto_coupled) {
                        self.start_coupled(ctx);
                    }
                    if std::mem::take(&mut self.auto_3d) {
                        if let Ok(m) = self.ant.model() {
                            let name = label(self.kind_name()).to_string();
                            let g = self.solved_fields();
                            self.to_3d = Some((m, name, self.f_ghz, self.shown.clone(), g));
                        }
                    }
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
        if let Some(r) = &self.coupled_run {
            match r.rx.try_recv() {
                Ok(Ok(c)) => {
                    self.coupled = Some(c);
                    self.coupled_run = None;
                    self.reshape();
                }
                Ok(Err(e)) => {
                    self.note = Some(e);
                    self.coupled_run = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(250))
                }
                Err(mpsc::TryRecvError::Disconnected) => self.coupled_run = None,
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
        let coupled = self.coupled_now().and_then(|c| {
            let k0 = 2.0 * std::f64::consts::PI * c.f_ghz * 1e9 / C0;
            let w: Vec<_> = self.spec().weights(k0).iter().map(|e| e.2).collect();
            farfield::combine(&c.each, &c.s, &w)
        });
        self.shown = coupled.or_else(|| {
            self.done.as_ref().map(|d| {
                if self.array_on {
                    d.ff.array(&self.spec())
                } else {
                    d.ff.clone()
                }
            })
        });
    }

    /// The coupled solve, if it is of the array set now.
    fn coupled_now(&self) -> Option<&Coupled> {
        let c = self.coupled.as_ref()?;
        let g = (self.nx.max(1), self.ny.max(1), self.dx, self.dy);
        (self.array_on && c.geom == g).then_some(c)
    }

    /// Solve the whole array: the element tiled, a port each.
    fn start_coupled(&mut self, ctx: &egui::Context) {
        let (ant, f, dof, order) = (self.ant, self.f_ghz, self.dof, self.order);
        let spec = self.spec();
        let geom = (spec.nx, spec.ny, self.dx, self.dy);
        let (tx, rx) = mpsc::channel();
        let line = Arc::new(Mutex::new("meshing the array".to_string()));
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
            let r = (|| -> Result<Coupled, String> {
                let at: Vec<(f64, f64)> =
                    spec.weights(0.0).iter().map(|&(x, y, _)| (x, y)).collect();
                let model = ant.model()?.tiled(&at)?;
                let setup = fem3d::Setup {
                    z_ref: Some(ant.z_port()),
                    f_adapt: f,
                    max_unknowns: dof,
                    order,
                    fields: Some(fem3d::FieldAsk {
                        f_ghz: f,
                        port: 0,
                        points: 1_000_000,
                        weights: Vec::new(),
                        each: Some(2.0),
                        planes: Vec::new(),
                    }),
                    ..fem3d::Setup::default()
                };
                let sol = fem3d::solve(&model, &setup, &mut progress)?;
                let s = sol.s.first().cloned().ok_or("no S-parameters")?;
                if sol.embedded.len() != at.len() {
                    return Err("the element patterns were not kept".into());
                }
                Ok(Coupled {
                    geom,
                    f_ghz: f,
                    s,
                    each: sol.embedded,
                })
            })();
            let _ = tx.send(r);
            c.request_repaint();
        });
        self.note = None;
        self.coupled_run = Some(CoupledRun { rx, line, stop });
    }

    /// The coupled solve's figures: each element's active reflection for
    /// the steering, the strongest coupling, the scan.
    fn coupled_figures(&self, ui: &mut egui::Ui) {
        let Some(c) = self.coupled_now() else {
            return;
        };
        let spec = self.spec();
        let n = c.each.len();
        let k0 = 2.0 * std::f64::consts::PI * c.f_ghz * 1e9 / C0;
        let w: Vec<_> = spec.weights(k0).iter().map(|e| e.2).collect();
        let act = farfield::active_reflection(&c.s, &w);
        let d = |x: f64| 20.0 * x.max(1e-9).log10();
        ui.add(
            egui::Label::new(format!(
                "Coupled: the {n}-element array solved whole at {:.3} GHz (mutual coupling in). Active reflection by element (x across, y down):",
                c.f_ghz
            ))
            .wrap(),
        );
        egui::Grid::new("ant-active").striped(true).show(ui, |ui| {
            for iy in 0..spec.ny {
                for ix in 0..spec.nx {
                    let g = act[ix * spec.ny + iy].norm();
                    let col = if g > 0.316 {
                        Color32::from_rgb(230, 110, 90)
                    } else {
                        ui.visuals().text_color()
                    };
                    ui.colored_label(col, format!("{:.1} dB", d(g)));
                }
                ui.end_row();
            }
        });
        let worst = (0..n)
            .flat_map(|i| (0..n).filter(move |&j| j != i).map(move |j| (i, j)))
            .max_by(|a, b| {
                c.s[a.0 * n + a.1]
                    .norm()
                    .total_cmp(&c.s[b.0 * n + b.1].norm())
            });
        if let Some((i, j)) = worst {
            ui.label(format!(
                "Strongest coupling S{}{} {:.1} dB; whole array {:.1} dB.",
                i + 1,
                j + 1,
                d(c.s[i * n + j].norm()),
                d(farfield::array_mismatch(&c.s, &w))
            ));
        }
        let thetas: Vec<f64> = (0..=6).map(|i| 10.0 * i as f64).collect();
        let scan = farfield::scan_reflection(&c.s, &spec, c.f_ghz, &thetas);
        ui.label(format!(
            "Scan in the φ {}° plane (worst element):",
            spec.steer.1
        ));
        ui.horizontal_wrapped(|ui| {
            for (t, worst, _, _) in scan {
                ui.weak(format!("{t:.0}°: {worst:.1} dB"));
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
            .on_hover_text("Mesh limit of the 3D FEM: about 6.5 kB of memory each at the peak; the default fits the memory free when Trace started");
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
                        self.to_3d = Some((
                            m,
                            label(self.kind_name()).to_string(),
                            self.f_ghz,
                            self.shown.clone(),
                            self.solved_fields(),
                        ))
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
            ui.horizontal(|ui| {
                ui.weak("Solve to see S11, the pattern, the gain and the fields.");
                if ui
                    .button("Fields…")
                    .on_hover_text("Open a saved field map, or HFSS's fields to compare with")
                    .clicked()
                {
                    self.fields.open = true;
                }
            });
            self.exports(ui, false);
            return;
        };
        for (i, (dims, f, s)) in d.steps.iter().enumerate() {
            ui.weak(format!("tune {}: {dims}: dip {f:.3} GHz {s:.1} dB", i + 1));
        }
        if self.fields.has()
            && ui
                .button("Fields…")
                .on_hover_text(
                    "E, H, energy density and the copper's current on cut planes, at any phase \
                     of the cycle; and beside HFSS's",
                )
                .clicked()
        {
            self.fields.open = true;
        }
        s11_plot(ui, &d.sol, self.f_ghz);
        ui.label(s11_summary(&d.sol));
        let more = d.sol.dip_words(0);
        if !more.is_empty() {
            ui.label(more).on_hover_text(
                "A deep dip swings by many dB with the last hundredth of S. To compare with HFSS or a measurement, compare the coupling and the Q.",
            );
        }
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
            let cells = self.nx.max(1) * self.ny.max(1);
            ui.horizontal_wrapped(|ui| {
                let busy = self.run.is_some() || self.coupled_run.is_some();
                if ui
                    .add_enabled(
                        !busy && (2..=25).contains(&cells),
                        egui::Button::new(format!("Solve coupled ({cells} ports)")),
                    )
                    .on_hover_text(
                        "Solve the whole array in one 3D FEM model, a port per element: \
                         the coupling between elements, each one's active reflection and \
                         embedded pattern. Up to 25 elements.",
                    )
                    .clicked()
                {
                    self.start_coupled(ui.ctx());
                }
                if let Some(r) = &self.coupled_run {
                    ui.spinner();
                    if ui.button("Stop").clicked() {
                        r.stop.store(true, Ordering::Relaxed);
                    }
                    if let Ok(l) = r.line.lock() {
                        ui.weak(l.as_str());
                    }
                }
            });
            if self.coupled_now().is_some() {
                self.coupled_figures(ui);
            } else {
                ui.weak(
                    "Pattern multiplication of the isolated element: mutual coupling left out.",
                );
            }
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
                z_ref: Some(self.ant.z_port()),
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
            if let Antenna::ProxArray(a) = &self.ant {
                let tip = "The array as a Trace or Altium board, to be made: \
                           with cut set, the upper boards end short of the connector";
                if ui.button("Board…").on_hover_text(tip).clicked() {
                    self.note = save_board(a);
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
        self.first_goal();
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
                });
                let best = self.opt.trials.lock().ok().and_then(|t| {
                    t.iter()
                        .filter_map(|q| q.fit.clone())
                        .max_by(|a, b| a.value().total_cmp(&b.value()))
                });
                let mut remove = None;
                card(ui, "🎯  Goals", |ui| {
                    egui::Grid::new("ant-opt-goals")
                        .num_columns(7)
                        .spacing(egui::vec2(10.0, 6.0))
                        .show(ui, |ui| {
                            for h in ["", "S11 ≤", "from", "to", "weight", "best now", ""] {
                                ui.label(egui::RichText::new(h).small().weak());
                            }
                            ui.end_row();
                            for (i, g) in self.opt.goals.iter_mut().enumerate() {
                                let now = best.as_ref().and_then(|f| f.worst.get(i)).copied();
                                let miss = now.map_or(f64::NAN, |w| w - g.db);
                                let (r, _) = ui.allocate_exact_size(
                                    egui::vec2(14.0, 14.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter()
                                    .circle_filled(r.center(), 6.0, goal_colour(miss));
                                ui.add(
                                    egui::DragValue::new(&mut g.db)
                                        .range(-60.0..=0.0)
                                        .speed(0.1)
                                        .suffix(" dB"),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut g.lo)
                                        .speed(0.01)
                                        .suffix(" GHz"),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut g.hi)
                                        .speed(0.01)
                                        .suffix(" GHz"),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut g.weight)
                                        .range(0.0..=100.0)
                                        .speed(0.05),
                                );
                                match now {
                                    Some(w) if w.is_finite() => {
                                        let t = if miss <= 0.0 {
                                            format!("{w:.1} dB  ✔ met by {:.1}", -miss)
                                        } else {
                                            format!("{w:.1} dB  ❌ {miss:.1} dB off")
                                        };
                                        pill(ui, &t, goal_colour(miss));
                                    }
                                    _ => {
                                        ui.weak("waiting");
                                    }
                                }
                                if ui
                                    .add_enabled(!busy, egui::Button::new("🗑").frame(false))
                                    .on_hover_text("Remove this goal")
                                    .clicked()
                                {
                                    remove = Some(i);
                                }
                                ui.end_row();
                            }
                        });
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!busy, egui::Button::new("+ Add goal"))
                            .clicked()
                        {
                            let g = self.opt.goals.last().copied().unwrap_or(S11Goal {
                                lo: r2(self.f_ghz * 0.97),
                                hi: r2(self.f_ghz * 1.03),
                                db: -10.0,
                                weight: 1.0,
                            });
                            self.opt.goals.push(g);
                        }
                        ui.label(
                            egui::RichText::new(
                                "error = Σ weight · mean (S11 − goal)² over each band; 0 when all are met",
                            )
                            .small()
                            .weak(),
                        );
                    });
                });
                if let Some(i) = remove {
                    if self.opt.goals.len() > 1 {
                        self.opt.goals.remove(i);
                    }
                }
                card(ui, "📐  Variables (mm)", |ui| {
                    let bests: Vec<(String, f64)> = self
                        .opt
                        .trials
                        .lock()
                        .ok()
                        .and_then(|t| {
                            t.iter()
                                .filter(|q| q.fit.is_some())
                                .max_by(|a, b| {
                                    let v = |q: &Trial| q.fit.as_ref().map_or(f64::MIN, |f| f.value());
                                    v(a).total_cmp(&v(b))
                                })
                                .map(|q| {
                                    q.dims
                                        .split(", ")
                                        .filter_map(|e| {
                                            let (k, v) = e.split_once(' ')?;
                                            Some((k.to_string(), v.parse().ok()?))
                                        })
                                        .collect()
                                })
                        })
                        .unwrap_or_default();
                    // The varied ones first, with their range and best value;
                    // the rest under "more".
                    egui::Grid::new("ant-opt-vary-on")
                        .num_columns(5)
                        .spacing(egui::vec2(10.0, 6.0))
                        .show(ui, |ui| {
                            for (k, on, lo, hi) in self.opt.vary.iter_mut().filter(|v| v.1) {
                                ui.add_enabled(!busy, egui::Checkbox::new(on, k.as_str()));
                                ui.add_enabled(
                                    !busy,
                                    egui::DragValue::new(lo).speed(0.05).max_decimals(2),
                                );
                                let b = bests.iter().find(|q| q.0 == *k).map(|q| q.1);
                                range_bar(ui, *lo, *hi, b);
                                ui.add_enabled(
                                    !busy,
                                    egui::DragValue::new(hi).speed(0.05).max_decimals(2),
                                );
                                match b {
                                    Some(b) => ui.label(egui::RichText::new(format!("best {b:.2}")).strong()),
                                    None => ui.weak(""),
                                };
                                ui.end_row();
                            }
                        });
                    egui::CollapsingHeader::new(
                        egui::RichText::new("more dimensions").small(),
                    )
                    .id_salt("ant-opt-more")
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for (k, on, _, _) in self.opt.vary.iter_mut() {
                                if *on
                                    || matches!(
                                        k.as_str(),
                                        "sma" | "parasitic" | "standoffs" | "edge"
                                    )
                                {
                                    continue;
                                }
                                ui.add_enabled(!busy, egui::Checkbox::new(on, k.as_str()));
                            }
                        });
                    });
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let any = self.opt.vary.iter().any(|v| v.1 && v.3 > v.2);
                    let go = egui::Button::new(
                        egui::RichText::new("▶  Optimise").strong().color(Color32::WHITE),
                    )
                    .fill(Color32::from_rgb(45, 120, 210))
                    .rounding(6.0)
                    .min_size(egui::vec2(120.0, 28.0));
                    if ui.add_enabled(!busy && any, go).clicked() {
                        self.optimise(ctx);
                    }
                    if let Some(r) = &self.opt.run {
                        let stop = egui::Button::new(
                            egui::RichText::new("⏹  Stop").strong().color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(190, 55, 50))
                        .rounding(6.0)
                        .min_size(egui::vec2(90.0, 28.0));
                        if ui.add(stop).clicked() {
                            r.stop.store(true, Ordering::Relaxed);
                        }
                        ui.spinner();
                        let n = self.opt.trials.lock().map_or(0, |t| t.len());
                        ui.weak(format!("solve {} of {}", n + 1, self.opt.budget));
                    }
                });
                if let Ok(t) = self.opt.trials.lock() {
                    if !t.is_empty() {
                        card(ui, "📈  Progress", |ui| goal_view(ui, &t, &self.opt.goals));
                    }
                }
                if let Ok(log) = self.opt.log.lock() {
                    if !log.is_empty() {
                        egui::CollapsingHeader::new(
                            egui::RichText::new(format!("log ({} lines)", log.len())).small(),
                        )
                        .id_salt("ant-opt-log")
                        .show(ui, |ui| {
                            for l in log.iter().rev() {
                                ui.label(egui::RichText::new(l.as_str()).small().monospace().weak());
                            }
                        });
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
        let goals = self.opt.goals.clone();
        let lo = goals.iter().map(|g| g.lo).fold(f64::MAX, f64::min);
        let hi = goals.iter().map(|g| g.hi).fold(f64::MIN, f64::max);
        let (base, method, budget) = (self.ant, self.opt.method, self.opt.budget);
        let setup = fem3d::Setup {
            z_ref: Some(self.ant.z_port()),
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
                let fit = goal_fit(&curve, &goals);
                let line = match (&r, &fit) {
                    (Ok(sol), Some(f)) => {
                        let res = band_score(sol, lo, hi, false)
                            .map(|sc| {
                                sc.resonances
                                    .iter()
                                    .map(|q| format!("{:.3}", q.0))
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            })
                            .unwrap_or_default();
                        let w = f
                            .worst
                            .iter()
                            .map(|w| format!("{w:.1}"))
                            .collect::<Vec<_>>()
                            .join(" / ");
                        (
                            format!(
                                "{count}: {dims}: worst S11 {w} dB, {:.1} dB {}, error {:.2}, dips at [{res}] GHz",
                                f.miss.abs(),
                                if f.miss <= 0.0 { "inside the goal" } else { "off the goal" },
                                f.error
                            ),
                            f.value(),
                        )
                    }
                    _ if s2.load(Ordering::Relaxed) => return None,
                    _ => (
                        format!("{count}: {dims}: {}", r.err().unwrap_or_default()),
                        -400.0,
                    ),
                };
                note(&line.0);
                if let Ok(mut t) = trials.lock() {
                    t.push(Trial {
                        dims: dims.clone(),
                        fit,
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
                "best after {} solves (goal value {:.2}): {}",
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
        let planes = self.fields.wanted();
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
                    z_ref: Some(ant.z_port()),
                    f_adapt: f,
                    sweep: sweep(f),
                    fields: Some(fem3d::FieldAsk {
                        f_ghz: f,
                        port: 0,
                        points: 2_000_000,
                        weights: Vec::new(),
                        each: None,
                        planes: planes.unwrap_or_else(|| trace_core::fieldmap::planes_for(&model)),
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
                    sol: Box::new(sol),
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
        "patch_proximity" => "Proximity-coupled patch",
        "patch_proximity_2x2" => "Proximity patches, 2 x 2",
        "stacked_patch" => "Stacked patch (SMA)",
        "dipole" => "Dipole",
        "pifa" => "PIFA",
        "slot" => "Slot",
        "vivaldi" => "Vivaldi",
        _ => "Monopole",
    }
}

/// f ± 15%, 61 points.
fn sweep(f: f64) -> Vec<f64> {
    (0..61).map(|i| f * (0.85 + 0.005 * i as f64)).collect()
}

/// Saves the array as a board, by the file's ending.
fn save_board(a: &trace_core::proxarray::ProxArray) -> Option<String> {
    let p = rfd::FileDialog::new()
        .add_filter("Trace board", &["tracepcb"])
        .add_filter("Altium board", &["PcbDoc"])
        .set_file_name("patch_array.tracepcb")
        .save_file()?;
    let done = a.board().and_then(|b| {
        if p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("PcbDoc"))
        {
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
    let Some((fd, sd)) = sol.dip(0) else {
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

/// `n` made-up solves closing in on two dips (TRACE_OPEN optdemo=N), to
/// look at the Progress card without solving.
fn demo_trials(goals: &[S11Goal], vars: &[(String, f64, f64)], n: usize) -> Vec<Trial> {
    let lo = goals.iter().map(|g| g.lo).fold(f64::MAX, f64::min);
    let hi = goals.iter().map(|g| g.hi).fold(f64::MIN, f64::max);
    let mid = (lo + hi) / 2.0;
    (0..n)
        .map(|i| {
            let k = i as f64 / (n.max(2) - 1) as f64;
            let wob = ((i * 7919) % 13) as f64 / 13.0 - 0.5;
            let depth = 6.0 + 22.0 * k + 6.0 * wob;
            let spread = (hi - lo) * (0.1 + 0.25 * k);
            let curve: Vec<(f64, f64)> = band_sweep(lo, hi)
                .into_iter()
                .map(|f| {
                    let dip = |f0: f64| depth / (1.0 + ((f - f0) / (0.05 * mid)).powi(2));
                    (f, -(1.0 + dip(mid - spread) + dip(mid + spread)).min(40.0))
                })
                .collect();
            Trial {
                dims: vars
                    .iter()
                    .enumerate()
                    .map(|(j, (name, a, b))| {
                        let u = (0.2 + 0.1 * j as f64 + 0.4 * k + 0.2 * wob).clamp(0.0, 1.0);
                        format!("{name} {:.2}", a + (b - a) * u)
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
                fit: goal_fit(&curve, goals),
                curve,
            }
        })
        .collect()
}

/// A rounded panel with a title, for the Optimise section's parts.
pub(crate) fn card(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    let v = ui.visuals();
    egui::Frame::none()
        .fill(v.faint_bg_color)
        .stroke(Stroke::new(
            1.0_f32,
            v.widgets.noninteractive.bg_stroke.color,
        ))
        .rounding(8.0)
        .inner_margin(egui::Margin::same(10.0))
        .outer_margin(egui::Margin::symmetric(0.0, 4.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(title).size(14.0).strong());
            ui.add_space(4.0);
            add(ui);
        });
}

/// A small rounded label filled with `c`.
fn pill(ui: &mut egui::Ui, text: &str, c: Color32) {
    egui::Frame::none()
        .fill(c.gamma_multiply(0.85))
        .rounding(10.0)
        .inner_margin(egui::Margin::symmetric(8.0, 2.0))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(Color32::WHITE).strong());
        });
}

/// A variable's range as a slim bar, with its best value marked.
pub(crate) fn range_bar(ui: &mut egui::Ui, lo: f64, hi: f64, best: Option<f64>) {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(140.0, 14.0), egui::Sense::hover());
    let p = ui.painter_at(r);
    let track = egui::Rect::from_center_size(r.center(), egui::vec2(r.width(), 5.0));
    p.rect_filled(track, 3.0, ui.visuals().widgets.inactive.bg_fill);
    if let Some(b) = best {
        let a = ((b - lo) / (hi - lo).max(1e-9)).clamp(0.0, 1.0) as f32;
        let x = track.left() + track.width() * a;
        let fill = egui::Rect::from_min_max(track.left_top(), egui::pos2(x, track.bottom()));
        p.rect_filled(
            fill,
            3.0,
            Color32::from_rgb(45, 120, 210).gamma_multiply(0.7),
        );
        p.circle_filled(
            egui::pos2(x, r.center().y),
            5.5,
            Color32::from_rgb(45, 120, 210),
        );
        p.circle_stroke(
            egui::pos2(x, r.center().y),
            5.5,
            Stroke::new(1.5_f32, Color32::WHITE),
        );
        if !(0.03..=0.97).contains(&a) {
            resp.on_hover_text("At the edge of its range: widen the limits");
        }
    }
}

/// Fills under a curve down to `y0` (a strip of quads).
fn fill_under(p: &egui::Painter, pts: &[egui::Pos2], y0: f32, c: Color32) {
    let mut m = egui::Mesh::default();
    for w in pts.windows(2) {
        let i = m.vertices.len() as u32;
        for q in [w[0], egui::pos2(w[0].x, y0), w[1], egui::pos2(w[1].x, y0)] {
            m.colored_vertex(q, c);
        }
        m.add_triangle(i, i + 1, i + 2);
        m.add_triangle(i + 1, i + 3, i + 2);
    }
    p.add(egui::Shape::mesh(m));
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

/// The optimiser against its goals, as ADS shows it: a coloured meter
/// (green met, red far), the trend, the S11 of the best and latest solves
/// with each goal over its band, and every solve's distance to the goals.
pub(crate) fn goal_view(ui: &mut egui::Ui, t: &[Trial], goals: &[S11Goal]) {
    let ok: Vec<(usize, &Trial, &GoalFit)> = t
        .iter()
        .enumerate()
        .filter_map(|(i, q)| q.fit.as_ref().map(|f| (i, q, f)))
        .collect();
    let Some(&(bi, best, bf)) = ok.iter().max_by(|a, b| a.2.value().total_cmp(&b.2.value())) else {
        return;
    };
    let Some(last) = t.last() else {
        return;
    };
    let green = Color32::from_rgb(40, 170, 70);
    let red = Color32::from_rgb(215, 50, 45);
    let col = goal_colour(bf.miss);
    let strong = ui.visuals().strong_text_color();
    ui.horizontal_wrapped(|ui| {
        let head = if bf.miss <= 0.0 {
            format!("All goals met, by {:.1} dB", -bf.miss)
        } else {
            format!(
                "Best so far: {:.1} dB off the goals (error {:.2})",
                bf.miss, bf.error
            )
        };
        egui::Frame::none()
            .fill(col)
            .rounding(14.0)
            .inner_margin(egui::Margin::symmetric(14.0, 5.0))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(head)
                        .size(15.0)
                        .strong()
                        .color(Color32::WHITE),
                );
            });
        // Trend: the last solve against the closest one before it.
        let before = ok
            .iter()
            .filter(|q| q.0 + 1 < t.len())
            .map(|q| q.2.miss)
            .fold(f64::INFINITY, f64::min);
        if let Some(lf) = &last.fit {
            if before.is_finite() {
                let d = lf.miss - before;
                if d < -0.05 {
                    ui.colored_label(green, format!("⬆ last solve {:.1} dB closer", -d));
                } else if d > 0.05 {
                    ui.colored_label(red, format!("⬇ last solve {d:.1} dB further than the best"));
                } else {
                    ui.weak("= level with the best");
                }
            }
        }
        ui.weak(format!("({} solves)", t.len()));
    });
    // The meter: 20 dB off the goals at the left (red) to 10 dB inside
    // them at the right (green); the goal is the bold mark.
    let w = ui.available_width().clamp(300.0, 720.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 16.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let at = |miss: f64| rect.left() + rect.width() * ((20.0 - miss) / 30.0).clamp(0.0, 1.0) as f32;
    let n = 60;
    for i in 0..n {
        let a = i as f64 / n as f64;
        let r = egui::Rect::from_min_max(
            egui::pos2(rect.left() + rect.width() * a as f32, rect.top() + 4.0),
            egui::pos2(
                rect.left() + rect.width() * (a + 1.0 / n as f64) as f32 + 1.0,
                rect.bottom() - 4.0,
            ),
        );
        p.rect_filled(r, 0.0, goal_colour(20.0 - 30.0 * a));
    }
    p.rect_stroke(
        egui::Rect::from_min_max(
            egui::pos2(rect.left(), rect.top() + 4.0),
            egui::pos2(rect.right(), rect.bottom() - 4.0),
        ),
        4.0,
        Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color),
    );
    p.line_segment(
        [
            egui::pos2(at(0.0), rect.top()),
            egui::pos2(at(0.0), rect.bottom()),
        ],
        Stroke::new(2.0_f32, strong),
    );
    let xb = at(bf.miss);
    p.circle_filled(egui::pos2(xb, rect.center().y), 7.0, col);
    p.circle_stroke(
        egui::pos2(xb, rect.center().y),
        7.0,
        Stroke::new(2.0_f32, Color32::WHITE),
    );
    let small = egui::FontId::proportional(10.0);
    let wt = ui.visuals().weak_text_color();
    let (lr, _) = ui.allocate_exact_size(egui::vec2(w, 12.0), egui::Sense::hover());
    let lp = ui.painter_at(lr);
    for (m, t, al) in [
        (20.0, "20 dB off", egui::Align2::LEFT_TOP),
        (0.0, "goal", egui::Align2::CENTER_TOP),
        (-10.0, "10 dB inside", egui::Align2::RIGHT_TOP),
    ] {
        lp.text(egui::pos2(at(m), lr.top()), al, t, small.clone(), wt);
    }
    ui.label(
        egui::RichText::new(format!("best: solve {}  ·  {}", bi + 1, best.dims))
            .small()
            .weak(),
    );
    ui.add_space(4.0);

    let grid = ui.visuals().widgets.noninteractive.bg_stroke.color;
    let text = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(10.0);
    ui.columns(2, |cols| {
        // S11 of the best (bold) and the latest (thin); each goal over its
        // band, in its colour.
        let c = &best.curve;
        if c.len() >= 2 {
            let ui = &mut cols[0];
            let w = ui.available_width().max(200.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 200.0), egui::Sense::hover());
            let p = ui.painter_at(rect);
            let plot = egui::Rect::from_min_max(
                rect.left_top() + egui::vec2(34.0, 20.0),
                rect.right_bottom() - egui::vec2(8.0, 16.0),
            );
            let (fa, fb) = (c[0].0, c[c.len() - 1].0);
            p.rect_filled(plot.expand(4.0), 6.0, ui.visuals().extreme_bg_color);
            let lo = -40.0_f64;
            let x =
                |f: f64| plot.left() + plot.width() * ((f - fa) / (fb - fa)).clamp(0.0, 1.0) as f32;
            let y = |d: f64| plot.top() + plot.height() * (d.clamp(lo, 0.0) / lo) as f32;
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
            for (i, g) in goals.iter().enumerate() {
                let m = bf.worst.get(i).map_or(f64::NAN, |w| w - g.db);
                let gc = goal_colour(m);
                p.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(x(g.lo), y(g.db)),
                        egui::pos2(x(g.hi), plot.bottom()),
                    ),
                    0.0,
                    gc.gamma_multiply(0.15),
                );
                p.line_segment(
                    [egui::pos2(x(g.lo), y(g.db)), egui::pos2(x(g.hi), y(g.db))],
                    Stroke::new(3.0_f32, gc),
                );
            }
            let mut ticks = vec![fa, fb];
            for g in goals {
                ticks.extend([g.lo, g.hi]);
            }
            for f in ticks {
                p.text(
                    egui::pos2(x(f), plot.bottom() + 2.0),
                    egui::Align2::CENTER_TOP,
                    format!("{f:.2}"),
                    font.clone(),
                    text,
                );
            }
            if !std::ptr::eq(last, best) && last.curve.len() >= 2 {
                let lc = last
                    .fit
                    .as_ref()
                    .map_or(Color32::GRAY, |f| goal_colour(f.miss));
                let pts: Vec<egui::Pos2> = last
                    .curve
                    .iter()
                    .map(|q| egui::pos2(x(q.0), y(q.1)))
                    .collect();
                p.add(egui::Shape::line(pts, Stroke::new(1.2_f32, lc)));
            }
            let pts: Vec<egui::Pos2> = c.iter().map(|q| egui::pos2(x(q.0), y(q.1))).collect();
            fill_under(&p, &pts, y(lo), col.gamma_multiply(0.18));
            p.add(egui::Shape::line(pts, Stroke::new(2.4_f32, strong)));
            p.text(
                egui::pos2(plot.left() - 4.0, rect.top() + 1.0),
                egui::Align2::LEFT_TOP,
                "S11 dB: best bold, latest thin; goals coloured",
                font.clone(),
                text,
            );
        }

        // Every solve's distance to the goals (dB above; below 0 = met),
        // coloured; the closest so far as a line; the met side green.
        let ui = &mut cols[1];
        let w = ui.available_width().max(200.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 200.0), egui::Sense::hover());
        let p = ui.painter_at(rect);
        let plot = egui::Rect::from_min_max(
            rect.left_top() + egui::vec2(34.0, 20.0),
            rect.right_bottom() - egui::vec2(8.0, 16.0),
        );
        let n = t.len().max(2) as f64;
        let top = ok.iter().map(|q| q.2.miss).fold(5.0_f64, f64::max).ceil();
        let bot = ok.iter().map(|q| q.2.miss).fold(-3.0_f64, f64::min).floor();
        p.rect_filled(plot.expand(4.0), 6.0, ui.visuals().extreme_bg_color);
        let x = |i: f64| plot.left() + plot.width() * ((i - 1.0) / (n - 1.0)) as f32;
        let y = |d: f64| plot.top() + plot.height() * ((top - d) / (top - bot)) as f32;
        p.rect_filled(
            egui::Rect::from_min_max(egui::pos2(plot.left(), y(0.0)), plot.right_bottom()),
            0.0,
            green.gamma_multiply(0.15),
        );
        p.line_segment(
            [
                egui::pos2(plot.left(), y(0.0)),
                egui::pos2(plot.right(), y(0.0)),
            ],
            Stroke::new(1.5_f32, green),
        );
        for d in [top, 0.0, bot] {
            p.text(
                egui::pos2(plot.left() - 3.0, y(d)),
                egui::Align2::RIGHT_CENTER,
                format!("{d:+.0}"),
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
        for (i, _, f) in &ok {
            run = run.min(f.miss);
            line.push(egui::pos2(x(*i as f64 + 1.0), y(run)));
        }
        if line.len() >= 2 {
            p.add(egui::Shape::line(line, Stroke::new(1.5_f32, strong)));
        }
        for (i, _, f) in &ok {
            let q = egui::pos2(x(*i as f64 + 1.0), y(f.miss));
            p.circle_filled(q, 5.0, goal_colour(f.miss));
            p.circle_stroke(q, 5.0, Stroke::new(1.2_f32, Color32::WHITE));
        }
        p.text(
            egui::pos2(plot.left() - 4.0, rect.top() + 1.0),
            egui::Align2::LEFT_TOP,
            "dB off the goals per solve (0 = met); line: closest so far",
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
