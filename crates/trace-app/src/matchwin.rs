//! The window of matching networks (`trace_core::matching`): what a source
//! and a load are, the networks that join them over a band, each with its
//! way over the Smith chart, its response and sliders to tune it by hand.

use crate::antwin::card;
use eframe::egui::{self, Color32, Pos2, Stroke};
use std::sync::mpsc;
use trace_core::islands::{Islands, Tuned};
use trace_core::matching::{self, Ask, End, Made, Style};
use trace_core::smith;

pub const COLORS: [Color32; 6] = [
    Color32::from_rgb(60, 140, 230),
    Color32::from_rgb(235, 110, 50),
    Color32::from_rgb(70, 175, 110),
    Color32::from_rgb(170, 110, 215),
    Color32::from_rgb(210, 165, 40),
    Color32::from_rgb(60, 180, 190),
];

type Sizes = Vec<(String, String)>;

pub struct MatchWindow {
    pub open: bool,
    ask: Ask,
    /// How each end is typed; a file stays as it was read.
    load: String,
    source: String,
    off: f64,
    list: Vec<Made>,
    pick: usize,
    /// The one picked, as tuned by hand, and each slider's middle.
    now: Option<Made>,
    middle: Vec<[f64; 2]>,
    yields: Option<(Made, f64, [f64; 2])>,
    sizes: Option<(Made, Sizes)>,
    sizing: Option<(Made, mpsc::Receiver<Sizes>)>,
    job: Option<mpsc::Receiver<Result<Vec<Made>, String>>>,
    note: Option<String>,
    /// An ADS file on its way: what became of it.
    writing: Option<std::sync::mpsc::Receiver<String>>,
    go: bool,
    isl: Isl,
}

/// Loose copper beside the network's longest line.
#[derive(Default)]
struct Isl {
    on: bool,
    /// The sizes asked for; none yet: those that suit the line.
    ask: Option<Islands>,
    /// The load as it turned out, typed; empty: as designed for.
    load: String,
    now: Option<Result<Tuned, String>>,
    /// For which network that is, and which one is on its way.
    of: Option<(Made, usize, Option<Islands>)>,
    /// Beside this part; none: the longest line.
    part: Option<usize>,
    job: Option<mpsc::Receiver<Result<Tuned, String>>>,
    /// Join the best ones as soon as they are there. (For screenshots.)
    best: bool,
}

impl Default for MatchWindow {
    fn default() -> Self {
        MatchWindow {
            open: false,
            ask: Ask::default(),
            load: "25-j30".into(),
            source: "50".into(),
            off: 5.0,
            list: Vec::new(),
            pick: 0,
            now: None,
            middle: Vec::new(),
            yields: None,
            sizes: None,
            sizing: None,
            job: None,
            note: None,
            writing: None,
            go: false,
            isl: Isl::default(),
        }
    }
}

impl MatchWindow {
    /// `[LOAD[:STYLE[:LO/HI]]]`: designed at once. (For screenshots.)
    pub fn open_spec(&mut self, spec: &str) {
        self.open = true;
        let mut s = spec.split('/').collect::<Vec<_>>().into_iter();
        if let Some(l) = s.next().filter(|l| !l.is_empty()) {
            self.load = l.into();
        }
        if let Some(k) = s.next() {
            if let Some(v) = Style::ALL.iter().find(|v| v.0 == k) {
                self.ask.style = v.1;
            }
        }
        if let Some(v) = s.next().and_then(|v| v.parse().ok()) {
            self.ask.lo = v;
        }
        if let Some(v) = s.next().and_then(|v| v.parse().ok()) {
            self.ask.hi = v;
        }
        // `/islands[/LOAD[/LEAST Ω]]` after the band: with them, joined for that load.
        if s.next() == Some("islands") {
            (self.isl.on, self.isl.best) = (true, true);
            self.isl.load = s.next().unwrap_or("").into();
            if let Some(z) = s.next().and_then(|v| v.parse().ok()) {
                self.ask.z[0] = z;
            }
        }
        self.go = true;
    }

    fn take(&mut self, k: usize) {
        self.pick = k;
        self.now = self.list.get(k).cloned();
        self.middle = (self.now.iter().flat_map(|m| &m.parts))
            .map(|p| [p.v, p.z])
            .collect();
    }

    fn design(&mut self, ctx: &egui::Context) {
        self.note = None;
        for (t, e, what) in [
            (&self.load, &mut self.ask.load, "Load"),
            (&self.source, &mut self.ask.source, "Source"),
        ] {
            if matches!(e, End::Table(n, _) if n == t) {
                continue;
            }
            match End::parse(t) {
                Ok(v) => *e = v,
                Err(m) => {
                    self.note = Some(format!("{what}: {m}"));
                    return;
                }
            }
        }
        let (a, c) = (self.ask.clone(), ctx.clone());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(matching::design(&a));
            c.request_repaint();
        });
        self.job = Some(rx);
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        if let Some(t) = self.writing.as_ref().and_then(|w| w.try_recv().ok()) {
            (self.note, self.writing) = (Some(t), None);
        }
        if std::mem::take(&mut self.go) {
            self.design(ctx);
        }
        if let Some(r) = self.job.as_ref().and_then(|j| match j.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err("The work stopped unexpectedly.".into())),
        }) {
            self.job = None;
            match r {
                Ok(l) => {
                    self.list = l;
                    self.take(0);
                }
                Err(e) => self.note = Some(e),
            }
        }
        let mut open = self.open;
        egui::Window::new("Impedance matching")
            .open(&mut open)
            .default_size([1080.0, 760.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(300.0);
                                self.asked(ui);
                            });
                            ui.vertical(|ui| self.answer(ui, ctx));
                        });
                    });
            });
        self.open = open;
    }

    fn asked(&mut self, ui: &mut egui::Ui) {
        let mut note = None;
        card(ui, "From and to", |ui| {
            for (name, t, e, hint) in [
                ("Load", &mut self.load, &mut self.ask.load, "What to match: 25-j30 (Ω), series:R,L,C or parallel:R,L,C (Ω, nH, pF; 0 for none), or a file's port"),
                ("Source", &mut self.source, &mut self.ask.source, "What drives it, given in the same ways. It is matched to its conjugate, so all its power goes over"),
            ] {
                ui.horizontal(|ui| {
                    ui.add_sized([48.0, 18.0], egui::Label::new(name));
                    ui.add(egui::TextEdit::singleline(t).desired_width(150.0))
                        .on_hover_text(hint);
                    if ui.button("File…").on_hover_text("A port of a Touchstone file, such as a measured antenna").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Touchstone", &["s1p", "s2p", "s3p", "s4p", "s6p", "s8p"])
                            .pick_file()
                        {
                            let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                            match trace_core::touchstone::read(&p).and_then(|f| End::from_network(&f, 1, &n)) {
                                Ok(v) => (*t, *e) = (n, v),
                                Err(m) => note = Some(m),
                            }
                        }
                    }
                });
            }
        });
        if note.is_some() {
            self.note = note;
        }
        let a = &mut self.ask;
        card(ui, "Network", |ui| {
            for (_, s, n) in Style::ALL {
                ui.radio_value(&mut a.style, s, n);
            }
            egui::Grid::new("mat-ask").num_columns(2).show(ui, |ui| {
                let drag = |ui: &mut egui::Ui, n: &str, v: &mut f64, lo: f64, hi: f64, d: usize| {
                    ui.label(n);
                    let by = 0.002 * v.abs().max(1.0);
                    ui.add(
                        egui::DragValue::new(v)
                            .range(lo..=hi)
                            .speed(by)
                            .fixed_decimals(d),
                    );
                    ui.end_row();
                };
                drag(ui, "From (GHz)", &mut a.lo, 0.0001, 200.0, 3);
                drag(ui, "To (GHz)", &mut a.hi, 0.0001, 200.0, 3);
                drag(ui, "Reflection wanted (dB down)", &mut a.goal, 3.0, 60.0, 1);
                ui.label("Parts at most");
                ui.add(egui::DragValue::new(&mut a.most).range(1..=6).speed(0.03));
                ui.end_row();
            });
        });
        if a.style != Style::Lines {
            card(ui, "Parts", |ui| {
                egui::Grid::new("mat-parts").num_columns(3).show(ui, |ui| {
                    let two = |ui: &mut egui::Ui, n: &str, v: &mut [f64; 2]| {
                        ui.label(n);
                        for v in v {
                            let by = 0.01 * v.abs();
                            ui.add(
                                egui::DragValue::new(v)
                                    .range(0.01..=1e6)
                                    .speed(by)
                                    .max_decimals(2),
                            );
                        }
                        ui.end_row();
                    };
                    two(ui, "Inductors (nH)", &mut a.l);
                    two(ui, "Capacitors (pF)", &mut a.c);
                    let mut q = [a.ql, a.qc];
                    two(ui, "Quality, L and C", &mut q);
                    [a.ql, a.qc] = q;
                });
                ui.checkbox(&mut a.e24, "Only values that are sold (E24)");
            });
        }
        if a.style != Style::Lumped {
            card(ui, "Lines", |ui| {
                egui::Grid::new("mat-lines").num_columns(3).show(ui, |ui| {
                    ui.label("Impedance (Ω)");
                    for v in &mut a.z {
                        ui.add(egui::DragValue::new(v).range(5.0..=300.0).max_decimals(1));
                    }
                    ui.end_row();
                    let s = &mut a.sub;
                    for (n, v, d) in [
                        ("Permittivity", &mut s.er, 2),
                        ("Loss tangent", &mut s.tand, 4),
                        ("Laminate (mm)", &mut s.h, 3),
                        ("Copper (mm)", &mut s.t, 3),
                    ] {
                        ui.label(n);
                        ui.add(
                            egui::DragValue::new(v)
                                .range(0.0..=50.0)
                                .speed(0.001)
                                .fixed_decimals(d),
                        );
                        ui.end_row();
                    }
                });
                ui.checkbox(&mut a.sub.strip, "Between two planes");
            });
        }
        ui.add_space(6.0);
        if self.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Trying every network");
            });
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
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
        let Some(mut m) = self.now.clone() else {
            ui.add_space(120.0);
            ui.vertical_centered(|ui| {
                let t = egui::RichText::new("Say what to match and press Design.");
                ui.label(t.weak().size(16.0));
            });
            return;
        };
        let limit = m.ask.limit();
        if limit > -m.ask.goal {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!("⚠ This load's Q is about {:.1}: no network at all keeps the reflection below about {limit:.1} dB over this band.", m.ask.load_q()),
            );
        }
        let mut pick = None;
        card(ui, "Networks", |ui| {
            egui::ScrollArea::vertical()
                .id_salt("mat-list")
                .max_height(150.0)
                .show(ui, |ui| {
                    egui::Grid::new("mat-list-grid")
                        .num_columns(4)
                        .striped(true)
                        .show(ui, |ui| {
                            for h in ["Source to load", "Reflects", "Through", ""] {
                                ui.label(egui::RichText::new(h).weak());
                            }
                            ui.end_row();
                            for (i, m) in self.list.iter().enumerate() {
                                let [b, g] = m.worst();
                                if ui.selectable_label(i == self.pick, m.name()).clicked() {
                                    pick = Some(i);
                                }
                                ui.label(format!("{b:.1} dB"));
                                ui.label(format!("{g:.2} dB"));
                                ui.label(if b <= -m.ask.goal { "✔" } else { "" });
                                ui.end_row();
                            }
                        });
                });
        });
        ui.horizontal_top(|ui| {
            let half = (ui.available_width() / 2.0 - 12.0).max(300.0);
            ui.vertical(|ui| {
                ui.set_width(half);
                card(ui, "Way over the Smith chart", |ui| chart(ui, &m));
            });
            ui.vertical(|ui| {
                card(ui, "Response", |ui| plot(ui, &m));
                card(ui, "Tune", |ui| self.tune(ui, &mut m));
            });
        });
        self.now = Some(m.clone());
        if let Some(k) = pick {
            self.take(k);
            return;
        }
        self.spread(ui, &m);
        self.copper(ui, ctx, &m);
        self.islands(ui, ctx, &m);
        ui.horizontal(|ui| {
            use crate::dividerwin::{file, put};
            if ui
                .button("Touchstone…")
                .on_hover_text("The network alone, port 1 to the source, port 2 to the load")
                .clicked()
            {
                if let Some(p) = file("Touchstone", "s2p", "matching.s2p") {
                    self.note = Some(put(&p, &m.touchstone(50.0)));
                }
            }
            if ui
                .button("Keysight ADS…")
                .on_hover_text("A .bat: a double click on a PC with ADS simulates this, says how it compares with Trace, and draws the schematic")
                .clicked()
            {
                if let Some(p) = file("ADS starter", "bat", "matching.bat") {
                    let (q, c) = (m.clone(), ctx.clone());
                    let (tx, rx) = std::sync::mpsc::channel();
                    std::thread::spawn(move || {
                        let name = p.file_stem().unwrap_or_default().to_string_lossy();
                        let _ = tx.send(put(&p, &trace_core::ads::matching(&q, &name, 50.0)));
                        c.request_repaint();
                    });
                    self.writing = Some(rx);
                }
            }
        });
    }

    fn tune(&mut self, ui: &mut egui::Ui, m: &mut Made) {
        egui::Grid::new("mat-tune").num_columns(3).show(ui, |ui| {
            for (i, p) in m.parts.iter_mut().enumerate().rev() {
                let Some(mid) = self.middle.get(i).copied() else {
                    continue;
                };
                let one = |ui: &mut egui::Ui, n: &str, v: &mut f64, mid: f64, unit: &str| {
                    ui.colored_label(COLORS[i % COLORS.len()], n);
                    ui.add(
                        egui::Slider::new(v, mid / 2.0..=mid * 2.0)
                            .logarithmic(true)
                            .show_value(false),
                    );
                    ui.label(format!("{} {unit}", matching::said(*v)));
                    ui.end_row();
                };
                one(ui, p.kind.label(), &mut p.v, mid[0], p.kind.unit());
                if !p.kind.lumped() {
                    one(ui, "", &mut p.z, mid[1], "Ω");
                }
            }
        });
        ui.horizontal(|ui| {
            if ui
                .button("Tune by itself")
                .on_hover_text("From where the sliders are")
                .clicked()
            {
                *m = m.tuned(17, 25);
            }
            if ui.button("As designed").clicked() {
                if let Some(d) = self.list.get(self.pick) {
                    *m = d.clone();
                }
            }
        });
    }

    /// Loose copper beside the longest line, joined by a click.
    fn islands(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, m: &Made) {
        let Some(place) = Tuned::place(m).filter(|_| !m.ask.sub.strip) else {
            return;
        };
        let isl = &mut self.isl;
        let is_line = |i: &usize| (m.parts.get(*i)).is_some_and(|p| p.kind == matching::Kind::Line);
        let part = isl.part.filter(is_line).unwrap_or(place);
        let note = &mut self.note;
        card(ui, "Tuning islands", |ui| {
            ui.checkbox(&mut isl.on, "Loose copper beside a line")
                .on_hover_text(
                    "Small pads to solder onto the line on the bench: each one joined is a \
                     little capacitor there. For a transistor that is not quite what its data \
                     sheet says",
                );
            if !isl.on {
                return;
            }
            if let Some(r) = isl.job.as_ref().and_then(|j| j.try_recv().ok()) {
                // (What was joined stays so where it still fits.)
                let old = match isl.now.take() {
                    Some(Ok(t)) => t.islands.joined,
                    _ => Vec::new(),
                };
                let mut r = r;
                if let Ok(t) = &mut r {
                    if old.len() == t.islands.cols && old.iter().all(|j| *j <= t.islands.rows) {
                        t.islands.joined = old;
                    }
                    if isl.ask.is_none() {
                        isl.ask = Some(t.open().islands);
                        if let Some(o) = &mut isl.of {
                            o.2.clone_from(&isl.ask);
                        }
                    }
                }
                (isl.now, isl.job) = (Some(r), None);
            }
            let lines: Vec<usize> = (0..m.parts.len()).rev().filter(is_line).collect();
            if lines.len() > 1 {
                ui.horizontal(|ui| {
                    ui.label("Beside");
                    for i in lines {
                        let p = &m.parts[i];
                        let t = format!("{:.0} Ω, {:.0}°", p.z, p.v);
                        if ui.selectable_label(i == part, t).clicked() && i != part {
                            // (Sizes that suit that one.)
                            (isl.part, isl.ask, isl.now) = (Some(i), None, None);
                        }
                    }
                });
            }
            let want = (m.clone(), part, isl.ask.clone());
            let idle = isl.job.is_none() && !ctx.input(|i| i.pointer.any_down());
            if idle && isl.of.as_ref() != Some(&want) {
                let (tx, rx) = mpsc::channel();
                let (q, c) = (want.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let suit = || {
                        let [w, l] = (q.0.copper(&q.0.parts[part]))
                            .ok_or("This laminate gives no such line.")?;
                        Ok(Islands::suiting(w, l))
                    };
                    let i = q.2.map_or_else(suit, Ok);
                    let _ = tx.send(i.and_then(|i| Tuned::new(&q.0, part, i)));
                    c.request_repaint();
                });
                (isl.of, isl.job) = (Some(want), Some(rx));
            }
            if let Some(a) = &mut isl.ask {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Along the line");
                    ui.add(egui::DragValue::new(&mut a.cols).range(1..=12));
                    ui.label("rows");
                    ui.add(egui::DragValue::new(&mut a.rows).range(1..=6));
                    ui.checkbox(&mut a.both, "on both sides");
                    for (n, v, lo) in [
                        ("long", &mut a.long, 0.2),
                        ("wide", &mut a.wide, 0.2),
                        ("gap", &mut a.gap, 0.05),
                    ] {
                        ui.label(n);
                        ui.add(
                            egui::DragValue::new(v)
                                .range(lo..=10.0)
                                .speed(0.01)
                                .suffix(" mm"),
                        );
                    }
                    a.joined = vec![0; a.cols];
                });
                ui.horizontal(|ui| {
                    ui.label("The load turned out as").on_hover_text(
                        "As measured, or as you fear it: 5-j1. Empty: the one designed for",
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut isl.load)
                            .desired_width(110.0)
                            .hint_text("as designed"),
                    );
                });
            }
            let t = match &mut isl.now {
                Some(Ok(t)) => t,
                Some(Err(e)) => {
                    ui.colored_label(ui.visuals().warn_fg_color, e.as_str());
                    return;
                }
                None => {
                    ui.label(egui::RichText::new("Solving the copper…").weak());
                    return;
                }
            };
            t.load = t.made.ask.load.clone();
            if !isl.load.trim().is_empty() {
                match End::parse(&isl.load) {
                    Ok(e) => t.load = e,
                    Err(e) => {
                        ui.colored_label(ui.visuals().warn_fg_color, e);
                    }
                }
            }
            if std::mem::take(&mut isl.best) {
                *t = t.best();
            }
            ui.label(
                egui::RichText::new(
                    "Click an island to solder it, with those between it and the line; again \
                     to take it off. Load on the left.",
                )
                .weak(),
            );
            draw_islands(ui, t);
            let open = t.open();
            egui::Grid::new("mat-isl").num_columns(2).show(ui, |ui| {
                for (k, (n, v)) in [
                    ("No islands", t.worst(false)),
                    ("All of them loose", open.worst(true)),
                    ("Soldered as drawn", t.worst(true)),
                ]
                .into_iter()
                .enumerate()
                {
                    ui.colored_label(ISLAND_COLORS[k], n);
                    ui.strong(format!("reflects {v:.1} dB at worst"));
                    ui.end_row();
                }
            });
            island_plot(ui, t);
            ui.horizontal(|ui| {
                if ui
                    .button("Which to solder")
                    .on_hover_text("Tries them all for the least reflection over the band")
                    .clicked()
                {
                    *t = t.best();
                }
                if ui.button("None").clicked() {
                    *t = t.open();
                }
                if ui
                    .button("HFSS script…")
                    .on_hover_text("That line alone with its islands as drawn")
                    .clicked()
                {
                    if let Some(p) = crate::dividerwin::file("HFSS script", "py", "islands.py") {
                        *note = Some(match t.script("islands") {
                            Ok(s) => crate::dividerwin::put(&p, &s),
                            Err(e) => e,
                        });
                    }
                }
            });
            ui.label(
                egui::RichText::new(
                    "A circuit fitted to the 3D solver: within about 1 dB and 4° of it up to \
                     6 GHz.",
                )
                .weak(),
            );
        });
    }

    fn spread(&mut self, ui: &mut egui::Ui, m: &Made) {
        card(ui, "When the values are off", |ui| {
            ui.horizontal(|ui| {
                ui.label("Every value off by up to");
                ui.add(
                    egui::DragValue::new(&mut self.off)
                        .range(0.1..=50.0)
                        .speed(0.1)
                        .suffix(" %"),
                );
                let fresh = (self.yields.as_ref()).is_some_and(|y| y.0 == *m && y.1 == self.off);
                if !fresh {
                    self.yields = Some((m.clone(), self.off, m.yields(self.off / 100.0)));
                }
                if let Some((.., [y, nine])) = &self.yields {
                    ui.label(format!("{y:.0} of 100 keep {:.0} dB; nine in ten stay below {nine:.1} dB (1000 tried).", m.ask.goal));
                }
            });
        });
    }

    /// What the lines are in copper, found aside: it takes a second.
    fn copper(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, m: &Made) {
        if m.parts.iter().all(|p| p.kind.lumped()) {
            return;
        }
        if let Some((of, rx)) = &self.sizing {
            match rx.try_recv() {
                Ok(s) => (self.sizes, self.sizing) = (Some((of.clone(), s)), None),
                Err(mpsc::TryRecvError::Disconnected) => self.sizing = None,
                Err(_) => {}
            }
        }
        let fresh = self.sizes.as_ref().is_some_and(|s| s.0 == *m);
        if !fresh && self.sizing.is_none() && !ctx.input(|i| i.pointer.any_down()) {
            let (tx, rx) = mpsc::channel();
            let (q, c) = (m.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(q.sizes());
                c.request_repaint();
            });
            self.sizing = Some((m.clone(), rx));
        }
        card(ui, "Copper, from the source to the load", |ui| {
            let Some((_, s)) = self.sizes.as_ref().filter(|_| fresh) else {
                ui.label(egui::RichText::new("Finding the widths…").weak());
                return;
            };
            egui::Grid::new("mat-sizes")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for (k, v) in s {
                        ui.label(k);
                        ui.label(egui::RichText::new(v).monospace());
                        ui.end_row();
                    }
                });
        });
    }
}

const ISLAND_COLORS: [Color32; 3] = [
    Color32::from_rgb(150, 150, 150),
    Color32::from_rgb(60, 140, 230),
    Color32::from_rgb(235, 110, 50),
];

/// The line and its islands to scale, to click.
fn draw_islands(ui: &mut egui::Ui, t: &mut Tuned) {
    let [w, l] = t.line;
    let i = &mut t.islands;
    let out = i.reach(i.rows);
    let tall = w + 2.0 * out + 1.0;
    let wide = ui.available_width().clamp(260.0, 760.0);
    let k = (f64::from(wide) / (l + 2.0)).min(240.0 / tall);
    let (rect, at) =
        ui.allocate_exact_size(egui::vec2(wide, (tall * k) as f32), egui::Sense::click());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, Color32::from_rgb(35, 70, 55));
    let left = f64::from(rect.center().x) - l * k / 2.0;
    let mid = f64::from(rect.center().y);
    let bar = |a: [f64; 2], b: [f64; 2]| {
        egui::Rect::from_two_pos(
            egui::pos2((left + a[0] * k) as f32, (mid + a[1] * k) as f32),
            egui::pos2((left + b[0] * k) as f32, (mid + b[1] * k) as f32),
        )
    };
    let copper = Color32::from_rgb(215, 175, 75);
    let solder = Color32::from_rgb(205, 210, 215);
    p.rect_filled(bar([-1.0, -w / 2.0], [l + 1.0, w / 2.0]), 0.0, copper);
    let mut hit = None;
    for c in 0..i.cols {
        let x = t.from + c as f64 * (i.long + i.gap);
        for side in [1.0, -1.0].into_iter().take(if i.both { 2 } else { 1 }) {
            for r in 0..i.rows {
                let y = |d: f64| side * (w / 2.0 + d);
                let b = bar([x, y(i.reach(r) + i.gap)], [x + i.long, y(i.reach(r + 1))]);
                if r < i.joined[c] {
                    // (The solder over the gap, a little onto both.)
                    let (a, z) = (y(i.reach(r) - 0.1), y(i.reach(r) + i.gap + 0.1));
                    p.rect_filled(b, 1.0, copper);
                    p.rect_filled(bar([x, a], [x + i.long, z]), 1.0, solder);
                } else {
                    p.rect_filled(b, 1.0, copper.gamma_multiply(0.75));
                }
                if at.hover_pos().is_some_and(|q| b.contains(q)) {
                    p.rect_stroke(b, 1.0, Stroke::new(1.5_f32, Color32::WHITE));
                    hit = Some((c, r));
                }
            }
        }
    }
    if let (true, Some((c, r))) = (at.clicked(), hit) {
        i.joined[c] = if i.joined[c] > r { r } else { r + 1 };
    }
}

/// What comes back without islands, with loose ones, with some joined.
fn island_plot(ui: &mut egui::Ui, t: &Tuned) {
    let s = t.swept();
    let f: Vec<f64> = s.iter().map(|v| v[0]).collect();
    let of = |k: usize| s.iter().map(|v| v[k].max(-40.0)).collect::<Vec<f64>>();
    crate::pullwin::curves(
        ui,
        "GHz",
        &f,
        &[
            ("No islands, dB", ISLAND_COLORS[0], of(1)),
            ("All loose", ISLAND_COLORS[1], of(2)),
            ("Soldered as drawn", ISLAND_COLORS[2], of(3)),
        ],
    );
}

/// An empty Smith chart: to paint on, its middle and radius.
pub fn smith_paper(ui: &mut egui::Ui) -> (egui::Painter, Pos2, f32) {
    let side = ui.available_width().clamp(260.0, 520.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let (c, r) = (rect.center(), side * 0.46);
    let to = |g: [f64; 2]| Pos2::new(c.x + g[0] as f32 * r, c.y - g[1] as f32 * r);
    let weak = ui.visuals().weak_text_color();
    let grid = ui.visuals().widgets.noninteractive.bg_stroke.color;
    p.circle_stroke(c, r, Stroke::new(1.2_f32, weak));
    for (_, l) in smith::grid() {
        let pts = l.iter().map(|g| to(*g)).collect();
        p.add(egui::Shape::line(pts, Stroke::new(0.7_f32, grid)));
    }
    let small = egui::FontId::proportional(9.0);
    for (g, t) in smith::labels() {
        p.text(to(g), egui::Align2::CENTER_BOTTOM, t, small.clone(), weak);
    }
    (p, c, r)
}

fn chart(ui: &mut egui::Ui, m: &Made) {
    let (p, c, r) = smith_paper(ui);
    let to = |g: [f64; 2]| Pos2::new(c.x + g[0] as f32 * r, c.y - g[1] as f32 * r);
    let weak = ui.visuals().weak_text_color();
    // About a real source, so its middle is the goal.
    let mid = m.ask.mid();
    let zs = m.ask.source.z(mid);
    let z0 = if zs.im.abs() < 1e-9 { zs.re } else { 50.0 };
    let round = |z: [f64; 2]| {
        let (n, d) = ([z[0] - z0, z[1]], [z[0] + z0, z[1]]);
        let q = d[0] * d[0] + d[1] * d[1];
        [
            (n[0] * d[0] + n[1] * d[1]) / q,
            (n[1] * d[0] - n[0] * d[1]) / q,
        ]
    };
    // Over the band: the load, and what the source sees of it.
    let strong = ui.visuals().strong_text_color();
    let over = |f: &dyn Fn(f64) -> [f64; 2]| -> Vec<Pos2> {
        (0..=60)
            .map(|i| to(f(m.ask.lo + (m.ask.hi - m.ask.lo) * f64::from(i) / 60.0)))
            .collect()
    };
    let load = over(&|f| {
        let z = m.ask.load.z(f);
        round([z.re, z.im])
    });
    let seen = over(&|f| {
        let z = m.at(f).z;
        round([z.re, z.im])
    });
    p.add(egui::Shape::line(load, Stroke::new(2.0_f32, weak)));
    for (i, way) in m.path(mid, z0).into_iter().enumerate() {
        let col = COLORS[i % COLORS.len()];
        let pts: Vec<Pos2> = way.into_iter().map(to).collect();
        if let Some(e) = pts.last() {
            p.circle_filled(*e, 3.0, col);
        }
        p.add(egui::Shape::line(pts, Stroke::new(2.2_f32, col)));
    }
    p.add(egui::Shape::line(seen, Stroke::new(3.0_f32, strong)));
    let z = m.ask.load.z(mid);
    p.circle_filled(to(round([z.re, z.im])), 4.0, weak);
    let goal = to(round([zs.re, -zs.im]));
    p.circle_stroke(goal, 6.0, Stroke::new(1.5_f32, strong));
    ui.label(egui::RichText::new(format!("About {z0:.0} Ω at {mid:.3} GHz: a colour for each part, the load grey. The heavy line is what the source sees over the band; the ring is where it should be.")).weak());
}

fn plot(ui: &mut egui::Ui, m: &Made) {
    let s = m.swept();
    let (Some(a), Some(b)) = (s.first(), s.last()) else {
        return;
    };
    let (fa, fb) = (a.f, b.f.max(a.f + 1e-9));
    let low = -(m.ask.goal + 20.0).max(40.0);
    let w = ui.available_width().clamp(260.0, 700.0);
    let (rect, at) = ui.allocate_exact_size(egui::vec2(w, 210.0), egui::Sense::hover());
    let r = egui::Rect::from_min_max(
        rect.min + egui::vec2(30.0, 8.0),
        rect.max - egui::vec2(10.0, 34.0),
    );
    let p = ui.painter_at(rect);
    let x = |q: f64| r.left() + r.width() * ((q - fa) / (fb - fa)) as f32;
    let y = |d: f64| r.top() + r.height() * (d.clamp(low, 0.0) / low) as f32;
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let weak = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(11.0);
    let band = egui::Rect::from_min_max(
        egui::pos2(x(m.ask.lo), r.top()),
        egui::pos2(x(m.ask.hi).max(x(m.ask.lo) + 1.0), r.bottom()),
    );
    p.rect_filled(band, 0.0, COLORS[0].gamma_multiply(0.1));
    let mut d = 0.0;
    while d >= low {
        p.line_segment(
            [egui::pos2(r.left(), y(d)), egui::pos2(r.right(), y(d))],
            grid,
        );
        let c = egui::pos2(r.left() - 4.0, y(d));
        p.text(
            c,
            egui::Align2::RIGHT_CENTER,
            format!("{d}"),
            font.clone(),
            weak,
        );
        d -= 10.0;
    }
    p.add(egui::Shape::dashed_line(
        &[
            egui::pos2(band.left(), y(-m.ask.goal)),
            egui::pos2(band.right(), y(-m.ask.goal)),
        ],
        Stroke::new(1.2_f32, weak),
        5.0,
        4.0,
    ));
    for (q, al) in [
        (fa, egui::Align2::LEFT_TOP),
        (m.ask.mid(), egui::Align2::CENTER_TOP),
        (fb, egui::Align2::RIGHT_TOP),
    ] {
        let c = egui::pos2(x(q), r.bottom() + 2.0);
        p.text(c, al, format!("{q:.3} GHz"), font.clone(), weak);
    }
    let mut key = egui::pos2(r.left(), rect.bottom() - 1.0);
    type Curve = (&'static str, Color32, fn(&matching::At) -> f64);
    let of: [Curve; 2] = [
        ("Reflected, dB", COLORS[1], |a| a.back),
        ("Through, dB", COLORS[0], |a| a.gain),
    ];
    for (n, c, g) in of {
        let pts = s.iter().map(|a| egui::pos2(x(a.f), y(g(a)))).collect();
        p.add(egui::Shape::line(pts, Stroke::new(1.9_f32, c)));
        let big = egui::FontId::proportional(12.0);
        key.x = p.text(key, egui::Align2::LEFT_BOTTOM, n, big, c).right() + 12.0;
    }
    if let Some(q) = at.hover_pos().filter(|q| r.contains(*q)) {
        let g = fa + (fb - fa) * f64::from((q.x - r.left()) / r.width());
        let a = m.at(g);
        p.line_segment(
            [egui::pos2(q.x, r.top()), egui::pos2(q.x, r.bottom())],
            Stroke::new(1.0_f32, weak),
        );
        at.on_hover_text(format!(
            "{g:.3} GHz\nReflected {:.1} dB\nThrough {:.2} dB\nThe source sees {:.1} {} j{:.1} Ω",
            a.back,
            a.gain,
            a.z.re,
            if a.z.im < 0.0 { "−" } else { "+" },
            a.z.im.abs()
        ));
    }
    let [back, gain] = m.worst();
    ui.label(format!(
        "In the band: {back:.1} dB comes back at most, {gain:.2} dB gets through at least."
    ));
}
