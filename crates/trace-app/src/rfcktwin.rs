//! The RF circuit window (`trace_core::circuit`): parts drawn and wired,
//! S at every port as the sliders move, goals and the search for them, and
//! how many of those made will keep them.

use crate::antwin::card;
use crate::dividerwin::{file, put};
use crate::matchwin::{smith_paper, COLORS};
use eframe::egui::{self, Color32, Key, Pos2, Stroke};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::circuit::{
    val, val_text, Circuit, Goal, Kind, Measure, Num, Part, Point, Stand, Want, Yield, EXAMPLES,
};

type Solved = Result<(Vec<Point>, Stand), String>;

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Pick,
    Place(Kind),
    Wire(Option<[i32; 2]>),
}

/// What is picked on the sheet.
#[derive(Clone, Copy, PartialEq)]
enum Sel {
    None,
    Part(usize),
    Wire(usize),
    Label(usize),
}

enum Drag {
    /// From where; the circuit as it was.
    Move([i32; 2], Box<Circuit>),
    Wire([i32; 2]),
}

struct Search {
    rx: mpsc::Receiver<Result<Circuit, String>>,
    stop: Arc<AtomicBool>,
    /// How far from the goals it is.
    far: Arc<Mutex<f64>>,
}

pub struct RfCircuitWindow {
    pub open: bool,
    c: Circuit,
    path: Option<std::path::PathBuf>,
    /// The sheet's corner, in steps, and points a step.
    corner: [f32; 2],
    zoom: f32,
    fit: bool,
    tool: Tool,
    turn: u8,
    sel: Sel,
    drag: Option<Drag>,
    undo: Vec<Circuit>,
    redo: Vec<Circuit>,
    /// Being typed: whose it is, and the text.
    typed: Vec<(String, String)>,
    /// What `solved` is of.
    of: Option<Circuit>,
    solved: Option<Solved>,
    job: Option<(Circuit, mpsc::Receiver<Solved>)>,
    search: Option<Search>,
    made: usize,
    yields: Option<(Circuit, Result<Yield, String>)>,
    trying: Option<(Circuit, mpsc::Receiver<Result<Yield, String>>)>,
    smith: bool,
    text: Option<String>,
    note: Option<String>,
    /// For screenshots: searched for and tried as soon as it is solved.
    go: u8,
}

impl Default for RfCircuitWindow {
    fn default() -> Self {
        RfCircuitWindow {
            open: false,
            c: Circuit::parse(EXAMPLES[1].2, None).unwrap_or_default(),
            path: None,
            corner: [0.0; 2],
            zoom: 14.0,
            fit: true,
            tool: Tool::Pick,
            turn: 0,
            sel: Sel::None,
            drag: None,
            undo: Vec::new(),
            redo: Vec::new(),
            typed: Vec::new(),
            of: None,
            solved: None,
            job: None,
            search: None,
            made: 500,
            yields: None,
            trying: None,
            smith: false,
            text: None,
            note: None,
            go: 0,
        }
    }
}

impl RfCircuitWindow {
    /// `[N[:go]]`: an example, searched for and tried. (For screenshots.)
    pub fn open_spec(&mut self, spec: &str) {
        self.open = true;
        let (n, go) = spec.split_once(':').unwrap_or((spec, ""));
        if let Some(e) = n
            .parse::<usize>()
            .ok()
            .and_then(|n| EXAMPLES.get(n.wrapping_sub(1)))
        {
            self.take(Circuit::parse(e.2, None));
        }
        self.go = if go == "go" { 2 } else { 0 };
    }

    fn take(&mut self, c: Result<Circuit, String>) {
        match c {
            Ok(mut c) => {
                c.lay();
                self.keep();
                (self.c, self.fit, self.sel) = (c, true, Sel::None);
                (self.typed, self.text, self.note) = (Vec::new(), None, None);
            }
            Err(e) => self.note = Some(e),
        }
    }

    /// Before a change: as it is now can be had back.
    fn keep(&mut self) {
        if self.undo.last() != Some(&self.c) {
            self.undo.push(self.c.clone());
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
    }

    fn back(&mut self, forth: bool) {
        let (from, to) = if forth {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        while let Some(c) = from.pop() {
            if c != self.c {
                to.push(std::mem::replace(&mut self.c, c));
                (self.sel, self.typed, self.drag) = (Sel::None, Vec::new(), None);
                break;
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        self.work(ctx);
        let mut open = self.open;
        let room = ctx.screen_rect().size() * 0.94;
        egui::Window::new("RF circuit")
            .open(&mut open)
            .default_size([room.x.min(1380.0), room.y.min(860.0)])
            .show(ctx, |ui| {
                self.bar(ui);
                ui.separator();
                let all = ui.available_size();
                let side = (all.x * 0.42).clamp(380.0, 640.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width((all.x - side - 14.0).max(320.0));
                        self.palette(ui);
                        match self.text.is_some() {
                            true => self.written(ui, all.y - 60.0),
                            false => {
                                let h = (all.y - 190.0).max(240.0);
                                self.sheet(ui, h);
                                self.picked(ui);
                            }
                        }
                    });
                    ui.vertical(|ui| {
                        ui.set_width(side);
                        egui::ScrollArea::vertical()
                            .id_salt("rfc-side")
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.side(ui));
                    });
                });
            });
        self.open = open;
    }

    /// Everything that is done aside.
    fn work(&mut self, ctx: &egui::Context) {
        fn aside<T: Send + 'static>(
            ctx: &egui::Context,
            f: impl FnOnce() -> T + Send + 'static,
        ) -> mpsc::Receiver<T> {
            let (tx, rx) = mpsc::channel();
            let c = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(f());
                c.request_repaint();
            });
            rx
        }
        fn done<T>(rx: &mpsc::Receiver<Result<T, String>>) -> Option<Result<T, String>> {
            match rx.try_recv() {
                Ok(r) => Some(r),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(_) => Some(Err("The work stopped unexpectedly.".into())),
            }
        }
        if let Some((c, r)) = self
            .job
            .as_ref()
            .and_then(|(c, rx)| Some((c.clone(), done(rx)?)))
        {
            (self.of, self.solved, self.job) = (Some(c), Some(r), None);
        }
        if self.job.is_none() && self.of.as_ref() != Some(&self.c) {
            let c = self.c.clone();
            let rx = aside(ctx, move || Ok((c.swept()?, c.stands()?)));
            self.job = Some((self.c.clone(), rx));
        }
        if let Some(r) = self.search.as_ref().and_then(|s| done(&s.rx)) {
            self.search = None;
            match r {
                Ok(c) => {
                    self.keep();
                    // (Only the numbers: it may have been moved about.)
                    let v: Vec<f64> = c.knobs().iter().map(|k| k.1).collect();
                    if v.len() == self.c.knobs().len() {
                        self.c.set(&v);
                    }
                    self.typed.clear();
                }
                Err(e) => self.note = Some(e),
            }
        }
        if let Some((c, r)) = self
            .trying
            .as_ref()
            .and_then(|(c, rx)| Some((c.clone(), done(rx)?)))
        {
            (self.yields, self.trying) = (Some((c, r)), None);
        }
        if self.go > 0 && self.search.is_none() && self.job.is_none() {
            self.go -= 1;
            if self.go == 1 {
                self.look_for(ctx);
            } else {
                self.try_out(ctx);
            }
        }
        if self.job.is_some() || self.search.is_some() || self.trying.is_some() || self.go > 0 {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn look_for(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let far = Arc::new(Mutex::new(f64::NAN));
        let (c, s, f, x) = (self.c.clone(), stop.clone(), far.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = c.tune(&s, &|v| {
                if let Ok(mut f) = f.lock() {
                    *f = v;
                }
            });
            let _ = tx.send(r);
            x.request_repaint();
        });
        self.note = None;
        self.search = Some(Search { rx, stop, far });
    }

    fn try_out(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let (c, n, x) = (self.c.clone(), self.made, ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(c.yields(n));
            x.request_repaint();
        });
        self.trying = Some((self.c.clone(), rx));
    }

    fn bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("New").clicked() {
                self.take(Ok(Circuit {
                    plots: ["dB(S11)", "dB(S21)"].iter().filter_map(|t| Measure::parse(t).ok()).collect(),
                    ..Circuit::default()
                }));
                self.path = None;
            }
            if ui.button("Open…").clicked() {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("RF circuit", &["tracerf"])
                    .pick_file()
                {
                    let t = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()));
                    self.take(t.and_then(|t| Circuit::parse(&t, p.parent())));
                    if self.note.is_none() {
                        self.path = Some(p);
                    }
                }
            }
            if ui.button("Save…").clicked() {
                let name = (self.path.as_ref().and_then(|p| p.file_name()))
                    .map_or("circuit.tracerf".into(), |n| n.to_string_lossy().into_owned());
                if let Some(p) = file("RF circuit", "tracerf", &name) {
                    self.note = Some(put(&p, &self.c.text()));
                    self.path = Some(p);
                }
            }
            ui.menu_button("Examples", |ui| {
                for (n, what, t) in EXAMPLES {
                    if ui.button(n).on_hover_text(what).clicked() {
                        self.take(Circuit::parse(t, None));
                        self.path = None;
                        ui.close_menu();
                    }
                }
            });
            ui.separator();
            if (ui.add_enabled(!self.undo.is_empty(), egui::Button::new("Undo"))).clicked() {
                self.back(false);
            }
            if (ui.add_enabled(!self.redo.is_empty(), egui::Button::new("Redo"))).clicked() {
                self.back(true);
            }
            ui.separator();
            let mut on = self.text.is_some();
            if (ui.toggle_value(&mut on, "As text"))
                .on_hover_text("The circuit as lines to read, change and copy; the same as its file")
                .clicked()
            {
                self.text = on.then(|| self.c.text());
            }
            let ready = matches!(&self.solved, Some(Ok(_)));
            if (ui.add_enabled(ready, egui::Button::new("Touchstone…"))).clicked() {
                if let Some(Ok((p, _))) = &self.solved {
                    let ext = format!("s{}p", p.first().map_or(2, |p| p.n));
                    if let Some(q) = file("Touchstone", &ext, &format!("circuit.{ext}")) {
                        self.note = Some(put(&q, &self.c.touchstone(p)));
                    }
                }
            }
            if (ui.add_enabled(ready, egui::Button::new("Keysight ADS…")))
                .on_hover_text("A .bat: a double click on a PC with ADS simulates this circuit there and says how it compares with Trace")
                .clicked()
            {
                if let Some(p) = file("ADS starter", "bat", "circuit.bat") {
                    let name = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    self.note = Some(match trace_core::ads::circuit(&self.c, &name) {
                        Ok(t) => put(&p, &t),
                        Err(e) => e,
                    });
                }
            }
            if self.job.is_some() {
                ui.spinner();
            }
            if let Some(n) = &self.note {
                ui.colored_label(ui.visuals().warn_fg_color, n);
            }
        });
    }

    fn palette(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            if ui.selectable_label(self.tool == Tool::Pick, "Pick").on_hover_text("Click a part or wire; drag a part to move it, or from a pin to draw a wire (Esc)").clicked() {
                self.tool = Tool::Pick;
            }
            let wire = matches!(self.tool, Tool::Wire(_));
            if ui.selectable_label(wire, "Wire").on_hover_text("Click from corner to corner (W); it ends on a pin or a wire").clicked() {
                self.tool = Tool::Wire(None);
            }
            ui.separator();
            for (k, _, label, _) in Kind::ALL {
                let short = match k {
                    Kind::PortPair => "Port ±",
                    Kind::Strip => "Strip",
                    Kind::Stub => "Stub",
                    Kind::Via => "Via",
                    Kind::Pair => "Coupled",
                    Kind::StripPair => "Coupled strips",
                    Kind::Coil => "Transformer",
                    Kind::Amp => "Amplifier",
                    Kind::File => "S-file…",
                    _ => label,
                };
                let on = self.tool == Tool::Place(k);
                if ui.selectable_label(on, short).on_hover_text(format!("{label}. R turns it, Esc ends")).clicked() {
                    self.tool = Tool::Place(k);
                }
            }
        });
    }

    fn written(&mut self, ui: &mut egui::Ui, h: f32) {
        let Some(t) = &mut self.text else { return };
        egui::ScrollArea::both()
            .id_salt("rfc-text")
            .max_height(h - 40.0)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(t)
                        .code_editor()
                        .desired_rows(30)
                        .desired_width(f32::INFINITY),
                );
            });
        if ui.button("Take it over").clicked() {
            let dir = self.path.as_ref().and_then(|p| p.parent());
            let c = Circuit::parse(t, dir);
            self.take(c);
        }
    }

    fn nearest(&self, p: [f32; 2]) -> Sel {
        let far = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        for (i, (q, _)) in self.c.labels.iter().enumerate() {
            if far([q[0] as f32 + 0.8, q[1] as f32 - 0.5], p) < 0.8 {
                return Sel::Label(i);
            }
        }
        for (i, q) in self.c.parts.iter().enumerate() {
            let [lo, hi] = area(q);
            if (lo[0]..=hi[0]).contains(&p[0]) && (lo[1]..=hi[1]).contains(&p[1]) {
                return Sel::Part(i);
            }
        }
        for (i, w) in self.c.wires.iter().enumerate() {
            let [a, b, c, d] = w.map(|v| v as f32);
            let (dx, dy) = (c - a, d - b);
            let t = ((p[0] - a) * dx + (p[1] - b) * dy) / (dx * dx + dy * dy).max(1e-6);
            let t = t.clamp(0.0, 1.0);
            if far([a + t * dx, b + t * dy], p) < 0.4 {
                return Sel::Wire(i);
            }
        }
        Sel::None
    }

    fn is_end(&self, p: [i32; 2]) -> bool {
        self.c.parts.iter().any(|q| q.places().contains(&p))
            || self.c.wires.iter().any(|w| {
                let (x, y) = (
                    (w[0].min(w[2])..=w[0].max(w[2])),
                    (w[1].min(w[3])..=w[1].max(w[3])),
                );
                (w[0] == w[2] || w[1] == w[3]) && x.contains(&p[0]) && y.contains(&p[1])
            })
    }

    /// Along, then across; nothing where they are one place.
    fn wire(&mut self, a: [i32; 2], b: [i32; 2]) {
        let corner = [b[0], a[1]];
        for (p, q) in [(a, corner), (corner, b)] {
            if p != q {
                self.c.wires.push([p[0], p[1], q[0], q[1]]);
            }
        }
    }

    fn place(&mut self, k: Kind, at: [i32; 2]) {
        let mut p = Part::new(k, &self.c.free_name(k));
        if k == Kind::File {
            let Some(f) = rfd::FileDialog::new()
                .add_filter("Touchstone", &["s1p", "s2p", "s3p", "s4p", "s6p", "s8p"])
                .pick_file()
            else {
                self.tool = Tool::Pick;
                return;
            };
            match trace_core::touchstone::read(&f) {
                Ok(n) => (p.net, p.path) = (Some(Arc::new(n)), f.to_string_lossy().into_owned()),
                Err(e) => {
                    self.note = Some(e);
                    return;
                }
            }
            self.tool = Tool::Pick;
        }
        (p.at, p.turn) = (Some(at), self.turn);
        self.keep();
        self.c.parts.push(p);
        self.c.join();
        self.sel = Sel::Part(self.c.parts.len() - 1);
        self.typed.clear();
    }

    fn remove(&mut self) {
        self.keep();
        match self.sel {
            Sel::Part(i) if i < self.c.parts.len() => {
                self.c.parts.remove(i);
            }
            Sel::Wire(i) if i < self.c.wires.len() => {
                self.c.wires.remove(i);
            }
            Sel::Label(i) if i < self.c.labels.len() => {
                self.c.labels.remove(i);
            }
            _ => {}
        }
        self.c.join();
        (self.sel, self.typed) = (Sel::None, Vec::new());
    }

    /// A part moved, and the ends of wires on its pins with it. Of the two
    /// ways round a corner, the one that touches nothing else.
    fn moved(was: &Circuit, i: usize, by: [i32; 2]) -> Circuit {
        let one = Self::moved_by(was, i, by, false);
        if !same_joints(was, &one) {
            let two = Self::moved_by(was, i, by, true);
            if same_joints(was, &two) {
                return two;
            }
        }
        one
    }

    fn moved_by(was: &Circuit, i: usize, by: [i32; 2], other: bool) -> Circuit {
        let mut c = was.clone();
        if by == [0, 0] {
            return c;
        }
        let pins = c.parts[i].places();
        if let Some([x, y]) = &mut c.parts[i].at {
            *x += by[0];
            *y += by[1];
        }
        // (Not those that another part's pin holds too.)
        let held = |p: [i32; 2]| {
            (was.parts.iter().enumerate()).any(|(j, q)| j != i && q.places().contains(&p))
        };
        let go = |p: [i32; 2]| pins.contains(&p) && !held(p);
        // Where something joins a wire part of the way, that place stays.
        let mut ends: Vec<[i32; 2]> = was.parts.iter().flat_map(Part::places).collect();
        ends.extend(was.wires.iter().flat_map(|w| [[w[0], w[1]], [w[2], w[3]]]));
        let mut cut = Vec::new();
        for w in &was.wires {
            let (a, b) = ([w[0], w[1]], [w[2], w[3]]);
            let mut on: Vec<[i32; 2]> = vec![a, b];
            on.extend(ends.iter().filter(|p| within(w, **p)));
            on.sort_by_key(|p| (p[0] - a[0]).abs() + (p[1] - a[1]).abs());
            on.dedup();
            let touched = go(a) || go(b);
            if touched {
                cut.extend(on.windows(2).map(|p| [p[0][0], p[0][1], p[1][0], p[1][1]]));
            } else {
                cut.push(*w);
            }
        }
        let mut wires = Vec::new();
        for w in &cut {
            let (a, b) = ([w[0], w[1]], [w[2], w[3]]);
            let to = |p: [i32; 2]| {
                if go(p) {
                    [p[0] + by[0], p[1] + by[1]]
                } else {
                    p
                }
            };
            let (p, q) = (to(a), to(b));
            let straight = p[0] == q[0] || p[1] == q[1];
            if p == q {
                continue;
            }
            if straight || (a[0] != b[0] && a[1] != b[1]) {
                wires.push([p[0], p[1], q[0], q[1]]);
                continue;
            }
            // It leaves the end that stays as it did.
            let m = if ((a[1] == b[1]) == go(b)) != other {
                [q[0], p[1]]
            } else {
                [p[0], q[1]]
            };
            wires.push([p[0], p[1], m[0], m[1]]);
            wires.push([m[0], m[1], q[0], q[1]]);
        }
        // Pins that were on one another are kept together by a wire.
        for p in pins.iter().filter(|p| held(**p)) {
            let q = [p[0] + by[0], p[1] + by[1]];
            let m = if other { [p[0], q[1]] } else { [q[0], p[1]] };
            for (a, b) in [(*p, m), (m, q)] {
                if a != b {
                    wires.push([a[0], a[1], b[0], b[1]]);
                }
            }
        }
        for (p, _) in c.labels.iter_mut().filter(|l| pins.contains(&l.0)) {
            *p = [p[0] + by[0], p[1] + by[1]];
        }
        c.wires = wires;
        c.join();
        c
    }

    fn sheet(&mut self, ui: &mut egui::Ui, h: f32) {
        let size = egui::vec2(ui.available_width(), h);
        let (rect, at) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        if self.fit {
            let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
            for p in &self.c.parts {
                let [a, b] = area(p);
                for k in 0..2 {
                    (lo[k], hi[k]) = (lo[k].min(a[k]), hi[k].max(b[k]));
                }
            }
            if lo[0] > hi[0] {
                (lo, hi) = ([0.0; 2], [30.0, 20.0]);
            }
            let (w, t) = (hi[0] - lo[0] + 5.0, hi[1] - lo[1] + 5.0);
            self.zoom = (rect.width() / w).min(rect.height() / t).clamp(6.0, 26.0);
            self.corner = [
                (lo[0] + hi[0]) / 2.0 - rect.width() / self.zoom / 2.0,
                (lo[1] + hi[1]) / 2.0 - rect.height() / self.zoom / 2.0,
            ];
            self.fit = false;
        }
        if at.dragged_by(egui::PointerButton::Secondary)
            || at.dragged_by(egui::PointerButton::Middle)
        {
            let d = at.drag_delta() / self.zoom;
            (self.corner[0], self.corner[1]) = (self.corner[0] - d.x, self.corner[1] - d.y);
        }
        let grid = |s: &Self, q: Pos2| {
            [
                (q.x - rect.left()) / s.zoom + s.corner[0],
                (q.y - rect.top()) / s.zoom + s.corner[1],
            ]
        };
        if let Some(q) = at.hover_pos() {
            let by = ui.input(|i| i.smooth_scroll_delta.y + 200.0 * (i.zoom_delta() - 1.0));
            if by != 0.0 {
                let was = grid(self, q);
                self.zoom = (self.zoom * (by * 0.003).exp()).clamp(4.0, 60.0);
                let now = grid(self, q);
                (0..2).for_each(|k| self.corner[k] += was[k] - now[k]);
                ui.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
            }
        }
        let here = at
            .hover_pos()
            .or(at.interact_pointer_pos())
            .map(|q| grid(self, q));
        let step = here.map(|p| p.map(|v| v.round() as i32));
        // The keys are the sheet's while the pointer is on it and nothing is
        // typed: Delete is not to reach a board that is open behind.
        let mine = at.hovered() && ui.memory(|m| m.focused().is_none_or(|f| f == at.id));
        ui.memory_mut(|m| {
            if mine {
                m.request_focus(at.id);
                let all = egui::EventFilter {
                    tab: false,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                };
                m.set_focus_lock_filter(at.id, all);
            } else {
                m.surrender_focus(at.id);
            }
        });
        if mine {
            let hit = |k: Key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
            if hit(Key::Escape) {
                (self.tool, self.drag) = (Tool::Pick, None);
            }
            if hit(Key::W) {
                self.tool = Tool::Wire(None);
            }
            if hit(Key::F) {
                self.fit = true;
            }
            if hit(Key::Delete) || hit(Key::Backspace) {
                self.remove();
            }
            if hit(Key::R) {
                self.turn = (self.turn + 1) % 4;
                if let (Tool::Pick, Sel::Part(i)) = (self.tool, self.sel) {
                    self.keep();
                    self.c.parts[i].turn = (self.c.parts[i].turn + 1) % 4;
                    self.c.join();
                }
            }
            let ctrl = |k: Key| ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, k));
            if ctrl(Key::Z) {
                self.back(false);
            }
            if ctrl(Key::Y) {
                self.back(true);
            }
        }
        if let (true, Some(p), Some(s)) = (at.clicked(), here, step) {
            // (A click on the sheet ends what is typed elsewhere.)
            ui.memory_mut(|m| {
                if let Some(f) = m.focused().filter(|f| *f != at.id) {
                    m.surrender_focus(f);
                }
            });
            match self.tool {
                Tool::Pick => {
                    self.sel = self.nearest(p);
                    self.typed.clear();
                }
                Tool::Place(k) => self.place(k, s),
                Tool::Wire(None) => self.tool = Tool::Wire(Some(s)),
                Tool::Wire(Some(a)) if a == s => self.tool = Tool::Wire(None),
                Tool::Wire(Some(a)) => {
                    let ends = self.is_end(s);
                    self.keep();
                    self.wire(a, s);
                    self.c.join();
                    self.tool = Tool::Wire((!ends).then_some(s));
                }
            }
        }
        if at.drag_started_by(egui::PointerButton::Primary) && self.tool == Tool::Pick {
            // Where the button went down, not where it is by now.
            let from = ui
                .input(|i| i.pointer.press_origin())
                .map(|q| grid(self, q));
            if let Some(p) = from {
                let s = p.map(|v| v.round() as i32);
                let near = (p[0] - s[0] as f32).hypot(p[1] - s[1] as f32) < 0.45;
                let pin = near && self.c.parts.iter().any(|q| q.places().contains(&s));
                self.drag = if pin {
                    Some(Drag::Wire(s))
                } else {
                    self.sel = self.nearest(p);
                    self.typed.clear();
                    matches!(self.sel, Sel::Part(_))
                        .then(|| Drag::Move(s, Box::new(self.c.clone())))
                };
            }
        }
        if let (Some(Drag::Move(from, was)), Some(s), Sel::Part(i)) = (&self.drag, step, self.sel) {
            let c = Self::moved(was, i, [s[0] - from[0], s[1] - from[1]]);
            self.note = (!same_joints(was, &c))
                .then(|| "Here it touches something it was not joined to.".into());
            self.c = c;
        }
        if at.drag_stopped() {
            match self.drag.take() {
                Some(Drag::Move(_, was)) if *was != self.c => {
                    let now = std::mem::replace(&mut self.c, *was);
                    self.keep();
                    self.c = now;
                }
                Some(Drag::Wire(a)) => {
                    if let Some(s) = step.filter(|s| *s != a) {
                        self.keep();
                        self.wire(a, s);
                        self.c.join();
                    }
                }
                _ => {}
            }
        }
        self.draw(ui, rect, step);
    }

    fn draw(&self, ui: &egui::Ui, rect: egui::Rect, step: Option<[i32; 2]>) {
        let p = ui.painter_at(rect);
        let v = ui.visuals();
        p.rect_filled(rect, 4.0, v.extreme_bg_color);
        let z = self.zoom;
        let to = |q: [f32; 2]| {
            egui::pos2(
                rect.left() + (q[0] - self.corner[0]) * z,
                rect.top() + (q[1] - self.corner[1]) * z,
            )
        };
        let of = |q: [i32; 2]| to(q.map(|v| v as f32));
        let weak = v.weak_text_color();
        if z > 8.0 {
            let dot = weak.gamma_multiply(0.35);
            for i in self.corner[0].ceil() as i32..=(self.corner[0] + rect.width() / z) as i32 {
                for j in self.corner[1].ceil() as i32..=(self.corner[1] + rect.height() / z) as i32
                {
                    p.circle_filled(of([i, j]), 0.8, dot);
                }
            }
        }
        let ink = v.text_color();
        let (blue, on) = (COLORS[0], v.selection.stroke.color);
        for (i, w) in self.c.wires.iter().enumerate() {
            let c = if self.sel == Sel::Wire(i) {
                COLORS[1]
            } else {
                COLORS[2]
            };
            p.line_segment(
                [of([w[0], w[1]]), of([w[2], w[3]])],
                Stroke::new(1.8_f32, c),
            );
        }
        // Joints: more than two ends in one place.
        let mut ends: std::collections::HashMap<[i32; 2], i32> = Default::default();
        for q in self.c.parts.iter().flat_map(Part::places) {
            *ends.entry(q).or_default() += 1;
        }
        for w in &self.c.wires {
            *ends.entry([w[0], w[1]]).or_default() += 1;
            *ends.entry([w[2], w[3]]).or_default() += 1;
        }
        for (q, n) in ends.iter_mut() {
            *n += 2 * self.c.wires.iter().filter(|w| within(w, *q)).count() as i32;
            if *n > 2 {
                p.circle_filled(of(*q), 0.18 * z, COLORS[2]);
            }
        }
        for (i, q) in self.c.parts.iter().enumerate() {
            let c = if self.sel == Sel::Part(i) {
                COLORS[1]
            } else {
                ink
            };
            symbol(&p, q, &to, z, c, blue);
            for s in q.places() {
                if ends.get(&s).is_some_and(|n| *n < 2) {
                    p.circle_stroke(of(s), 0.16 * z, Stroke::new(1.0_f32, COLORS[1]));
                }
            }
            self.named(&p, q, &to, z, c);
        }
        for (i, (q, n)) in self.c.labels.iter().enumerate() {
            let c = if self.sel == Sel::Label(i) {
                COLORS[1]
            } else {
                COLORS[3]
            };
            let f = egui::FontId::proportional((0.85 * z).clamp(8.0, 16.0));
            p.text(
                of(*q) + egui::vec2(3.0, -2.0),
                egui::Align2::LEFT_BOTTOM,
                n,
                f,
                c,
            );
        }
        let Some(s) = step.filter(|_| ui.rect_contains_pointer(rect)) else {
            return;
        };
        let ghost = on.gamma_multiply(0.7);
        let from = match (&self.tool, &self.drag) {
            (Tool::Place(k), _) => {
                let mut q = Part::new(*k, "");
                (q.at, q.turn) = (Some(s), self.turn);
                symbol(&p, &q, &to, z, ghost, ghost);
                return;
            }
            (Tool::Wire(Some(a)), _) => *a,
            (_, Some(Drag::Wire(a))) => *a,
            (Tool::Wire(None), _) => s,
            _ => return,
        };
        let k = [s[0], from[1]];
        let line = Stroke::new(1.8_f32, ghost);
        p.line_segment([of(from), of(k)], line);
        p.line_segment([of(k), of(s)], line);
        p.circle_filled(of(s), 0.2 * z, ghost);
    }

    /// Its name and value beside it.
    fn named(
        &self,
        p: &egui::Painter,
        q: &Part,
        to: &dyn Fn([f32; 2]) -> Pos2,
        z: f32,
        c: Color32,
    ) {
        if q.kind == Kind::Ground || z < 7.0 {
            return;
        }
        let said = |i: usize| self.c.is(&q.vals[i]).map_or("?".into(), short);
        let what = match q.kind {
            Kind::Port | Kind::PortPair => format!("{} Ω", said(0)),
            Kind::R => format!("{} Ω", said(0)),
            Kind::L => format!("{} nH", said(0)),
            Kind::C => format!("{} pF", said(0)),
            Kind::Line => format!("{} Ω, {}°", said(0), said(1)),
            Kind::Strip | Kind::Stub => format!("{} × {} mm", said(0), said(1)),
            Kind::Via => format!("Ø{} mm", said(0)),
            Kind::Pair => format!("{} / {} Ω", said(0), said(1)),
            Kind::StripPair => format!("{} / {} × {} mm", said(0), said(1), said(2)),
            Kind::Coil => format!("{} : 1", said(0)),
            Kind::Amp => format!("{} dB", said(0)),
            Kind::File => std::path::Path::new(&q.path)
                .file_name()
                .map_or(String::new(), |n| n.to_string_lossy().into_owned()),
            Kind::Ground => String::new(),
        };
        let [lo, hi] = area(q);
        let up = q.turn % 2 == 1;
        let font = egui::FontId::proportional((0.8 * z).clamp(8.0, 15.0));
        let dim = c.gamma_multiply(0.75);
        if up && q.kind != Kind::Port {
            let at = to([hi[0] + 0.15, (lo[1] + hi[1]) / 2.0]);
            p.text(at, egui::Align2::LEFT_BOTTOM, &q.name, font.clone(), c);
            p.text(at, egui::Align2::LEFT_TOP, what, font, dim);
        } else {
            let x = (lo[0] + hi[0]) / 2.0;
            let (a, b) = (to([x, lo[1]]), to([x, hi[1]]));
            p.text(a, egui::Align2::CENTER_BOTTOM, &q.name, font.clone(), c);
            p.text(b, egui::Align2::CENTER_TOP, what, font, dim);
        }
    }

    /// A line of text that counts once it is left, if `take` can read it.
    fn line(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        now: String,
        width: f32,
        take: impl FnOnce(&mut Circuit, &str) -> Result<(), String>,
    ) -> egui::Response {
        let k = self.typed.iter().position(|t| t.0 == id);
        let mut t = k.map_or(now.clone(), |k| self.typed[k].1.clone());
        let r = ui.add(
            egui::TextEdit::singleline(&mut t)
                .id_salt(id)
                .desired_width(width),
        );
        if r.changed() {
            match k {
                Some(k) => self.typed[k].1 = t.clone(),
                None => self.typed.push((id.into(), t.clone())),
            }
        }
        if r.lost_focus() && k.is_some() && t != now {
            let mut c = self.c.clone();
            match take(&mut c, &t) {
                Ok(()) => {
                    self.keep();
                    (self.c, self.note) = (c, None);
                    self.typed.retain(|t| t.0 != id);
                }
                Err(e) => self.note = Some(e),
            }
        }
        r
    }

    fn picked(&mut self, ui: &mut egui::Ui) {
        let hint = "2.2, or a variable (W1, 2*W1); 2.2[1..5] gives it a slider; ~5% says how far it may be off";
        match self.sel {
            Sel::Part(i) if i < self.c.parts.len() => {
                let q = self.c.parts[i].clone();
                ui.horizontal_wrapped(|ui| {
                    ui.strong(q.kind.label());
                    if q.kind != Kind::Ground {
                        self.line(ui, "name", q.name.clone(), 48.0, |c, t| {
                            let t = t.trim();
                            if t.is_empty() || t.contains(char::is_whitespace) {
                                return Err("A name is one word.".into());
                            }
                            if c.parts
                                .iter()
                                .enumerate()
                                .any(|(j, p)| j != i && p.name == t)
                            {
                                return Err(format!("There is a {t} already."));
                            }
                            c.parts[i].name = t.into();
                            Ok(())
                        });
                    }
                    for (k, key) in q.kind.keys().iter().enumerate() {
                        ui.label(key.label);
                        let id = format!("v{k}");
                        self.line(ui, &id, val_text(&q.vals[k]), 92.0, |c, t| {
                            let v = val(t)?;
                            // A new name is a new variable.
                            if let Num::Of(m, n) = &v.n {
                                if c.var(n).is_none() {
                                    let was = c.is(&c.parts[i].vals[k])? / m;
                                    c.vars.push((n.clone(), was.into()));
                                }
                            }
                            c.parts[i].vals[k] = v;
                            Ok(())
                        })
                        .on_hover_text(hint);
                        ui.label(key.unit);
                    }
                    if ui.button("Turn").on_hover_text("R").clicked() {
                        self.keep();
                        self.c.parts[i].turn = (q.turn + 1) % 4;
                        self.c.join();
                    }
                    if ui.button("Remove").on_hover_text("Delete").clicked() {
                        self.remove();
                    }
                });
            }
            Sel::Wire(_) | Sel::Label(_) => {
                ui.horizontal(|ui| {
                    ui.label(if matches!(self.sel, Sel::Wire(_)) {
                        "A wire"
                    } else {
                        "A node's name"
                    });
                    if ui.button("Remove").on_hover_text("Delete").clicked() {
                        self.remove();
                    }
                });
            }
            _ => {
                ui.weak("Choose a part above and click to place it (R turns it). Drag from a pin to draw a wire. Right button moves the sheet, the wheel zooms, F shows all.");
            }
        }
    }

    fn side(&mut self, ui: &mut egui::Ui) {
        match self.solved.clone() {
            Some(Ok((p, stand))) => {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.smith, false, "Against frequency");
                    ui.selectable_value(&mut self.smith, true, "Smith chart");
                });
                if self.smith {
                    smith(ui, &p);
                } else {
                    let c = self.of.clone().unwrap_or_default();
                    let y = self
                        .yields
                        .as_ref()
                        .filter(|y| y.0 == self.c)
                        .and_then(|y| y.1.as_ref().ok());
                    charts(ui, &c, &p, y);
                }
                self.tuned(ui);
                self.goals(ui, &stand);
            }
            other => {
                ui.add_space(20.0);
                match other {
                    Some(Err(e)) => {
                        ui.colored_label(ui.visuals().warn_fg_color, e);
                    }
                    _ => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Solving; strips on a new laminate take a few seconds");
                        });
                    }
                }
                self.tuned(ui);
                self.goals(ui, &Vec::new());
            }
        }
        self.spread(ui);
        self.about(ui);
    }

    fn tuned(&mut self, ui: &mut egui::Ui) {
        let mut out = None;
        card(ui, "Tune", |ui| {
            let knobs = self.c.knobs();
            let mut x: Vec<f64> = knobs.iter().map(|k| k.1).collect();
            let mut held = false;
            egui::Grid::new("rfc-knobs").num_columns(4).show(ui, |ui| {
                for ((n, _, [a, b]), v) in knobs.iter().zip(&mut x) {
                    ui.label(n);
                    ui.spacing_mut().slider_width = 260.0;
                    let r = ui.add(
                        egui::Slider::new(v, *a..=*b)
                            .logarithmic(*a > 0.0)
                            .show_value(false),
                    );
                    if r.drag_started() {
                        out = Some(self.c.clone());
                    }
                    held |= r.changed();
                    ui.label(short(*v));
                    ui.weak(format!("{} to {}", short(*a), short(*b)));
                    ui.end_row();
                }
            });
            if knobs.is_empty() {
                ui.weak("Give a value a range, such as 2.2[1..5], and it has a slider here.");
            }
            if held {
                self.c.set(&x);
                self.typed.clear();
            }
            ui.horizontal_wrapped(|ui| {
                match &self.search {
                    Some(s) => {
                        ui.spinner();
                        let far = s.far.lock().map_or(f64::NAN, |f| *f);
                        ui.label(if far.is_nan() {
                            "Looking".to_string()
                        } else if far > 0.0 {
                            format!("{far:.2} dB short of the goals")
                        } else {
                            format!("Goals kept, {:.2} dB to spare", -far)
                        });
                        if ui.button("Stop").clicked() {
                            s.stop.store(true, Ordering::Relaxed);
                        }
                    }
                    None => {
                        let b = egui::Button::new("Meet the goals");
                        let can = !knobs.is_empty() && !self.c.goals.is_empty();
                        if (ui.add_enabled(can, b))
                            .on_hover_text("Moves every slider: from here first, then from many places, and on until there is the most to spare")
                            .clicked()
                        {
                            self.look_for(&ui.ctx().clone());
                        }
                    }
                }
                if (ui.button("Values that are sold"))
                    .on_hover_text("Resistors, inductors and capacitors with a slider to the nearest E24 value")
                    .clicked()
                {
                    self.keep();
                    self.c = self.c.sold();
                    self.typed.clear();
                }
            });
            // The variables, and one more.
            egui::CollapsingHeader::new("Variables").show(ui, |ui| {
                ui.weak("A value that several parts share. In a part, write its name instead of a number.");
                for i in 0..self.c.vars.len() {
                    let (n, v) = self.c.vars[i].clone();
                    ui.horizontal(|ui| {
                        ui.label(&n);
                        self.line(ui, &format!("var{i}"), val_text(&v), 150.0, |c, t| {
                            let v = val(t)?;
                            if !matches!(v.n, Num::Is(_)) {
                                return Err("A variable is a number.".into());
                            }
                            c.vars[i].1 = v;
                            Ok(())
                        });
                    });
                }
                if ui.button("Forget those not used").clicked() {
                    self.keep();
                    let used: Vec<String> = (self.c.parts.iter().flat_map(|p| &p.vals))
                        .filter_map(|v| match &v.n {
                            Num::Of(_, n) => Some(n.clone()),
                            Num::Is(_) => None,
                        })
                        .collect();
                    self.c.vars.retain(|v| used.contains(&v.0));
                }
            });
        });
        // (A drag of a slider is one step back.)
        if let Some(c) = out {
            let now = std::mem::replace(&mut self.c, c);
            self.keep();
            self.c = now;
        }
    }

    fn goals(&mut self, ui: &mut egui::Ui, stand: &Stand) {
        card(ui, "Goals and curves", |ui| {
            let wide = ui.available_width();
            let mut gone = None;
            for i in 0..self.c.goals.len() {
                let g = self.c.goals[i].clone();
                ui.horizontal(|ui| {
                    let (mark, c, tip) = match stand.get(i) {
                        Some((s, f)) => {
                            let (u, ok) = (g.what.unit(), *s <= 0.0);
                            (
                                format!("{} {:.2} {u}", if ok { "✔" } else { "✖" }, s.abs()),
                                if ok { COLORS[2] } else { COLORS[1] },
                                format!(
                                    "{:.2} {u} {} at {f:.3} GHz",
                                    s.abs(),
                                    if ok { "to spare" } else { "short" }
                                ),
                            )
                        }
                        None => ("…".into(), ui.visuals().weak_text_color(), String::new()),
                    };
                    self.line(ui, &format!("goal{i}"), g.text(), wide - 130.0, |c, t| {
                        c.goals[i] = Goal::parse(t)?;
                        Ok(())
                    });
                    ui.colored_label(c, mark).on_hover_text(tip);
                    if ui.small_button("×").clicked() {
                        gone = Some(i);
                    }
                });
            }
            if let Some(i) = gone {
                self.keep();
                self.c.goals.remove(i);
                self.typed.clear();
            }
            ui.horizontal(|ui| {
                if ui.button("Add a goal").clicked() {
                    self.keep();
                    let t = format!("dB(S11) < -15 from {} to {}", self.c.lo, self.c.hi);
                    self.c.goals.extend(Goal::parse(&t));
                }
                ui.weak("also >, = 90 +- 5, weight 2; ang delay vswr re(Z11) k mu");
            });
            ui.horizontal(|ui| {
                ui.label("Curves");
                let now: Vec<&str> = self.c.plots.iter().map(|p| p.text.as_str()).collect();
                let now = now.join("; ");
                self.line(ui, "plots", now, wide - 60.0, |c, t| {
                    c.plots = (t.split(';').filter(|t| !t.trim().is_empty()))
                        .map(Measure::parse)
                        .collect::<Result<_, _>>()?;
                    Ok(())
                })
                .on_hover_text(
                    "dB(S21); ang(S21)-ang(S31); delay(S21); vswr(S11); re(Z11); k; mu; gmax",
                );
            });
        });
    }

    fn spread(&mut self, ui: &mut egui::Ui) {
        card(ui, "When it is made", |ui| {
            let s = &mut self.c.spread;
            ui.horizontal_wrapped(|ui| {
                for (n, v, u) in [
                    ("R", &mut s.r, " %"),
                    ("L", &mut s.l, " %"),
                    ("C", &mut s.c, " %"),
                    ("Strip width", &mut s.w, " mm"),
                    ("Permittivity", &mut s.er, " %"),
                    ("Laminate", &mut s.h, " %"),
                ] {
                    ui.label(n);
                    ui.add(
                        egui::DragValue::new(v)
                            .range(0.0..=50.0)
                            .speed(0.01)
                            .prefix("±")
                            .suffix(u),
                    );
                }
            });
            ui.horizontal(|ui| {
                let busy = self.trying.is_some();
                if (ui.add_enabled(
                    !busy && !self.c.goals.is_empty(),
                    egui::Button::new("Make and count"),
                ))
                .clicked()
                {
                    self.try_out(&ui.ctx().clone());
                }
                ui.add(
                    egui::DragValue::new(&mut self.made)
                        .range(50..=20000)
                        .suffix(" pieces"),
                );
                if busy {
                    ui.spinner();
                }
            });
            match &self.yields {
                Some((c, Ok(y))) => {
                    let old = if *c == self.c {
                        ""
                    } else {
                        " (before the last change)"
                    };
                    ui.strong(format!("{:.1} in 100 keep every goal{old}", y.all));
                    for (g, q) in c.goals.iter().zip(&y.goals) {
                        ui.label(format!("{q:.1}: {}", g.text()));
                    }
                    if !y.most.is_empty() {
                        ui.weak("What costs most when it alone is off as far as it goes:");
                        let top = y.most[0].1.max(1e-6);
                        for (n, d) in y.most.iter().take(6) {
                            ui.horizontal(|ui| {
                                ui.add_sized([70.0, 14.0], egui::Label::new(n));
                                let w = (ui.available_width() - 70.0).max(40.0);
                                let (r, _) = ui
                                    .allocate_exact_size(egui::vec2(w, 10.0), egui::Sense::hover());
                                let q = egui::Rect::from_min_size(
                                    r.min,
                                    egui::vec2(w * (d / top) as f32, 10.0),
                                );
                                ui.painter().rect_filled(q, 2.0, COLORS[0]);
                                ui.label(format!("{d:.2} dB"));
                            });
                        }
                    }
                }
                Some((_, Err(e))) => {
                    ui.colored_label(ui.visuals().warn_fg_color, e);
                }
                None => {}
            }
        });
    }

    fn about(&mut self, ui: &mut egui::Ui) {
        card(ui, "Sweep and laminate", |ui| {
            let c = &mut self.c;
            ui.horizontal_wrapped(|ui| {
                let drag = |ui: &mut egui::Ui,
                            n: &str,
                            v: &mut f64,
                            lo: f64,
                            hi: f64,
                            d: usize,
                            u: &str| {
                    ui.label(n);
                    let by = (v.abs() * 0.005).max(1e-4);
                    ui.add(
                        egui::DragValue::new(v)
                            .range(lo..=hi)
                            .speed(by)
                            .max_decimals(d)
                            .suffix(u),
                    );
                };
                drag(ui, "From", &mut c.lo, 1e-6, 1000.0, 4, " GHz");
                let lo = c.lo;
                drag(ui, "to", &mut c.hi, lo, 1000.0, 4, " GHz");
                ui.label("Points");
                ui.add(egui::DragValue::new(&mut c.points).range(2..=5001));
                ui.end_row();
                let s = &mut c.sub;
                drag(ui, "Permittivity", &mut s.er, 1.0, 100.0, 3, "");
                drag(ui, "Loss tangent", &mut s.tand, 0.0, 1.0, 5, "");
                drag(ui, "Laminate", &mut s.h, 0.01, 20.0, 3, " mm");
                drag(ui, "Copper", &mut s.t, 0.0, 1.0, 3, " mm");
                ui.checkbox(&mut s.strip, "Between two planes");
            });
            ui.weak("Strips have no width steps, bends or tees in them: check the finished layout in 3D.");
        });
    }
}

/// Whether a place is on a wire, and not at its ends.
fn within(w: &[i32; 4], q: [i32; 2]) -> bool {
    let mid = |a: i32, b: i32, c: i32| a.min(b) < c && c < a.max(b);
    (w[0] == w[2] && q[0] == w[0] && mid(w[1], w[3], q[1]))
        || (w[1] == w[3] && q[1] == w[1] && mid(w[0], w[2], q[0]))
}

/// Whether the same pins are joined to each other in both.
fn same_joints(a: &Circuit, b: &Circuit) -> bool {
    let nodes =
        |c: &Circuit| -> Vec<String> { c.parts.iter().flat_map(|p| p.nodes.clone()).collect() };
    let (a, b) = (nodes(a), nodes(b));
    let first = |v: &[String], i: usize| v.iter().position(|n| *n == v[i]);
    a.len() == b.len() && (0..a.len()).all(|i| first(&a, i) == first(&b, i))
}

fn short(v: f64) -> String {
    let d = if v.abs() >= 99.95 {
        1
    } else if v.abs() >= 9.995 {
        2
    } else {
        3
    };
    let t = format!("{v:.d$}");
    t.trim_end_matches('0').trim_end_matches('.').into()
}

/// A part's place on the sheet, with its symbol.
fn area(q: &Part) -> [[f32; 2]; 2] {
    let Some([x, y]) = q.at else {
        return [[0.0; 2]; 2];
    };
    let last = q
        .pins()
        .iter()
        .fold([0, 0], |a, p| [a[0].max(p[0]), a[1].max(p[1])]);
    let [w, h] = last.map(|v| v as f32);
    let (a, b) = match q.kind {
        Kind::Port => ([-2.6, -0.7], [0.0, 0.7]),
        Kind::PortPair => ([-2.6, -0.7], [0.0, 2.7]),
        Kind::Ground => ([-0.8, 0.0], [0.8, 1.6]),
        Kind::Stub => ([0.0, -0.6], [3.4, 0.6]),
        Kind::Via => ([0.0, -0.8], [2.4, 0.8]),
        Kind::File => ([0.0, -1.2], [w, h + 1.2]),
        Kind::Amp => ([0.2, -1.4], [w - 0.2, 1.4]),
        _ => ([0.0, -0.8], [w, h + 0.8]),
    };
    let mut o = [[f32::MAX; 2], [f32::MIN; 2]];
    for [p, r] in [[a[0], a[1]], [b[0], b[1]]] {
        let [p, r] = (0..q.turn % 4).fold([p, r], |[p, r], _| [-r, p]);
        for (k, v) in [p + x as f32, r + y as f32].into_iter().enumerate() {
            (o[0][k], o[1][k]) = (o[0][k].min(v), o[1][k].max(v));
        }
    }
    o
}

fn symbol(
    p: &egui::Painter,
    q: &Part,
    to: &dyn Fn([f32; 2]) -> Pos2,
    z: f32,
    c: Color32,
    copper: Color32,
) {
    let Some([x, y]) = q.at else { return };
    let at = |u: f32, v: f32| {
        let [a, b] = (0..q.turn % 4).fold([u, v], |[a, b], _| [-b, a]);
        to([a + x as f32, b + y as f32])
    };
    let s = Stroke::new((0.11 * z).clamp(1.0, 2.4), c);
    let line = |v: &[[f32; 2]]| {
        let v: Vec<Pos2> = v.iter().map(|q| at(q[0], q[1])).collect();
        p.add(egui::Shape::line(v, s));
    };
    let block = |a: [f32; 2], b: [f32; 2], fill: Color32| {
        let r = egui::Rect::from_two_pos(at(a[0], a[1]), at(b[0], b[1]));
        p.rect(r, 1.0, fill, s);
    };
    let none = Color32::TRANSPARENT;
    let metal = copper.gamma_multiply(0.45);
    let humps = |x0: f32, x1: f32, y: f32, n: usize| {
        let r = (x1 - x0) / n as f32 / 2.0;
        let v: Vec<[f32; 2]> = (0..=n * 10)
            .map(|i| {
                let (k, t) = (
                    (i / 10).min(n - 1),
                    if i == n * 10 {
                        1.0
                    } else {
                        (i % 10) as f32 / 10.0
                    },
                );
                let a = std::f32::consts::PI * t;
                [
                    x0 + r * (2 * k + 1) as f32 - r * a.cos(),
                    y - 1.1 * r * a.sin(),
                ]
            })
            .collect();
        line(&v);
    };
    match q.kind {
        Kind::Port => {
            let v = [
                [-0.4, 0.0],
                [-0.9, -0.55],
                [-2.5, -0.55],
                [-2.5, 0.55],
                [-0.9, 0.55],
            ];
            let v = v.iter().map(|q| at(q[0], q[1])).collect();
            p.add(egui::Shape::closed_line(v, s));
            line(&[[-0.4, 0.0], [0.0, 0.0]]);
        }
        Kind::PortPair => {
            block([-2.5, -0.5], [-0.7, 2.5], none);
            for (y, plus) in [(0.0, true), (2.0, false)] {
                line(&[[-0.7, y], [0.0, y]]);
                line(&[[-1.9, y], [-1.3, y]]);
                if plus {
                    line(&[[-1.6, y - 0.3], [-1.6, y + 0.3]]);
                }
            }
        }
        Kind::Ground => {
            line(&[[0.0, 0.0], [0.0, 0.8]]);
            for (i, w) in [0.7, 0.45, 0.2].into_iter().enumerate() {
                let y = 0.8 + 0.3 * i as f32;
                line(&[[-w, y], [w, y]]);
            }
        }
        Kind::R => {
            let mut v = vec![[0.0, 0.0], [1.0, 0.0]];
            v.extend((0..6).map(|i| [1.17 + i as f32 / 3.0, if i % 2 == 0 { -0.5 } else { 0.5 }]));
            v.extend([[3.0, 0.0], [4.0, 0.0]]);
            line(&v);
        }
        Kind::L => {
            line(&[[0.0, 0.0], [0.8, 0.0]]);
            humps(0.8, 3.2, 0.0, 4);
            line(&[[3.2, 0.0], [4.0, 0.0]]);
        }
        Kind::C => {
            line(&[[0.0, 0.0], [1.8, 0.0]]);
            line(&[[1.8, -0.7], [1.8, 0.7]]);
            line(&[[2.2, -0.7], [2.2, 0.7]]);
            line(&[[2.2, 0.0], [4.0, 0.0]]);
        }
        Kind::Line => {
            line(&[[0.0, 0.0], [0.5, 0.0]]);
            block([0.5, -0.4], [3.5, 0.4], none);
            line(&[[3.5, 0.0], [4.0, 0.0]]);
        }
        Kind::Strip => block([0.0, -0.4], [4.0, 0.4], metal),
        Kind::Stub => block([0.0, -0.4], [3.2, 0.4], metal),
        Kind::Via => {
            line(&[[0.0, 0.0], [0.5, 0.0]]);
            p.circle(at(1.0, 0.0), 0.5 * z, metal, s);
            p.circle_stroke(at(1.0, 0.0), 0.22 * z, s);
            line(&[[1.5, 0.0], [1.8, 0.0]]);
            for (i, w) in [0.6, 0.35].into_iter().enumerate() {
                let x = 1.8 + 0.3 * i as f32;
                line(&[[x, -w], [x, w]]);
            }
        }
        Kind::Pair | Kind::StripPair => {
            let fill = if q.kind == Kind::Pair { none } else { metal };
            for y in [0.0, 2.0] {
                line(&[[0.0, y], [0.8, y]]);
                line(&[[5.2, y], [6.0, y]]);
                let m = if y == 0.0 { 0.85 } else { 1.15 };
                line(&[[0.8, y], [0.8, m]]);
                line(&[[5.2, y], [5.2, m]]);
            }
            block([0.5, 0.3], [5.5, 0.85], fill);
            block([0.5, 1.15], [5.5, 1.7], fill);
        }
        Kind::Coil => {
            for (x0, x1, side) in [(0.0, 1.3, -1.0), (4.0, 2.7, 1.0)] {
                line(&[[x0, 0.0], [x1, 0.0], [x1, 0.4]]);
                line(&[[x1, 3.6], [x1, 4.0], [x0, 4.0]]);
                let v: Vec<[f32; 2]> = (0..=40)
                    .map(|i| {
                        let t = (i % 10) as f32 / 10.0;
                        let k = (i / 10) as f32;
                        let a = std::f32::consts::PI * t;
                        [
                            x1 - side * 0.45 * a.sin(),
                            0.4 + 0.8 * (k + (1.0 - a.cos()) / 2.0),
                        ]
                    })
                    .collect();
                line(&v);
            }
        }
        Kind::Amp => {
            line(&[[0.0, 0.0], [0.8, 0.0]]);
            line(&[[3.4, 0.0], [4.0, 0.0]]);
            line(&[[0.8, -1.3], [3.4, 0.0], [0.8, 1.3], [0.8, -1.3]]);
        }
        Kind::File => {
            let pins = q.pins();
            let h = pins.iter().map(|q| q[1]).max().unwrap_or(0) as f32;
            block([0.8, -1.0], [5.2, h + 1.0], none);
            for (i, k) in pins.iter().enumerate() {
                let (x, y) = (k[0] as f32, k[1] as f32);
                let e = if x < 3.0 { 0.8 } else { 5.2 };
                line(&[[x, y], [e, y]]);
                let f = egui::FontId::proportional((0.8 * z).clamp(8.0, 14.0));
                let t = if x < 3.0 { 1.4 } else { 4.6 };
                p.text(at(t, y), egui::Align2::CENTER_CENTER, i + 1, f, c);
            }
        }
    }
}

/// A round step for about `n` lines over `d`.
fn round(d: f64, n: f64) -> f64 {
    let r = d / n;
    let e = 10f64.powf(r.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|k| k * e)
        .find(|s| *s >= r * 0.999)
        .unwrap_or(e)
}

/// One chart for each unit there is.
fn charts(ui: &mut egui::Ui, c: &Circuit, p: &[Point], y: Option<&Yield>) {
    let mut units: Vec<(&str, bool)> = Vec::new();
    // (Phase and other degrees go together; K and µ too.)
    for m in &c.plots {
        let u = (m.unit(), m.text.to_ascii_lowercase().contains("mag"));
        if !units.contains(&u) {
            units.push(u);
        }
    }
    if units.is_empty() {
        ui.weak("Nothing to draw: name a curve under Goals and curves.");
    }
    let h = if units.len() > 1 { 190.0 } else { 290.0 };
    for (u, mag) in units {
        let of: Vec<usize> = (0..c.plots.len())
            .filter(|i| {
                let t = &c.plots[*i];
                (t.unit(), t.text.to_ascii_lowercase().contains("mag")) == (u, mag)
            })
            .collect();
        chart(ui, c, p, y, &of, u, h);
    }
}

fn chart(
    ui: &mut egui::Ui,
    c: &Circuit,
    p: &[Point],
    y: Option<&Yield>,
    of: &[usize],
    unit: &str,
    h: f32,
) {
    let curves: Vec<Vec<f64>> = (of.iter())
        .map(|i| p.iter().map(|p| c.plots[*i].of(p)).collect())
        .collect();
    let floor = if unit == "dB" {
        -60.0
    } else {
        f64::NEG_INFINITY
    };
    let (mut lo, mut hi) = (curves.iter().flatten())
        .filter(|v| v.is_finite())
        .fold((f64::MAX, f64::MIN), |a, v| {
            (a.0.min(v.max(floor)), a.1.max(*v))
        });
    // The goals' lines are in the picture too.
    let goals: Vec<(&Goal, f64)> = (c.goals.iter())
        .filter(|g| {
            of.iter()
                .any(|i| c.plots[*i].text.eq_ignore_ascii_case(&g.what.text))
        })
        .map(|g| {
            let (Want::Above(v) | Want::Below(v) | Want::Near(v, _)) = g.want;
            (g, v)
        })
        .collect();
    for (_, v) in &goals {
        (lo, hi) = (lo.min(*v), hi.max(*v));
    }
    if lo > hi {
        (lo, hi) = (0.0, 1.0);
    }
    if unit == "dB" && hi <= 0.5 {
        hi = 0.0;
    }
    let s = round((hi - lo).max(1e-3), 5.0);
    let (lo, hi) = ((lo / s).floor() * s, (hi / s).ceil() * s);
    let (lo, hi) = if hi - lo < s {
        (lo - s, hi + s)
    } else {
        (lo, hi)
    };
    let (rect, at) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::hover());
    let r = egui::Rect::from_min_max(
        rect.min + egui::vec2(40.0, 24.0),
        rect.max - egui::vec2(12.0, 20.0),
    );
    let q = ui.painter_at(rect);
    let clip = ui.painter_at(r.expand(1.0));
    let v = ui.visuals();
    let (grid, weak) = (
        Stroke::new(
            1.0_f32,
            v.widgets.noninteractive.bg_stroke.color.gamma_multiply(0.7),
        ),
        v.weak_text_color(),
    );
    let font = egui::FontId::proportional(11.0);
    let span = (c.hi - c.lo).max(1e-9);
    let x = |f: f64| r.left() + r.width() * ((f - c.lo) / span) as f32;
    let t = |v: f64| r.bottom() - r.height() * ((v - lo) / (hi - lo)) as f32;
    let mut k = lo;
    while k <= hi + s * 0.01 {
        q.line_segment(
            [egui::pos2(r.left(), t(k)), egui::pos2(r.right(), t(k))],
            grid,
        );
        q.text(
            egui::pos2(r.left() - 5.0, t(k)),
            egui::Align2::RIGHT_CENTER,
            short(k + 0.0),
            font.clone(),
            weak,
        );
        k += s;
    }
    let fs = round(span, 7.0);
    let mut f = (c.lo / fs).ceil() * fs;
    while f <= c.hi + fs * 0.001 {
        q.text(
            egui::pos2(x(f), r.bottom() + 3.0),
            egui::Align2::CENTER_TOP,
            short(f),
            font.clone(),
            weak,
        );
        f += fs;
    }
    q.text(
        rect.right_bottom() - egui::vec2(2.0, 18.0),
        egui::Align2::RIGHT_BOTTOM,
        "GHz",
        font.clone(),
        weak,
    );
    // What is not wanted, hatched away from the line.
    for (g, v) in goals {
        let n = of
            .iter()
            .position(|i| c.plots[*i].text.eq_ignore_ascii_case(&g.what.text))
            .unwrap_or(0);
        let col = COLORS[n % COLORS.len()];
        let (a, b) = (x(g.lo.max(c.lo)), x(g.hi.min(c.hi)).max(x(g.lo) + 2.0));
        let (y0, y1) = match g.want {
            Want::Above(_) => (t(v), t(v) + 9.0),
            Want::Below(_) => (t(v) - 9.0, t(v)),
            Want::Near(_, d) => (t(v + d), t(v - d)),
        };
        let area = egui::Rect::from_min_max(egui::pos2(a, y0), egui::pos2(b, y1));
        clip.rect_filled(area, 0.0, col.gamma_multiply(0.22));
        clip.line_segment(
            [egui::pos2(a, t(v)), egui::pos2(b, t(v))],
            Stroke::new(1.5_f32, col),
        );
    }
    if let Some(y) = y {
        for (n, i) in of.iter().enumerate() {
            let Some(b) = y.bands.get(*i) else { continue };
            let col = COLORS[n % COLORS.len()].gamma_multiply(0.18);
            // (As one mesh: slivers drawn one by one leave hairs.)
            let mut m = egui::Mesh::default();
            for (k, (b, f)) in b.iter().zip(&y.fs).enumerate() {
                m.colored_vertex(egui::pos2(x(*f), t(b[0])), col);
                m.colored_vertex(egui::pos2(x(*f), t(b[1])), col);
                let k = 2 * k as u32;
                if k > 0 {
                    m.add_triangle(k - 2, k - 1, k);
                    m.add_triangle(k - 1, k, k + 1);
                }
            }
            clip.add(egui::Shape::mesh(m));
        }
    }
    let mut key = egui::pos2(r.left(), rect.top() + 4.0);
    for (n, (i, v)) in of.iter().zip(&curves).enumerate() {
        let col = COLORS[n % COLORS.len()];
        // A phase that turns over is not joined across.
        let mut run: Vec<Pos2> = Vec::new();
        let turn = c.plots[*i].unit() == "°";
        let mut last = f64::NAN;
        for (p, v) in p.iter().zip(v) {
            if !v.is_finite() || (turn && (v - last).abs() > 180.0) {
                clip.add(egui::Shape::line(
                    std::mem::take(&mut run),
                    Stroke::new(1.9_f32, col),
                ));
            }
            if v.is_finite() {
                run.push(egui::pos2(x(p.f), t(*v)));
            }
            last = *v;
        }
        clip.add(egui::Shape::line(run, Stroke::new(1.9_f32, col)));
        q.line_segment(
            [key + egui::vec2(0.0, 7.0), key + egui::vec2(14.0, 7.0)],
            Stroke::new(2.5_f32, col),
        );
        let name = &c.plots[*i].text;
        let big = egui::FontId::proportional(12.0);
        let w = q.text(
            key + egui::vec2(18.0, 0.0),
            egui::Align2::LEFT_TOP,
            name,
            big,
            ui.visuals().text_color(),
        );
        key.x = w.right() + 14.0;
    }
    if y.is_some() {
        q.text(
            egui::pos2(r.right(), key.y),
            egui::Align2::RIGHT_TOP,
            "band: nine in ten made",
            font.clone(),
            weak,
        );
    }
    if let Some(m) = at.hover_pos().filter(|m| r.contains(*m)) {
        let g = c.lo + span * f64::from((m.x - r.left()) / r.width());
        let k = (0..p.len()).min_by(|a, b| (p[*a].f - g).abs().total_cmp(&(p[*b].f - g).abs()));
        let Some(k) = k else { return };
        q.line_segment(
            [
                egui::pos2(x(p[k].f), r.top()),
                egui::pos2(x(p[k].f), r.bottom()),
            ],
            Stroke::new(1.0_f32, weak),
        );
        let mut say = format!("{:.4} GHz", p[k].f);
        for (n, (i, v)) in of.iter().zip(&curves).enumerate() {
            q.circle_filled(
                egui::pos2(x(p[k].f), t(v[k])),
                3.5,
                COLORS[n % COLORS.len()],
            );
            say += &format!("\n{}: {:.3} {unit}", c.plots[*i].text, v[k]);
        }
        at.on_hover_text_at_pointer(say);
    }
}

fn smith(ui: &mut egui::Ui, p: &[Point]) {
    let (q, c, r) = smith_paper(ui);
    let Some(n) = p.first().map(|p| p.n) else {
        return;
    };
    let to = |g: trace_core::loadpull::c64| Pos2::new(c.x + g.re as f32 * r, c.y - g.im as f32 * r);
    for i in 1..=n {
        let col = COLORS[(i - 1) % COLORS.len()];
        let v: Vec<Pos2> = p.iter().map(|p| to(p.s(i, i))).collect();
        q.circle_filled(v[0], 3.5, col);
        q.add(egui::Shape::line(v, Stroke::new(1.9_f32, col)));
    }
    ui.horizontal_wrapped(|ui| {
        for i in 1..=n {
            ui.colored_label(COLORS[(i - 1) % COLORS.len()], format!("S{i}{i}"));
        }
        ui.weak("The dot is the lowest frequency.");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A part that is moved stays joined, and is where it was once it is back.
    #[test]
    fn moved_and_still_joined() {
        for (n, _, t) in EXAMPLES {
            let mut c = Circuit::parse(t, None).unwrap();
            c.join();
            for i in 0..c.parts.len() {
                for by in [[1, 0], [-1, 0], [0, 1], [0, -1], [2, 3], [-2, 1]] {
                    let m = RfCircuitWindow::moved(&c, i, by);
                    assert!(same_joints(&c, &m), "{n}: {} by {by:?}", c.parts[i].name);
                }
            }
            assert_eq!(RfCircuitWindow::moved(&c, 0, [0, 0]).parts, c.parts);
        }
    }
}
