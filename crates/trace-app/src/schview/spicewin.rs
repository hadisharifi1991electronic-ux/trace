//! The SPICE window: the open sheets as a SPICE deck for ngspice or
//! LTspice, written to a file or run there, the chosen vectors plotted
//! (AC sweeps in dB against a log frequency axis) and, for a transient
//! run of a power circuit, its measurements: output ripple, start-up
//! rise, overshoot and settling, switching frequency, duty and jitter,
//! efficiency, the inductor's current and a load step's dip and recovery.

use super::Schematics;
use eframe::egui::{self, Color32, Pos2, Stroke};
use std::sync::mpsc::{channel, Receiver};
use trace_core::spice::{self, Analysis, Results, Sim};
use trace_core::spice_loop::{self, C};
use trace_core::spice_meas::{self, PowerSetup};

/// Loop gain settings as typed: where the loop is broken and, for the
/// transient frequency response, the sweep.
struct LoopUi {
    on: bool,
    part: String,
    pin: String,
    f1: String,
    f2: String,
    points: String,
    amp: String,
    settle: String,
    cycles: String,
}

impl Default for LoopUi {
    fn default() -> Self {
        LoopUi {
            on: false,
            part: String::new(),
            pin: "1".into(),
            f1: "1k".into(),
            f2: "100k".into(),
            points: "10".into(),
            amp: "20m".into(),
            settle: "1m".into(),
            cycles: "10".into(),
        }
    }
}

type LoopResult = Result<Vec<(f64, C)>, String>;
impl Default for CornersUi {
    fn default() -> Self {
        CornersUi {
            text: String::new(),
            with_loop: false,
            running: None,
            done: Default::default(),
            stop: Default::default(),
            corners: Vec::new(),
            table: None,
            auto: false,
            tol: false,
            tol_text: String::new(),
            method: 0,
            runs: "50".into(),
            seed: "1".into(),
            spread: None,
        }
    }
}

type CornerResults = Vec<Result<Vec<spice_meas::Row>, String>>;

/// A sweep over corners: parts and their values typed one a line
/// (`V1=DC 9,DC 12,DC 16`), run on a thread, shown as one table.
struct CornersUi {
    text: String,
    with_loop: bool,
    running: Option<Receiver<CornerResults>>,
    done: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    corners: Vec<Vec<(String, String)>>,
    table: Option<(Vec<String>, Vec<Vec<String>>)>,
    /// Run the corners on the next frame (TRACE_OPEN).
    auto: bool,
    /// Tolerances instead of a sweep: Monte Carlo or worst case.
    tol: bool,
    tol_text: String,
    /// 0 Monte Carlo uniform, 1 Monte Carlo Gaussian, 2 worst case.
    method: u8,
    runs: String,
    seed: String,
    /// The last run was a tolerance run: its spread table.
    spread: Option<(Vec<String>, Vec<Vec<String>>)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Op,
    Tran,
    Ac,
}

/// The power measurement settings as typed.
struct PowerUi {
    on: bool,
    out: String,
    input: String,
    loads: String,
    sw: String,
    inductor: String,
    from: String,
    to: String,
    tol: String,
    step_on: bool,
    i1: String,
    i2: String,
    at: String,
    rise: String,
    width: String,
    ambient: String,
    /// Thermal resistances, `D1 Q1=60` a line.
    rth: String,
}

impl Default for PowerUi {
    fn default() -> Self {
        PowerUi {
            on: true,
            out: String::new(),
            input: String::new(),
            loads: String::new(),
            sw: String::new(),
            inductor: String::new(),
            from: String::new(),
            to: String::new(),
            tol: "1".into(),
            step_on: false,
            i1: "0.1".into(),
            i2: "1".into(),
            at: String::new(),
            rise: "1u".into(),
            width: String::new(),
            ambient: "25".into(),
            rth: String::new(),
        }
    }
}

pub struct SpiceState {
    pub open: bool,
    kind: Kind,
    sim: Sim,
    step: String,
    stop: String,
    t_start: String,
    max_step: String,
    startup: bool,
    per_decade: String,
    start: String,
    end: String,
    /// Model files, one a line.
    libs: String,
    /// Lines added to the deck (.meas, .param, .model).
    extra: String,
    power: PowerUi,
    lp: LoopUi,
    cn: CornersUi,
    /// The last loop gain (AC or transient), its margins as rows.
    loop_gain: Option<Vec<(f64, C)>>,
    loop_rows: Vec<spice_meas::Row>,
    fra_running: Option<Receiver<LoopResult>>,
    fra_done: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    fra_total: usize,
    /// Start the frequency response on the next frame (TRACE_OPEN).
    auto_fra: bool,
    skipped: Vec<(String, String)>,
    models: Vec<String>,
    elements: usize,
    running: Option<Receiver<Result<Results, String>>>,
    /// The deck the results came from (its parts and nodes).
    deck: Option<spice::Deck>,
    results: Option<Results>,
    report: Result<Vec<spice_meas::Row>, String>,
    shown: Vec<bool>,
    note: Option<(String, bool)>,
}

impl Default for SpiceState {
    fn default() -> Self {
        SpiceState {
            open: false,
            kind: Kind::Ac,
            sim: if spice::find_ngspice().is_none() && spice::find_ltspice().is_some() {
                Sim::LTspice
            } else {
                Sim::Ngspice
            },
            step: "1u".into(),
            stop: "1m".into(),
            t_start: "0".into(),
            max_step: String::new(),
            startup: false,
            per_decade: "20".into(),
            start: "10".into(),
            end: "100meg".into(),
            libs: String::new(),
            extra: String::new(),
            power: PowerUi::default(),
            lp: LoopUi::default(),
            cn: CornersUi::default(),
            loop_gain: None,
            loop_rows: Vec::new(),
            fra_running: None,
            fra_done: Default::default(),
            fra_total: 0,
            auto_fra: false,
            skipped: Vec::new(),
            models: Vec::new(),
            elements: 0,
            running: None,
            deck: None,
            results: None,
            report: Ok(Vec::new()),
            shown: Vec::new(),
            note: None,
        }
    }
}

const COLORS: [Color32; 6] = [
    Color32::from_rgb(80, 160, 255),
    Color32::from_rgb(240, 140, 40),
    Color32::from_rgb(90, 200, 110),
    Color32::from_rgb(230, 80, 90),
    Color32::from_rgb(180, 120, 230),
    Color32::from_rgb(220, 200, 70),
];

/// An optional number: blank is None.
fn opt(s: &str, what: &str) -> Result<Option<f64>, String> {
    if s.trim().is_empty() {
        return Ok(None);
    }
    spice::number(s.trim())
        .map(Some)
        .ok_or(format!("{what} {s:?} is not a number"))
}

impl SpiceState {
    fn analysis(&self) -> Result<Analysis, String> {
        let n =
            |s: &str, what: &str| spice::number(s).ok_or(format!("{what} {s:?} is not a number"));
        Ok(match self.kind {
            Kind::Op => Analysis::Op,
            Kind::Tran => Analysis::Tran {
                step: n(&self.step, "Step")?,
                stop: n(&self.stop, "Stop")?,
                start: opt(&self.t_start, "Start")?.unwrap_or(0.0),
                max_step: opt(&self.max_step, "Max step")?.unwrap_or(0.0),
                startup: self.startup,
            },
            Kind::Ac => Analysis::Ac {
                per_decade: self
                    .per_decade
                    .trim()
                    .parse()
                    .map_err(|_| "Points a decade must be a whole number")?,
                start: n(&self.start, "Start")?,
                stop: n(&self.end, "Stop")?,
            },
        })
    }

    /// The deck's options: simulator, libraries, extra lines, the load
    /// step.
    fn options(&self) -> Result<spice::Options, String> {
        let mut o = spice::Options {
            sim: self.sim,
            libs: self
                .libs
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect(),
            extra: self
                .extra
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect(),
            raw: None,
            loop_break: None,
            inject: String::new(),
            values: Vec::new(),
        };
        if self.lp.on && self.kind != Kind::Op {
            if self.lp.part.trim().is_empty() || self.lp.pin.trim().is_empty() {
                return Err("give the part and pin to break the loop at".into());
            }
            o.loop_break = Some((self.lp.part.trim().into(), self.lp.pin.trim().into()));
        }
        let p = &self.power;
        if self.kind == Kind::Tran && p.on && p.step_on {
            if p.out.trim().is_empty() {
                return Err("the load step needs the output node".into());
            }
            let at = opt(&p.at, "Step at")?.ok_or("give the load step's time")?;
            o.extra.push(spice_meas::load_step_line(
                p.out.trim(),
                opt(&p.i1, "From")?.unwrap_or(0.0),
                opt(&p.i2, "To")?.unwrap_or(0.0),
                at,
                opt(&p.rise, "Rise")?.unwrap_or(1e-6),
                opt(&p.width, "Width")?.unwrap_or(0.0),
            ));
        }
        Ok(o)
    }

    fn power_setup(&self) -> Result<PowerSetup, String> {
        let p = &self.power;
        let s = |x: &str| Some(x.trim().to_string()).filter(|x| !x.is_empty());
        let mut loads: Vec<String> = p
            .loads
            .split([',', '+', ' '])
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect();
        let step_at = if p.step_on {
            loads.push("I_LSTEP".into());
            opt(&p.at, "Step at")?
        } else {
            None
        };
        Ok(PowerSetup {
            out: p.out.trim().to_string(),
            input: s(&p.input),
            loads,
            sw: s(&p.sw),
            inductor: s(&p.inductor),
            from: opt(&p.from, "From")?,
            to: opt(&p.to, "To")?,
            tol: opt(&p.tol, "Band")?.unwrap_or(1.0) / 100.0,
            step_at,
            ambient: opt(&p.ambient, "Ambient")?,
            rth: trace_core::spice_thermal::parse_rth(&p.rth)?,
        })
    }

    /// Fills the power fields left blank from the deck: the output (a node
    /// named OUT or VOUT), the switch node (SW), the input (the first V
    /// source with a DC value), the loads (resistors from the output to
    /// ground), the inductor (the first L).
    fn guess(&mut self, d: &spice::Deck) {
        let p = &mut self.power;
        let up = |s: &str| s.to_ascii_uppercase();
        if p.out.is_empty() {
            if let Some(n) = d
                .nodes
                .iter()
                .find(|n| matches!(up(n).as_str(), "OUT" | "VOUT"))
                .or_else(|| d.nodes.iter().find(|n| up(n).contains("OUT")))
            {
                p.out = n.clone();
            }
        }
        if p.sw.is_empty() {
            if let Some(n) = d.nodes.iter().find(|n| up(n).contains("SW")) {
                p.sw = n.clone();
            }
        }
        if p.input.is_empty() {
            if let Some(v) = d
                .placed
                .iter()
                .find(|x| x.name.starts_with('V') && x.value.is_some())
            {
                p.input = v.designator.clone();
            }
        }
        if p.loads.is_empty() && !p.out.is_empty() {
            let l: Vec<String> = d
                .placed
                .iter()
                .filter(|x| {
                    x.name.starts_with('R')
                        && x.nodes.contains(&p.out)
                        && x.nodes.iter().any(|n| n == "0")
                })
                .map(|x| x.designator.clone())
                .collect();
            p.loads = l.join(", ");
        }
        if p.inductor.is_empty() {
            if let Some(l) = d.placed.iter().find(|x| x.name.starts_with('L')) {
                p.inductor = l.designator.clone();
            }
        }
    }

    fn measure(&mut self) {
        self.report = match (&self.results, &self.deck) {
            (Some(r), Some(d)) if self.kind == Kind::Tran && self.power.on && !r.complex => {
                self.power_setup().and_then(|ps| {
                    if ps.out.is_empty() {
                        Err("give the output node".into())
                    } else {
                        spice_meas::power_report(r, d, &ps)
                    }
                })
            }
            _ => Ok(Vec::new()),
        };
    }
}

impl Schematics {
    pub fn open_spice(&mut self) {
        self.spice.open = true;
    }

    /// TRACE_OPEN=spice:power: a transient run with the power
    /// measurements, started at once (`spice:power:STEP:STOP[:lt]`,
    /// `[:fra=...]` or `[:corners=V1=DC 9,DC 16;R5=1,3]`).
    pub fn open_spice_power(&mut self, arg: &str) {
        let st = &mut self.spice;
        st.open = true;
        st.kind = Kind::Tran;
        let w: Vec<&str> = arg.split(':').filter(|s| !s.is_empty()).collect();
        if let (Some(a), Some(b)) = (w.first(), w.get(1)) {
            st.step = a.to_string();
            st.stop = b.to_string();
            st.max_step = a.to_string();
        }
        if w.contains(&"lt") {
            st.sim = Sim::LTspice;
        }
        if let Some(l) = std::env::var_os("TRACE_SPICE_LIB") {
            st.libs = l.to_string_lossy().into_owned();
        }
        // corners=V1=DC 9,DC 16;R5=1,3: the corners (sweeps split by ;).
        if let Some(c) = w.iter().find_map(|x| x.strip_prefix("corners=")) {
            st.cn.text = c.replace(';', "\n");
            st.cn.auto = true;
            return;
        }
        // tol=R1 R2=1%;C1=20%[:wc|:mc=N]: tolerances.
        if let Some(c) = w.iter().find_map(|x| x.strip_prefix("tol=")) {
            st.cn.tol = true;
            st.cn.tol_text = c.replace(';', "\n");
            if w.contains(&"wc") {
                st.cn.method = 2;
            }
            if let Some(n) = w.iter().find_map(|x| x.strip_prefix("mc=")) {
                st.cn.runs = n.to_string();
            }
            st.cn.auto = true;
            return;
        }
        // fra=PART.PIN.F1.F2.N.SETTLE: the frequency response instead.
        if let Some(f) = w.iter().find_map(|x| x.strip_prefix("fra=")) {
            let p: Vec<&str> = f.split('.').collect();
            st.lp.on = true;
            st.lp.part = p.first().unwrap_or(&"").to_string();
            st.lp.pin = p.get(1).unwrap_or(&"1").to_string();
            for (i, field) in [
                &mut st.lp.f1,
                &mut st.lp.f2,
                &mut st.lp.points,
                &mut st.lp.settle,
            ]
            .into_iter()
            .enumerate()
            {
                if let Some(v) = p.get(i + 2) {
                    *field = v.to_string();
                }
            }
            st.auto_fra = true;
            return;
        }
        self.spice_start = true;
    }

    fn spice_deck(&self, a: &Analysis, o: &spice::Options) -> spice::Deck {
        let sheets: Vec<&trace_core::Sheet> =
            self.slots.iter().filter_map(|s| s.sheet.as_ref()).collect();
        let names: Vec<&str> = self
            .slots
            .iter()
            .filter(|s| s.sheet.is_some())
            .map(|s| s.name.as_str())
            .collect();
        let title = self
            .project
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Trace".into());
        spice::deck_with(&title, &sheets, Some(&names), self.scope, a, o)
    }

    pub(super) fn spice_window(&mut self, ctx: &egui::Context) {
        if !self.spice.open {
            return;
        }
        if let Some(rx) = &self.spice.running {
            match rx.try_recv() {
                Ok(r) => {
                    self.spice.running = None;
                    match r {
                        Ok(r) => {
                            // Node voltages shown first, a few of them;
                            // the output first when it is known.
                            let out = format!("v({})", self.spice.power.out).to_ascii_lowercase();
                            let has_out = r.names.iter().any(|n| n.to_ascii_lowercase() == out);
                            self.spice.shown = (0..r.names.len())
                                .map(|i| {
                                    let n = r.names[i].to_ascii_lowercase();
                                    if has_out && self.spice.kind == Kind::Tran {
                                        n == out
                                    } else {
                                        i > 0 && i <= 3 && n.starts_with("v(")
                                    }
                                })
                                .collect();
                            self.spice.note = Some((
                                format!(
                                    "{} ({}): {} vectors, {} points",
                                    r.plot,
                                    self.spice.sim.name(),
                                    r.names.len(),
                                    r.values.first().map_or(0, |v| v.len())
                                ),
                                false,
                            ));
                            // The loop gain from an AC run with a break.
                            self.spice.loop_gain = None;
                            self.spice.loop_rows.clear();
                            if let (Some((a, b)), true) = (
                                self.spice.deck.as_ref().and_then(|d| d.loop_nodes.clone()),
                                r.complex,
                            ) {
                                if let Some(t) = spice_loop::from_ac(&r, &a, &b) {
                                    self.spice.loop_rows =
                                        spice_loop::report(&spice_loop::margins(&t));
                                    self.spice.loop_gain = Some(t);
                                }
                            }
                            // A run the simulator gave up on part way.
                            if let (Analysis::Tran { stop, .. }, Some(&last)) = (
                                self.spice.analysis().unwrap_or(Analysis::Op),
                                r.axis().last(),
                            ) {
                                if last < 0.999 * stop {
                                    self.spice.note = Some((
                                        format!(
                                            "{} stopped at {} of {}: it could not converge (time step too small); see the model's switches and sources",
                                            self.spice.sim.name(),
                                            spice_meas::eng(last, "s"),
                                            spice_meas::eng(stop, "s")
                                        ),
                                        true,
                                    ));
                                }
                            }
                            self.spice.results = Some(r);
                            self.spice.measure();
                        }
                        Err(e) => self.spice.note = Some((e, true)),
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(200))
                }
                Err(_) => self.spice.running = None,
            }
        }
        if let Some(rx) = &self.spice.fra_running {
            match rx.try_recv() {
                Ok(r) => {
                    self.spice.fra_running = None;
                    match r {
                        Ok(t) => {
                            self.spice.loop_rows = spice_loop::report(&spice_loop::margins(&t));
                            self.spice.note = Some((
                                format!("Frequency response: {} frequencies", t.len()),
                                false,
                            ));
                            self.spice.loop_gain = Some(t);
                        }
                        Err(e) => self.spice.note = Some((e, true)),
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(300))
                }
                Err(_) => self.spice.fra_running = None,
            }
        }
        if let Some(rx) = &self.spice.cn.running {
            match rx.try_recv() {
                Ok(res) => {
                    let cn = &mut self.spice.cn;
                    cn.running = None;
                    let n = res.len();
                    cn.table = Some(spice_meas::corner_table(&cn.corners[..n], &res));
                    if cn.tol {
                        cn.spread = Some(trace_core::spice_tol::spread_table(
                            &trace_core::spice_tol::spreads(&res),
                        ));
                    }
                    self.spice.note =
                        Some((format!("{n} of {} runs done", cn.corners.len()), false));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => self.spice.cn.running = None,
            }
        }
        let mut open = true;
        let mut corners = std::mem::take(&mut self.spice.cn.auto);
        let mut fra = std::mem::take(&mut self.spice.auto_fra);
        let (mut write, mut run) = (false, std::mem::take(&mut self.spice_start));
        let mut remeasure = false;
        let st = &mut self.spice;
        egui::Window::new("SPICE Simulation")
            .open(&mut open)
            .default_size([820.0, 680.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut st.kind, Kind::Op, "Operating point");
                    ui.selectable_value(&mut st.kind, Kind::Tran, "Transient");
                    ui.selectable_value(&mut st.kind, Kind::Ac, "AC sweep");
                    ui.separator();
                    ui.label("Simulator");
                    ui.selectable_value(&mut st.sim, Sim::Ngspice, "ngspice");
                    ui.selectable_value(&mut st.sim, Sim::LTspice, "LTspice");
                });
                ui.horizontal(|ui| match st.kind {
                    Kind::Op => {
                        ui.label("DC voltages and currents at rest.");
                    }
                    Kind::Tran => {
                        let field = |ui: &mut egui::Ui, label: &str, s: &mut String, hint: &str| {
                            ui.label(label);
                            ui.add(egui::TextEdit::singleline(s).desired_width(64.0).hint_text(hint));
                        };
                        field(ui, "Step", &mut st.step, "1u");
                        field(ui, "Stop", &mut st.stop, "1m");
                        field(ui, "Save from", &mut st.t_start, "0");
                        field(ui, "Max step", &mut st.max_step, "auto");
                        ui.add_enabled(
                            st.sim == Sim::LTspice,
                            egui::Checkbox::new(&mut st.startup, "Start-up"),
                        )
                        .on_hover_text("LTspice's startup: the supplies ramp up from zero (ngspice: give the source a PULSE or PWL)");
                    }
                    Kind::Ac => {
                        ui.label("Points a decade");
                        ui.add(egui::TextEdit::singleline(&mut st.per_decade).desired_width(40.0));
                        ui.label("from");
                        ui.add(egui::TextEdit::singleline(&mut st.start).desired_width(70.0));
                        ui.label("to");
                        ui.add(egui::TextEdit::singleline(&mut st.end).desired_width(70.0));
                        ui.label("Hz (10k, 2.4g)");
                    }
                });
                if st.kind == Kind::Tran {
                    ui.label(
                        egui::RichText::new(
                            "For switchers set Max step to 1/100 of the switching period or less: ripple, edges and jitter are read from the points.",
                        )
                        .small()
                        .weak(),
                    );
                }
                egui::CollapsingHeader::new("Models and extra lines")
                    .id_salt("spice_models")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Model files (one a line)");
                            if ui.button("Add…").clicked() {
                                if let Some(p) = rfd::FileDialog::new()
                                    .add_filter("SPICE models", &["lib", "sub", "mod", "cir", "txt", "inc", "sp"])
                                    .pick_file()
                                {
                                    if !st.libs.is_empty() && !st.libs.ends_with('\n') {
                                        st.libs.push('\n');
                                    }
                                    st.libs += &p.display().to_string();
                                }
                            }
                        });
                        ui.add(
                            egui::TextEdit::multiline(&mut st.libs)
                                .desired_rows(2)
                                .desired_width(f32::INFINITY)
                                .hint_text("C:\\models\\infineon_mosfets.lib, or LT8610.sub (LTspice finds its own)"),
                        );
                        ui.label("Extra lines (.meas, .param, .model, .ic)");
                        ui.add(
                            egui::TextEdit::multiline(&mut st.extra)
                                .desired_rows(2)
                                .desired_width(f32::INFINITY)
                                .code_editor()
                                .hint_text(".meas tran vavg AVG v(out) FROM=1m TO=2m"),
                        );
                        ui.label(
                            egui::RichText::new(
                                "Parts: R, C, L by value (C and L parasitics after it: 22uF Rser=5m Lser=1n, 4.7uH DCR=20m); D (pins A, K), Q (C, B, E), M (D, G, S: LTspice's own Si4410DY and the like) with the model as the value; V and I sources: DC 5, AC 1, PULSE(...), PWL(...); any part whose description starts SPICE: gives its own line ({1} = pin 1's node, {D} = designator): LT regulators (SPICE: X{D} {1} {2} … LT8610 with LT8610.sub above), vendor MOSFET subcircuits. GND nets are node 0.",
                            )
                            .small(),
                        );
                    });
                if st.kind == Kind::Tran {
                    egui::CollapsingHeader::new("Power measurements")
                        .id_salt("spice_power")
                        .default_open(true)
                        .show(ui, |ui| {
                            let p = &mut st.power;
                            ui.checkbox(&mut p.on, "Measure ripple, start-up, switching, jitter, efficiency");
                            ui.add_enabled_ui(p.on, |ui| {
                                egui::Grid::new("spice_power_grid").num_columns(6).show(ui, |ui| {
                                    let f = |ui: &mut egui::Ui, label: &str, s: &mut String, hint: &str, tip: &str| {
                                        ui.label(label).on_hover_text(tip);
                                        ui.add(egui::TextEdit::singleline(s).desired_width(90.0).hint_text(hint))
                                            .on_hover_text(tip);
                                    };
                                    f(ui, "Output node", &mut p.out, "OUT", "The net whose ripple, start-up and load step are measured");
                                    f(ui, "Input source", &mut p.input, "V1", "The supply's V part: input power");
                                    f(ui, "Loads", &mut p.loads, "R5, R6", "R or I parts on the output: output power");
                                    ui.end_row();
                                    f(ui, "Switch node", &mut p.sw, "SW", "Frequency, duty, edges and jitter");
                                    f(ui, "Inductor", &mut p.inductor, "L1", "Average, ripple and peak current");
                                    f(ui, "Band ±%", &mut p.tol, "1", "Settling band: this share of Vout plus half the ripple");
                                    ui.end_row();
                                    f(ui, "From", &mut p.from, "auto", "The steady-state window (blank: the last 20% of the run, before any load step)");
                                    f(ui, "To", &mut p.to, "auto", "");
                                    f(ui, "Ambient °C", &mut p.ambient, "25", "Part temperatures: ambient plus each part's loss times its thermal resistance");
                                    ui.end_row();
                                    f(ui, "Rθ K/W", &mut p.rth, "D1 Q1=60", "Junction-to-ambient thermal resistance by part (several: D1=60; Q1=40). Diodes and transistors without one get a typical figure for their footprint (SMA 100, SOT-23 300, DPAK 50 ...): little copper, so real boards run cooler. Chip resistors are checked against their size's rating.");
                                    ui.end_row();
                                });
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut p.step_on, "Load step")
                                        .on_hover_text("A current source on the output node: its dip, overshoot and recovery");
                                    ui.add_enabled_ui(p.step_on, |ui| {
                                        let f = |ui: &mut egui::Ui, label: &str, s: &mut String, hint: &str| {
                                            ui.label(label);
                                            ui.add(egui::TextEdit::singleline(s).desired_width(56.0).hint_text(hint));
                                        };
                                        f(ui, "from", &mut p.i1, "0.1");
                                        f(ui, "to", &mut p.i2, "1");
                                        f(ui, "A at", &mut p.at, "0.8m");
                                        f(ui, "s, rise", &mut p.rise, "1u");
                                        f(ui, "width", &mut p.width, "stays");
                                    });
                                });
                            });
                        });
                }
                if st.kind != Kind::Op {
                    egui::CollapsingHeader::new("Loop gain (Bode, phase and gain margin)")
                        .id_salt("spice_loop")
                        .default_open(st.lp.on)
                        .show(ui, |ui| {
                            let lp = &mut st.lp;
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut lp.on, "Break the loop at part")
                                    .on_hover_text("A source in series with this pin (Middlebrook's injection): usually the top of the feedback divider, pin on the output side");
                                ui.add(egui::TextEdit::singleline(&mut lp.part).desired_width(56.0).hint_text("R5"));
                                ui.label("pin");
                                ui.add(egui::TextEdit::singleline(&mut lp.pin).desired_width(36.0).hint_text("1"));
                            });
                            if st.kind == Kind::Ac {
                                ui.label(
                                    egui::RichText::new(
                                        "Run the AC sweep: the loop gain T = -v(out side)/v(pin side) is plotted with its crossover and margins. For linear circuits and averaged models (LDOs, op-amp loops); a switching regulator needs the frequency response from the Transient tab.",
                                    )
                                    .small(),
                                );
                            } else {
                                ui.horizontal(|ui| {
                                    let f = |ui: &mut egui::Ui, label: &str, s: &mut String, hint: &str| {
                                        ui.label(label);
                                        ui.add(egui::TextEdit::singleline(s).desired_width(52.0).hint_text(hint));
                                    };
                                    f(ui, "From", &mut lp.f1, "1k");
                                    f(ui, "to", &mut lp.f2, "100k");
                                    f(ui, "Hz,", &mut lp.points, "10");
                                    f(ui, "points; sine", &mut lp.amp, "20m");
                                    f(ui, "V, settle", &mut lp.settle, "1m");
                                    f(ui, "s, cycles", &mut lp.cycles, "10");
                                });
                                ui.horizontal(|ui| {
                                    let busy = st.fra_running.is_some();
                                    let label = if busy {
                                        format!(
                                            "Measuring… {}/{}",
                                            st.fra_done.load(std::sync::atomic::Ordering::Relaxed),
                                            st.fra_total
                                        )
                                    } else {
                                        "Measure the frequency response".into()
                                    };
                                    if ui
                                        .add_enabled(lp.on && !busy && st.running.is_none(), egui::Button::new(label))
                                        .on_hover_text("One transient run a frequency with a small sine in the loop, read over whole cycles once settled: works on switching models (LT8610, a PWM circuit). Keep the sine small (10-50 mV) so the loop stays linear.")
                                        .clicked()
                                    {
                                        fra = true;
                                    }
                                });
                            }
                        });
                }
                if st.kind == Kind::Tran {
                    egui::CollapsingHeader::new("Corners and tolerances")
                        .id_salt("spice_corners")
                        .default_open(!st.cn.text.is_empty() || !st.cn.tol_text.is_empty())
                        .show(ui, |ui| {
                            let cn = &mut st.cn;
                            let busy = cn.running.is_some();
                            ui.add_enabled_ui(!busy, |ui| {
                                ui.horizontal(|ui| {
                                    ui.selectable_value(&mut cn.tol, false, "Sweep values");
                                    ui.selectable_value(&mut cn.tol, true, "Tolerances");
                                });
                            });
                            if cn.tol {
                                ui.label(
                                    egui::RichText::new(
                                        "Parts and their tolerance, a group a line (R, C, L values and sources' DC level): run at random values within them (Monte Carlo: uniform, or Gaussian with the tolerance at 3σ) or at every combination of their extremes (worst case, up to 8 parts); each measurement's min, mean, max and σ, and where its extremes fell.",
                                    )
                                    .small(),
                                );
                                ui.add(
                                    egui::TextEdit::multiline(&mut cn.tol_text)
                                        .desired_rows(2)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("R1 R2=1%\nC1=20%\nV2=2%"),
                                );
                                ui.horizontal(|ui| {
                                    ui.selectable_value(&mut cn.method, 0, "Monte Carlo");
                                    ui.selectable_value(&mut cn.method, 1, "Gaussian");
                                    ui.selectable_value(&mut cn.method, 2, "Worst case");
                                    if cn.method < 2 {
                                        ui.label("runs");
                                        ui.add(egui::TextEdit::singleline(&mut cn.runs).desired_width(44.0));
                                        ui.label("seed");
                                        ui.add(egui::TextEdit::singleline(&mut cn.seed).desired_width(36.0));
                                    }
                                });
                            } else {
                                ui.label(
                                    egui::RichText::new(
                                        "One part a line, its values after = separated by commas; every combination is run with the power measurements above (and the frequency response, if ticked) and shown as one table: worst cases at a glance.",
                                    )
                                    .small(),
                                );
                                ui.add(
                                    egui::TextEdit::multiline(&mut cn.text)
                                        .desired_rows(2)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("V1=DC 9,DC 12,DC 16\nR5=1.1,3.3,33"),
                                );
                            }
                            ui.horizontal(|ui| {
                                ui.add_enabled(
                                    st.lp.on,
                                    egui::Checkbox::new(&mut cn.with_loop, "with the frequency response (Loop gain above)"),
                                );
                                if busy {
                                    ui.label(format!(
                                        "Run {}/{}",
                                        (cn.done.load(std::sync::atomic::Ordering::Relaxed) + 1).min(cn.corners.len()),
                                        cn.corners.len()
                                    ));
                                    if ui.button("Stop").clicked() {
                                        cn.stop.store(true, std::sync::atomic::Ordering::Relaxed);
                                    }
                                } else if ui
                                    .add_enabled(
                                        st.running.is_none() && st.fra_running.is_none(),
                                        egui::Button::new(if cn.tol { "Run tolerances" } else { "Run corners" }),
                                    )
                                    .clicked()
                                {
                                    corners = true;
                                }
                                if let (Some((h, l)), false) = (&cn.table, busy) {
                                    if ui.button("Save CSV…").clicked() {
                                        if let Some(p) = rfd::FileDialog::new()
                                            .add_filter("CSV", &["csv"])
                                            .set_file_name("corners.csv")
                                            .save_file()
                                        {
                                            if let Err(e) = std::fs::write(&p, spice_meas::table_csv(h, l)) {
                                                st.note = Some((format!("{}: {e}", p.display()), true));
                                            }
                                        }
                                    }
                                }
                            });
                            let grid = |ui: &mut egui::Ui, id: &str, h: &[String], l: &[Vec<String>]| {
                                egui::Grid::new(id).striped(true).show(ui, |ui| {
                                    for c in h {
                                        ui.label(egui::RichText::new(c).strong());
                                    }
                                    ui.end_row();
                                    for row in l {
                                        for c in row {
                                            ui.label(c);
                                        }
                                        ui.end_row();
                                    }
                                });
                            };
                            if let (Some((h, l)), true) = (&cn.spread, cn.tol) {
                                grid(ui, "spice_spread_grid", h, l);
                            }
                            if let (Some((h, l)), true) = (&cn.table, cn.tol) {
                                egui::CollapsingHeader::new(format!("Each run ({})", l.len()))
                                    .id_salt("spice_tol_runs")
                                    .show(ui, |ui| {
                                        egui::ScrollArea::both().max_height(200.0).id_salt("spice_tol_scroll").show(ui, |ui| {
                                            grid(ui, "spice_tol_grid", h, l);
                                        });
                                    });
                            } else if let Some((h, l)) = &cn.table {
                                egui::ScrollArea::both().max_height(200.0).id_salt("spice_corner_scroll").show(ui, |ui| {
                                    egui::Grid::new("spice_corner_grid").striped(true).show(ui, |ui| {
                                        for c in h {
                                            ui.label(egui::RichText::new(c).strong());
                                        }
                                        ui.end_row();
                                        for row in l {
                                            for c in row {
                                                ui.label(c);
                                            }
                                            ui.end_row();
                                        }
                                    });
                                });
                            }
                        });
                }
                ui.horizontal(|ui| {
                    if ui.button("Write deck…").clicked() {
                        write = true;
                    }
                    let can = st.running.is_none();
                    let label = if can {
                        format!("Run in {}", st.sim.name())
                    } else {
                        "Running…".into()
                    };
                    let tip = match st.sim {
                        Sim::Ngspice => "ngspice from the PATH, C:\\Spice64\\bin, or TRACE_NGSPICE",
                        Sim::LTspice => "LTspice from its install folder (ADI\\LTspice), the PATH, or TRACE_LTSPICE",
                    };
                    if ui.add_enabled(can, egui::Button::new(label)).on_hover_text(tip).clicked() {
                        run = true;
                    }
                    if st.results.is_some() && st.kind == Kind::Tran && st.power.on && ui.button("Measure again").clicked() {
                        remeasure = true;
                    }
                    if let Some((t, err)) = &st.note {
                        let c = if *err { Color32::from_rgb(230, 90, 80) } else { ui.visuals().text_color() };
                        ui.colored_label(c, t);
                    }
                });
                if !st.skipped.is_empty() || (!st.models.is_empty() && st.sim == Sim::Ngspice) {
                    egui::CollapsingHeader::new(format!(
                        "{} elements written, {} parts left out",
                        st.elements,
                        st.skipped.len()
                    ))
                    .id_salt("spice_skipped")
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
                            if !st.models.is_empty() && st.sim == Sim::Ngspice {
                                ui.label(format!(
                                    "Models {}: ngspice needs them from a model file; LTspice knows its own parts",
                                    st.models.join(", ")
                                ));
                            }
                            for (p, why) in &st.skipped {
                                ui.label(format!("{p}: {why}"));
                            }
                        });
                    });
                }
                ui.separator();
                if let Some(t) = &st.loop_gain {
                    ui.horizontal_wrapped(|ui| {
                        for (k, v) in &st.loop_rows {
                            ui.label(egui::RichText::new(format!("{k}:")).strong());
                            ui.label(v);
                            ui.add_space(8.0);
                        }
                    });
                    bode(ui, t);
                    if st.kind != Kind::Ac {
                        return;
                    }
                }
                let Some(r) = &st.results else {
                    return;
                };
                if r.values.first().map_or(0, |v| v.len()) <= 1 {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        egui::Grid::new("spice_op").striped(true).show(ui, |ui| {
                            for (n, v) in r.names.iter().zip(&r.values).skip(1) {
                                ui.label(n);
                                ui.label(format!("{:.6e}", v.first().map_or(0.0, |c| c[0])));
                                ui.end_row();
                            }
                        });
                    });
                    return;
                }
                match &st.report {
                    Ok(rows) if !rows.is_empty() => {
                        egui::CollapsingHeader::new("Measurements")
                            .id_salt("spice_report")
                            .default_open(true)
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical().max_height(230.0).show(ui, |ui| {
                                egui::Grid::new("spice_report_grid")
                                    .striped(true)
                                    .num_columns(2)
                                    .show(ui, |ui| {
                                        for (k, v) in rows {
                                            ui.label(egui::RichText::new(k).strong());
                                            ui.label(v);
                                            ui.end_row();
                                        }
                                    });
                                });
                            });
                    }
                    Err(e) => {
                        ui.colored_label(Color32::from_rgb(230, 90, 80), format!("Measurements: {e}"));
                    }
                    _ => {}
                }
                ui.horizontal_wrapped(|ui| {
                    let mut k = 0;
                    for (i, n) in r.names.iter().enumerate().skip(1) {
                        let c = if st.shown[i] {
                            k += 1;
                            COLORS[(k - 1) % COLORS.len()]
                        } else {
                            ui.visuals().text_color()
                        };
                        ui.checkbox(&mut st.shown[i], egui::RichText::new(n).color(c));
                    }
                });
                if !r.complex {
                    // The shown traces measured over the window.
                    let t = r.axis();
                    let (t0, t1) = (t[0], t[t.len() - 1]);
                    let from = opt(&st.power.from, "").ok().flatten().unwrap_or(t0);
                    let to = opt(&st.power.to, "").ok().flatten().unwrap_or(t1);
                    let mut k = 0;
                    for (i, n) in r.names.iter().enumerate().skip(1) {
                        if !st.shown[i] {
                            continue;
                        }
                        k += 1;
                        let y: Vec<f64> = r.values[i].iter().map(|c| c[0]).collect();
                        if let Some(s) = spice_meas::trace_report(&t, &y, from, to) {
                            ui.label(
                                egui::RichText::new(format!("{n}: {s}"))
                                    .small()
                                    .color(COLORS[(k - 1) % COLORS.len()]),
                            );
                        }
                    }
                }
                plot(ui, r, &st.shown);
            });
        if remeasure {
            self.spice.measure();
        }
        if write || run {
            let ready = self
                .spice
                .analysis()
                .and_then(|a| Ok((a, self.spice.options()?)));
            match ready {
                Err(e) => self.spice.note = Some((e, true)),
                Ok((a, o)) if write => {
                    let d = self.spice_deck(&a, &o);
                    self.spice.skipped = d.skipped.clone();
                    self.spice.models = d.models.clone();
                    self.spice.elements = d.elements;
                    let ext = if o.sim == Sim::LTspice { "net" } else { "cir" };
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("SPICE deck", &["cir", "net", "sp"])
                        .add_filter("LTspice schematic", &["asc"])
                        .set_file_name(format!("deck.{ext}"))
                        .save_file()
                    {
                        let asc = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("asc"));
                        let text = if asc {
                            let o = spice::Options {
                                sim: Sim::LTspice,
                                ..o.clone()
                            };
                            trace_core::spice_asc::to_asc(&self.spice_deck(&a, &o))
                        } else {
                            d.text.clone()
                        };
                        self.spice.note = Some(match std::fs::write(&p, text) {
                            Ok(()) => (format!("Wrote {}", p.display()), false),
                            Err(e) => (format!("{}: {e}", p.display()), true),
                        });
                    }
                }
                Ok((a, mut o)) => match o.sim.find() {
                    None => self.spice.note = Some((o.sim.not_found().into(), true)),
                    Some(exe) => {
                        let dir = std::env::temp_dir()
                            .join(format!("trace_spice_{}", std::process::id()));
                        o.raw = Some(dir.join("out.raw"));
                        let d = self.spice_deck(&a, &o);
                        if self.spice.kind == Kind::Tran {
                            self.spice.guess(&d);
                            // The load step needs the output, which may
                            // only now be guessed.
                            if self.spice.power.step_on
                                && !o.extra.iter().any(|l| l.starts_with("I_LSTEP"))
                            {
                                if let Ok(o2) = self.spice.options() {
                                    o.extra = o2.extra;
                                }
                            }
                        }
                        let d = self.spice_deck(&a, &o);
                        self.spice.skipped = d.skipped.clone();
                        self.spice.models = d.models.clone();
                        self.spice.elements = d.elements;
                        let text = d.text.clone();
                        self.spice.deck = Some(d);
                        let sim = o.sim;
                        let (tx, rx) = channel();
                        let ctx = ctx.clone();
                        std::thread::spawn(move || {
                            let r = spice::run_with(sim, &exe, &text, &dir).map(|x| x.0);
                            let _ = std::fs::remove_dir_all(&dir);
                            let _ = tx.send(r);
                            ctx.request_repaint();
                        });
                        self.spice.running = Some(rx);
                        self.spice.note = Some((format!("Running {}…", sim.name()), false));
                    }
                },
            }
        }
        if fra {
            self.start_fra(ctx);
        }
        if corners {
            self.start_corners(ctx);
        }
        self.spice.open = open;
    }

    /// The sheets, their names, the title and scope, owned for a thread.
    fn owned_sheets(&self) -> (Vec<trace_core::Sheet>, Vec<String>, String) {
        let sheets: Vec<trace_core::Sheet> =
            self.slots.iter().filter_map(|s| s.sheet.clone()).collect();
        let names: Vec<String> = self
            .slots
            .iter()
            .filter(|s| s.sheet.is_some())
            .map(|s| s.name.clone())
            .collect();
        let title = self
            .project
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Trace".into());
        (sheets, names, title)
    }

    /// Runs every corner on a thread: the power report and, if asked,
    /// the frequency response at each.
    fn start_corners(&mut self, ctx: &egui::Context) {
        let parsed = (|| -> Result<_, String> {
            let tol = self.spice.cn.tol;
            let sweeps = if tol {
                Vec::new()
            } else {
                spice_meas::parse_sweeps(&self.spice.cn.text)?
            };
            if sweeps.is_empty() && !tol {
                return Err("type a part and its values: V1=DC 9,DC 12".into());
            }
            let a = self.spice.analysis()?;
            let o = self.spice.options()?;
            let exe = o.sim.find().ok_or(o.sim.not_found())?;
            // Blank power fields filled in from the deck first.
            let d = self.spice_deck(&a, &o);
            let corners = if tol {
                use trace_core::spice_tol as stl;
                let cn = &self.spice.cn;
                let tols = stl::parse_tols(&cn.tol_text)?;
                if tols.is_empty() {
                    return Err("type parts and a tolerance: R1 R2=1%".into());
                }
                let n = || {
                    cn.runs
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("Runs must be a whole number")
                };
                let m = match cn.method {
                    0 => stl::Method::Uniform(n()?),
                    1 => stl::Method::Gauss(n()?),
                    _ => stl::Method::WorstCase,
                };
                let seed = cn
                    .seed
                    .trim()
                    .parse()
                    .map_err(|_| "Seed must be a whole number")?;
                stl::runs(&d, &tols, &stl::factors(&tols, m, seed)?)?
            } else {
                spice_meas::corners(&sweeps)
            };
            for (p, _) in &sweeps {
                if !d
                    .placed
                    .iter()
                    .any(|x| x.designator.eq_ignore_ascii_case(p))
                    && !d.skipped.iter().any(|(x, _)| x.eq_ignore_ascii_case(p))
                {
                    return Err(format!("no part {p} on the sheets"));
                }
            }
            self.spice.guess(&d);
            let o = self.spice.options()?;
            let power = if self.spice.power.on {
                let ps = self.spice.power_setup()?;
                if ps.out.is_empty() {
                    return Err("give the output node".into());
                }
                Some(ps)
            } else {
                None
            };
            let fra = if self.spice.cn.with_loop && self.spice.lp.on {
                let lp = &self.spice.lp;
                let n = |s: &str, what: &str| {
                    spice::number(s.trim()).ok_or(format!("{what} {s:?} is not a number"))
                };
                Some(spice_meas::FraSpec {
                    freqs: spice_loop::log_freqs(
                        n(&lp.f1, "From")?,
                        n(&lp.f2, "To")?,
                        lp.points
                            .trim()
                            .parse()
                            .map_err(|_| "Points must be a whole number")?,
                    ),
                    amp: n(&lp.amp, "Sine")?,
                    settle: n(&lp.settle, "Settle")?,
                    cycles: n(&lp.cycles, "Cycles")?,
                    max_step: match a {
                        Analysis::Tran { max_step, .. } => max_step,
                        _ => 0.0,
                    },
                })
            } else {
                None
            };
            if power.is_none() && fra.is_none() {
                return Err("tick the power measurements or the frequency response".into());
            }
            // The loop is broken only for the frequency response.
            let o = spice::Options {
                loop_break: if fra.is_some() { o.loop_break } else { None },
                ..o
            };
            Ok((corners, a, o, exe, power, fra))
        })();
        let (corners, a, mut o, exe, power, fra) = match parsed {
            Ok(x) => x,
            Err(e) => {
                self.spice.note = Some((e, true));
                return;
            }
        };
        let (sheets, names, title) = self.owned_sheets();
        let scope = self.scope;
        let dir = std::env::temp_dir().join(format!("trace_corners_{}", std::process::id()));
        o.raw = Some(dir.join("out.raw"));
        let cn = &mut self.spice.cn;
        cn.corners = corners.clone();
        cn.table = None;
        cn.spread = None;
        cn.done = Default::default();
        cn.stop = Default::default();
        let (done, stop) = (cn.done.clone(), cn.stop.clone());
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let refs: Vec<&trace_core::Sheet> = sheets.iter().collect();
            let nm: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
            let res = spice_meas::run_corners(
                o.sim,
                &exe,
                &dir,
                &o,
                &a,
                &corners,
                power.as_ref(),
                fra.as_ref(),
                |o, an| spice::deck_with(&title, &refs, Some(&nm), scope, an, o),
                |k, _| {
                    done.store(k, std::sync::atomic::Ordering::Relaxed);
                    ctx.request_repaint();
                    !stop.load(std::sync::atomic::Ordering::Relaxed)
                },
            );
            let _ = std::fs::remove_dir_all(&dir);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        cn.running = Some(rx);
        self.spice.note = Some((format!("{} runs…", self.spice.cn.corners.len()), false));
    }

    /// Starts the transient frequency response on a thread: one run a
    /// frequency with the sine injected at the loop break.
    fn start_fra(&mut self, ctx: &egui::Context) {
        let st = &self.spice;
        let parsed = (|| -> Result<_, String> {
            let n = |s: &str, what: &str| {
                spice::number(s.trim()).ok_or(format!("{what} {s:?} is not a number"))
            };
            let a = st.analysis()?;
            let o = st.options()?;
            let max_step = match a {
                Analysis::Tran { max_step, .. } => max_step,
                _ => 0.0,
            };
            Ok((
                o,
                spice_loop::log_freqs(
                    n(&st.lp.f1, "From")?,
                    n(&st.lp.f2, "To")?,
                    st.lp
                        .points
                        .trim()
                        .parse()
                        .map_err(|_| "Points must be a whole number")?,
                ),
                n(&st.lp.amp, "Sine")?,
                n(&st.lp.settle, "Settle")?,
                n(&st.lp.cycles, "Cycles")?,
                max_step,
            ))
        })();
        let (o, freqs, amp, settle, cycles, max_step) = match parsed {
            Ok(x) => x,
            Err(e) => {
                self.spice.note = Some((e, true));
                return;
            }
        };
        let Some(exe) = o.sim.find() else {
            self.spice.note = Some((o.sim.not_found().into(), true));
            return;
        };
        let sheets: Vec<trace_core::Sheet> =
            self.slots.iter().filter_map(|s| s.sheet.clone()).collect();
        let names: Vec<String> = self
            .slots
            .iter()
            .filter(|s| s.sheet.is_some())
            .map(|s| s.name.clone())
            .collect();
        let title = self
            .project
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Trace".into());
        let scope = self.scope;
        let dir = std::env::temp_dir().join(format!("trace_fra_{}", std::process::id()));
        let done = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        self.spice.fra_done = done.clone();
        self.spice.fra_total = freqs.len();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let refs: Vec<&trace_core::Sheet> = sheets.iter().collect();
            let nm: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
            let mut o = o;
            o.raw = Some(dir.join("out.raw"));
            let sim = o.sim;
            let r = spice_loop::fra(
                sim,
                &exe,
                &dir,
                &freqs,
                amp,
                settle,
                cycles,
                max_step,
                |inj, an| {
                    let o = spice::Options {
                        inject: inj.to_string(),
                        ..o.clone()
                    };
                    spice::deck_with(&title, &refs, Some(&nm), scope, an, &o)
                },
                |k, _| {
                    done.store(k, std::sync::atomic::Ordering::Relaxed);
                    ctx.request_repaint();
                    true
                },
            );
            let _ = std::fs::remove_dir_all(&dir);
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.spice.fra_running = Some(rx);
        self.spice.note = Some((
            format!("Frequency response in {}…", self.spice.sim.name()),
            false,
        ));
    }
}

/// A loop gain's Bode plot: magnitude (dB, left) above phase (degrees,
/// unwrapped) against a log frequency axis; 0 dB and -180° marked.
fn bode(ui: &mut egui::Ui, t: &[(f64, C)]) {
    if t.len() < 2 {
        return;
    }
    let size = egui::vec2(
        ui.available_width(),
        300.0_f32.min(ui.available_height().max(220.0)),
    );
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let xs: Vec<f64> = t.iter().map(|x| x.0.max(1e-30).log10()).collect();
    let mag: Vec<f64> = t.iter().map(|x| spice_loop::db(x.1)).collect();
    let ph = spice_loop::phases(t);
    let (x0, x1) = (xs[0], xs[xs.len() - 1]);
    let font = egui::FontId::proportional(11.0);
    let tc = ui.visuals().weak_text_color();
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let half = rect.height() / 2.0;
    let panels = [
        (
            egui::Rect::from_min_size(
                rect.min + egui::vec2(48.0, 6.0),
                egui::vec2(rect.width() - 56.0, half - 14.0),
            ),
            &mag,
            "dB",
            0.0,
            COLORS[0],
        ),
        (
            egui::Rect::from_min_size(
                rect.min + egui::vec2(48.0, half + 4.0),
                egui::vec2(rect.width() - 56.0, half - 24.0),
            ),
            &ph,
            "deg",
            -180.0,
            COLORS[1],
        ),
    ];
    for (inner, ys, unit, mark, color) in panels {
        let (mut lo, mut hi) = ys
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), &y| (a.min(y), b.max(y)));
        lo = lo.min(mark);
        hi = hi.max(mark);
        if hi - lo < 1e-6 {
            hi += 1.0;
            lo -= 1.0;
        }
        let pad = 0.05 * (hi - lo);
        let (lo, hi) = (lo - pad, hi + pad);
        let to = |x: f64, y: f64| {
            Pos2::new(
                inner.left() + ((x - x0) / (x1 - x0).max(1e-30)) as f32 * inner.width(),
                inner.bottom() - ((y - lo) / (hi - lo)) as f32 * inner.height(),
            )
        };
        for k in 0..=3 {
            let y = lo + (hi - lo) * k as f64 / 3.0;
            let a = to(x0, y);
            p.line_segment([a, Pos2::new(inner.right(), a.y)], grid);
            p.text(
                Pos2::new(rect.left() + 4.0, a.y),
                egui::Align2::LEFT_CENTER,
                format!("{y:.0}"),
                font.clone(),
                tc,
            );
        }
        // Decades.
        let mut d = x0.ceil();
        while d <= x1 {
            let a = to(d, lo);
            p.line_segment([Pos2::new(a.x, inner.top()), a], grid);
            d += 1.0;
        }
        let m = to(x0, mark);
        p.line_segment(
            [m, Pos2::new(inner.right(), m.y)],
            Stroke::new(1.0_f32, Color32::from_rgb(200, 90, 90)),
        );
        p.text(
            inner.right_top(),
            egui::Align2::RIGHT_TOP,
            unit,
            font.clone(),
            tc,
        );
        let pts: Vec<Pos2> = xs.iter().zip(ys.iter()).map(|(&x, &y)| to(x, y)).collect();
        p.add(egui::Shape::line(pts.clone(), Stroke::new(1.8_f32, color)));
        if t.len() < 40 {
            for q in pts {
                p.circle_filled(q, 2.5, color);
            }
        }
    }
    let mut d = x0.ceil();
    while d <= x1 {
        let x =
            rect.left() + 48.0 + ((d - x0) / (x1 - x0).max(1e-30)) as f32 * (rect.width() - 56.0);
        p.text(
            Pos2::new(x, rect.bottom() - 4.0),
            egui::Align2::CENTER_BOTTOM,
            spice_meas::eng(10f64.powf(d), "Hz"),
            font.clone(),
            tc,
        );
        d += 1.0;
    }
}

/// The shown vectors against the first (time, or frequency on a log axis
/// with values in dB).
fn plot(ui: &mut egui::Ui, r: &Results, shown: &[bool]) {
    let size = egui::vec2(ui.available_width(), ui.available_height().max(200.0));
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let ac = r.complex;
    let xs: Vec<f64> = r.values[0]
        .iter()
        .map(|c| if ac { c[0].max(1e-30).log10() } else { c[0] })
        .collect();
    let y_of = |c: [f64; 2]| {
        if ac {
            20.0 * c[0].hypot(c[1]).max(1e-30).log10()
        } else {
            c[0]
        }
    };
    let pick: Vec<usize> = (1..r.names.len())
        .filter(|&i| shown.get(i) == Some(&true))
        .collect();
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for &i in &pick {
        for &c in &r.values[i] {
            let y = y_of(c);
            if y.is_finite() {
                lo = lo.min(y);
                hi = hi.max(y);
            }
        }
    }
    if pick.is_empty() || xs.len() < 2 || lo > hi {
        return;
    }
    if hi - lo < 1e-9 {
        lo -= 1.0;
        hi += 1.0;
    }
    let pad = 0.05 * (hi - lo);
    let (lo, hi) = (lo - pad, hi + pad);
    let (x0, x1) = (xs[0], *xs.last().unwrap_or(&1.0));
    let m = 44.0;
    let inner = egui::Rect::from_min_max(
        rect.min + egui::vec2(m, 8.0),
        rect.max - egui::vec2(8.0, 22.0),
    );
    let to = |x: f64, y: f64| {
        Pos2::new(
            inner.left() + ((x - x0) / (x1 - x0).max(1e-30)) as f32 * inner.width(),
            inner.bottom() - ((y - lo) / (hi - lo)) as f32 * inner.height(),
        )
    };
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let font = egui::FontId::proportional(11.0);
    let tc = ui.visuals().weak_text_color();
    for k in 0..=4 {
        let y = lo + (hi - lo) * k as f64 / 4.0;
        let a = to(x0, y);
        p.line_segment([a, Pos2::new(inner.right(), a.y)], grid);
        p.text(
            Pos2::new(rect.left() + 4.0, a.y),
            egui::Align2::LEFT_CENTER,
            format!("{y:.3}"),
            font.clone(),
            tc,
        );
    }
    for k in 0..=4 {
        let x = x0 + (x1 - x0) * k as f64 / 4.0;
        let a = to(x, lo);
        p.line_segment([Pos2::new(a.x, inner.top()), a], grid);
        let v = if ac { 10f64.powf(x) } else { x };
        p.text(
            Pos2::new(a.x, rect.bottom() - 4.0),
            egui::Align2::CENTER_BOTTOM,
            format!("{v:.3e}"),
            font.clone(),
            tc,
        );
    }
    let unit = if ac { "dB vs Hz" } else { &r.names[0] };
    p.text(inner.right_top(), egui::Align2::RIGHT_TOP, unit, font, tc);
    // Long transients: at most a few points a pixel column.
    let stride = (xs.len() / (4 * inner.width().max(1.0) as usize)).max(1);
    for (k, &i) in pick.iter().enumerate() {
        let mut pts: Vec<Pos2> = Vec::new();
        if stride == 1 {
            pts = xs
                .iter()
                .zip(&r.values[i])
                .map(|(&x, &c)| to(x, y_of(c)))
                .collect();
        } else {
            // Each run of `stride` points as its min and max, so ripple
            // still shows.
            for (cx, cv) in xs.chunks(stride).zip(r.values[i].chunks(stride)) {
                let (mut a, mut b) = (0, 0);
                for j in 0..cv.len() {
                    if y_of(cv[j]) < y_of(cv[a]) {
                        a = j;
                    }
                    if y_of(cv[j]) > y_of(cv[b]) {
                        b = j;
                    }
                }
                let (a, b) = if a <= b { (a, b) } else { (b, a) };
                pts.push(to(cx[a], y_of(cv[a])));
                pts.push(to(cx[b], y_of(cv[b])));
            }
        }
        p.add(egui::Shape::line(
            pts,
            Stroke::new(1.6_f32, COLORS[k % COLORS.len()]),
        ));
    }
}
