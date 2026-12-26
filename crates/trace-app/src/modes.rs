//! Application modes for the board (Place, Route, Planes, Review): each
//! brings the copper, parts or pours its job needs forward and quietens
//! the rest, with its own commands a click away. And the command search
//! (Ctrl+K): every menu command, part and net by name.

use crate::scene::Slot;
use crate::App;
use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense, Stroke};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Place,
    Route,
    Planes,
    Review,
}

/// How strongly each kind of thing is drawn, 0 (as the board) to 1.
#[derive(Clone, Copy)]
pub struct Look {
    pub active: f32,
    pub copper: f32,
    pub pour_active: f32,
    pub pour: f32,
    /// Pads and vias.
    pub pins: f32,
    pub silk: f32,
    pub mech: f32,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Place, Mode::Route, Mode::Planes, Mode::Review];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Place => "Place",
            Mode::Route => "Route",
            Mode::Planes => "Planes",
            Mode::Review => "Review",
        }
    }

    fn tip(self) -> &'static str {
        match self {
            Mode::Place => "Parts, pins and silkscreen stand out; tracks and pours recede",
            Mode::Route => {
                "The current layer stands out; other layers recede, pours are a faint tint"
            }
            Mode::Planes => "The current layer's pours stand out; tracks recede",
            Mode::Review => "Every layer near full strength, to look the whole board over",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Mode::Place => "place",
            Mode::Route => "route",
            Mode::Planes => "planes",
            Mode::Review => "review",
        }
    }

    pub fn from_key(k: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.key() == k)
    }

    pub fn look(self) -> Look {
        let l = |active, copper, pour_active, pour, pins, silk, mech| Look {
            active,
            copper,
            pour_active,
            pour,
            pins,
            silk,
            mech,
        };
        match self {
            Mode::Place => l(0.40, 0.16, 0.10, 0.04, 0.95, 0.95, 0.40),
            Mode::Route => l(1.00, 0.42, 0.20, 0.07, 0.90, 0.38, 0.22),
            Mode::Planes => l(0.75, 0.16, 0.50, 0.12, 0.70, 0.22, 0.18),
            Mode::Review => l(0.95, 0.70, 0.30, 0.14, 0.90, 0.60, 0.35),
        }
    }

    /// The menu commands put on the mode's strip.
    fn commands(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Mode::Place => &[
                ("Place", "Component…"),
                ("Edit", "Rotate selection 90°"),
                ("Edit", "Array…"),
                ("Edit", "Make union"),
                ("Edit", "Part labels…"),
                ("Design", "Copy block layout (reuse)…"),
                ("Tools", "3D clearance…"),
            ],
            Mode::Route => &[
                ("Route", "Interactive routing"),
                ("Route", "Interactive differential pair routing"),
                ("Route", "Fanout…"),
                ("View", "Differential pairs table"),
                ("Route", "Auto route…"),
                ("Route", "Gloss…"),
                ("Place", "Teardrops…"),
            ],
            Mode::Planes => &[
                ("Place", "Polygon pour, region, keepout, cutout"),
                ("Place", "Polygon Manager…"),
                ("Place", "Via stitching and fences…"),
                ("Place", "Keepout region"),
                ("Place", "Board cutout"),
                ("Place", "Board step"),
            ],
            Mode::Review => &[
                ("Tools", "Walk through the problems"),
                ("Reports", "Before and after"),
                ("Reports", "Return current"),
                ("Reports", "Return current: worst places…"),
                ("Tools", "Design Rule Check…"),
                ("Tools", "Rules and Violations"),
                ("Tools", "Impedance check…"),
                ("Tools", "EMI check…"),
                ("Reports", "Board information"),
                ("Place", "Test points…"),
            ],
        }
    }
}

/// A menu command, as the menus gave it.
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: String,
    pub label: String,
    pub key: String,
    pub tip: String,
    pub on: bool,
}

/// While set, the menus are read instead of drawn (`menus::item`).
#[derive(Default)]
pub struct Harvest {
    pub path: Vec<String>,
    pub found: Vec<Entry>,
    /// The command to run: its item answers as if clicked.
    pub run: Option<(String, String)>,
}

thread_local! {
    pub static HARVEST: std::cell::RefCell<Option<Harvest>> = const { std::cell::RefCell::new(None) };
}

#[derive(Clone)]
enum Hit {
    Command(Entry),
    Part(String, String),
    Net(u32, String),
}

#[derive(Default)]
pub struct Search {
    pub open: bool,
    pub text: String,
    at: usize,
    all: Vec<Entry>,
    /// Commands run lately, newest first.
    recent: Vec<(String, String)>,
    fresh: bool,
}

/// How well `text` answers `query`: every word must appear; earlier and
/// at a word's start is better. None when one is missing.
pub fn score(query: &str, text: &str) -> Option<i32> {
    let t = text.to_lowercase();
    let mut s = 0;
    for w in query.to_lowercase().split_whitespace() {
        let i = t.find(w)?;
        let start = i == 0 || !t[..i].ends_with(char::is_alphanumeric);
        s += if i == 0 { 30 } else { 0 } + if start { 20 } else { 0 } - (i as i32).min(15);
    }
    Some(s - t.chars().count() as i32 / 4)
}

impl App {
    /// Reads every menu command, or runs one.
    fn read_menus(&mut self, ctx: &egui::Context, run: Option<(String, String)>) -> Vec<Entry> {
        HARVEST.with(|h| {
            *h.borrow_mut() = Some(Harvest {
                run,
                ..Harvest::default()
            })
        });
        egui::Area::new(egui::Id::new("menu_harvest"))
            .order(egui::Order::Background)
            .fixed_pos(egui::pos2(0.0, 0.0))
            .interactable(false)
            .show(ctx, |ui| {
                ui.set_invisible();
                self.menus(ui, ctx);
            });
        HARVEST
            .with(|h| h.borrow_mut().take())
            .map_or(Vec::new(), |h| h.found)
    }

    /// Runs a menu command by its menu's path and its name.
    pub(crate) fn run_menu(&mut self, ctx: &egui::Context, path: &str, label: &str) {
        self.read_menus(ctx, Some((path.into(), label.into())));
        let id = (path.to_string(), label.to_string());
        self.finder.recent.retain(|r| *r != id);
        self.finder.recent.insert(0, id);
        self.finder.recent.truncate(8);
    }

    pub(crate) fn open_search(&mut self) {
        self.finder.open = true;
        self.finder.fresh = true;
        self.finder.text.clear();
        self.finder.at = 0;
    }

    /// The search field in the tool bar, which opens the search.
    pub(crate) fn search_box(&mut self, ui: &mut egui::Ui) {
        let (r, resp) = ui.allocate_exact_size(egui::vec2(270.0, 24.0), Sense::click());
        let edge = if resp.hovered() { 95 } else { 62 };
        let p = ui.painter();
        p.rect(
            r,
            6.0,
            Color32::from_rgb(24, 26, 31),
            Stroke::new(1.0_f32, Color32::from_gray(edge)),
        );
        let grey = Color32::from_gray(140);
        let f = FontId::proportional(12.5);
        let mid = r.center().y;
        p.text(
            egui::pos2(r.left() + 10.0, mid),
            Align2::LEFT_CENTER,
            "Search commands, parts, nets",
            f.clone(),
            grey,
        );
        p.text(
            egui::pos2(r.right() - 8.0, mid),
            Align2::RIGHT_CENTER,
            "Ctrl+K",
            f,
            grey,
        );
        if resp.clicked() {
            self.open_search();
        }
    }

    fn hits(&self) -> Vec<Hit> {
        let q = self.finder.text.trim();
        if q.is_empty() {
            let mut v: Vec<Hit> = Vec::new();
            for (p, l) in &self.finder.recent {
                let e = self
                    .finder
                    .all
                    .iter()
                    .find(|e| e.path == *p && e.label == *l);
                v.extend(e.cloned().map(Hit::Command));
            }
            return v;
        }
        let mut v: Vec<(i32, Hit)> = Vec::new();
        for e in &self.finder.all {
            let s = score(q, &e.label)
                .map(|s| s + 40)
                .or_else(|| score(q, &format!("{} {} {}", e.label, e.path, e.tip)).map(|s| s - 20));
            if let Some(s) = s {
                v.push((s - if e.on { 0 } else { 60 }, Hit::Command(e.clone())));
            }
        }
        if let Some(scene) = &self.scene {
            for c in &scene.board.components {
                // An exact designator goes first.
                if let Some(s) = score(q, &c.designator) {
                    let exact = c.designator.eq_ignore_ascii_case(q);
                    let s = s + if exact { 200 } else { 0 };
                    v.push((s, Hit::Part(c.designator.clone(), c.footprint.clone())));
                }
            }
            for (i, n) in scene.board.nets.iter().enumerate() {
                if let Some(s) = score(q, &n.name) {
                    let s = s + if n.name.eq_ignore_ascii_case(q) {
                        190
                    } else {
                        0
                    };
                    v.push((s, Hit::Net(i as u32, n.name.clone())));
                }
            }
        }
        v.sort_by_key(|h| -h.0);
        v.into_iter().take(12).map(|h| h.1).collect()
    }

    /// The command search window; Ctrl+K opens and closes it.
    pub(crate) fn search_window(&mut self, ctx: &egui::Context) {
        let key = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K);
        if ctx.input_mut(|i| i.consume_shortcut(&key)) {
            if self.finder.open {
                self.finder.open = false;
            } else {
                self.open_search();
            }
        }
        if !self.finder.open {
            return;
        }
        if std::mem::take(&mut self.finder.fresh) {
            self.finder.all = self.read_menus(ctx, None);
        }
        let (up, down, enter, esc) = ctx.input_mut(|i| {
            let m = egui::Modifiers::NONE;
            (
                i.consume_key(m, egui::Key::ArrowUp),
                i.consume_key(m, egui::Key::ArrowDown),
                i.consume_key(m, egui::Key::Enter),
                i.consume_key(m, egui::Key::Escape),
            )
        });
        let hits = self.hits();
        let n = hits.len();
        if down && n > 0 {
            self.finder.at = (self.finder.at + 1) % n;
        }
        if up && n > 0 {
            self.finder.at = (self.finder.at + n - 1) % n;
        }
        self.finder.at = self.finder.at.min(n.saturating_sub(1));
        let mut chosen = enter.then_some(self.finder.at).filter(|&i| i < n);
        let mut close = esc;
        let wide = 560.0;
        let screen = ctx.screen_rect();
        let shown = egui::Window::new("command_search")
            .title_bar(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(
                screen.center().x - wide / 2.0,
                screen.top() + 90.0,
            ))
            .fixed_size([wide, 420.0])
            .show(ctx, |ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.finder.text)
                        .font(FontId::proportional(17.0))
                        .margin(egui::Margin::symmetric(10.0, 8.0))
                        .desired_width(f32::INFINITY)
                        .hint_text("A command, a part (U5) or a net (GND)"),
                );
                if r.changed() {
                    self.finder.at = 0;
                }
                r.request_focus();
                ui.add_space(4.0);
                if n == 0 {
                    ui.label(
                        RichText::new(if self.finder.text.trim().is_empty() {
                            "Type a few letters. Arrows choose, Enter runs, Esc closes."
                        } else {
                            "Nothing by that name."
                        })
                        .weak(),
                    );
                }
                for (i, h) in hits.iter().enumerate() {
                    let (name, about, key, on) = match h {
                        Hit::Command(e) => (e.label.clone(), e.path.clone(), e.key.clone(), e.on),
                        Hit::Part(d, f) => (d.clone(), format!("Part  {f}"), String::new(), true),
                        Hit::Net(_, n) => (n.clone(), "Net".into(), String::new(), true),
                    };
                    let (r, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 27.0),
                        Sense::click(),
                    );
                    let p = ui.painter();
                    if i == self.finder.at {
                        p.rect_filled(r, 5.0, crate::studio::ACCENT.linear_multiply(0.45));
                    } else if resp.hovered() {
                        p.rect_filled(r, 5.0, Color32::from_gray(48));
                    }
                    let (bright, dull) = if on { (240, 150) } else { (115, 95) };
                    let y = r.center().y;
                    let t = p.text(
                        egui::pos2(r.left() + 10.0, y),
                        Align2::LEFT_CENTER,
                        name,
                        FontId::proportional(14.0),
                        Color32::from_gray(bright),
                    );
                    let small = FontId::proportional(12.0);
                    p.text(
                        egui::pos2(t.right() + 12.0, y),
                        Align2::LEFT_CENTER,
                        about,
                        small.clone(),
                        Color32::from_gray(dull),
                    );
                    let grey = Color32::from_gray(dull);
                    p.text(
                        egui::pos2(r.right() - 10.0, y),
                        Align2::RIGHT_CENTER,
                        key,
                        small,
                        grey,
                    );
                    let resp = match h {
                        Hit::Command(e) if !e.tip.is_empty() => resp.on_hover_text(&e.tip),
                        _ => resp,
                    };
                    if resp.clicked() {
                        chosen = Some(i);
                    }
                }
            });
        if let Some(w) = shown {
            let out = ctx.input(|i| {
                i.pointer.any_pressed()
                    && (i.pointer.interact_pos()).is_some_and(|p| !w.response.rect.contains(p))
            });
            close |= out;
        }
        if let Some(h) = chosen.and_then(|i| hits.get(i)) {
            match h {
                Hit::Command(e) if e.on => self.run_menu(ctx, &e.path, &e.label),
                // Greyed: there is nothing for it to work on now.
                Hit::Command(_) => return,
                Hit::Part(d, _) => {
                    self.go_board();
                    self.select_part(d, true);
                }
                Hit::Net(n, _) => {
                    self.go_board();
                    self.select_net(*n, true);
                }
            }
            close = true;
        }
        if close {
            self.finder.open = false;
        }
    }

    /// The strip over the board: the modes, then the mode's commands.
    pub(crate) fn mode_strip(&mut self, ui: &mut egui::Ui) {
        let mut run = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for m in Mode::ALL {
                let on = self.studio.mode == m;
                let text = RichText::new(m.label()).size(13.0);
                let b = egui::Button::new(if on {
                    text.strong().color(Color32::WHITE)
                } else {
                    text.color(Color32::from_gray(165))
                })
                .fill(if on {
                    crate::studio::ACCENT.linear_multiply(0.7)
                } else {
                    Color32::TRANSPARENT
                })
                .stroke(Stroke::NONE)
                .rounding(5.0)
                .min_size(egui::vec2(62.0, 23.0));
                if ui.add(b).on_hover_text(m.tip()).clicked() {
                    self.studio.mode = m;
                }
            }
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);
            for (path, label) in self.studio.mode.commands() {
                let short = match *label {
                    "Interactive routing" => "Track",
                    "Interactive differential pair routing" => "Pair",
                    "Differential pairs table" => "Pairs table",
                    "Polygon pour, region, keepout, cutout" => "Pour",
                    "Walk through the problems" => "Walk problems",
                    "Rotate selection 90°" => "Turn 90°",
                    "Copy block layout (reuse)…" => "Reuse layout",
                    l => l.trim_end_matches('…'),
                };
                let b = egui::Button::new(RichText::new(short).size(12.5)).rounding(5.0);
                if ui.add(b).clicked() {
                    run = Some((*path, *label));
                }
            }
        });
        if let Some((p, l)) = run {
            let ctx = ui.ctx().clone();
            self.run_menu(&ctx, p, l);
        }
    }
}

/// The net lens: what the copper at `p` is, for the card by the cursor
/// (the net, then a line each).
pub fn lens(
    scene: &crate::scene::Scene,
    stack: &trace_core::Stackup,
    [x, y]: [f32; 2],
    tol: f32,
    active: Slot,
    mm: bool,
) -> Option<Vec<String>> {
    use crate::scene::Source;
    let b = &scene.board;
    let g = &b.geometry;
    let len = |v: f64| {
        if mm {
            format!("{:.3} mm", v * 0.0254)
        } else {
            format!("{v:.1} mil")
        }
    };
    let layer = |k: u8| {
        (scene.layers.iter())
            .find(|l| l.slot == Slot::Copper(k))
            .map_or(String::new(), |l| l.name.clone())
    };
    // As the eye finds it: the current layer's copper, its pour, then
    // what lies under them.
    let prim = |on| scene.pick(x, y, tol, active, on).map(Ok);
    let fill = |on| scene.pick_fill(x, y, active, on).map(Err);
    let under = prim(true)
        .or_else(|| fill(true))
        .or_else(|| prim(false))
        .or_else(|| fill(false))?;
    let (id, slot) = match under {
        Ok(i) => (scene.prims[i].net, scene.prims[i].slot),
        Err(f) => (scene.fills[f].net, scene.fills[f].slot),
    };
    let net = id.and_then(|n| b.nets.get(n as usize));
    let mut out = vec![net.map_or("No net".to_string(), |n| n.name.clone())];
    let track = |w: f64, slot: Slot, out: &mut Vec<String>| {
        let Slot::Copper(k) = slot else { return };
        out.push(format!("Track {} wide on {}", len(w), layer(k)));
        let z = (trace_core::impedance::layer_geometry(stack).iter())
            .find(|l| l.copper == k)
            .map(|l| l.z0(w))
            .filter(|z| z.is_finite() && *z > 1.0);
        if let Some(z) = z {
            out.push(format!("About {z:.0} ohm over a plane"));
        }
    };
    match under.map(|i| scene.prims[i].source) {
        Err(_) => {
            if let Slot::Copper(k) = slot {
                out.push(format!("Pour on {}", layer(k)));
            }
        }
        Ok(Source::Track(t)) => track(g.tracks.get(t)?.width.mil(), slot, &mut out),
        Ok(Source::Arc(a)) => track(g.arcs.get(a)?.width.mil(), slot, &mut out),
        Ok(Source::Via(v)) => {
            let v = g.vias.get(v)?;
            let (a, z) = (v.from_layer.min(v.to_layer), v.from_layer.max(v.to_layer));
            out.push(format!(
                "Via {}, hole {}",
                len(v.diameter.mil()),
                len(v.hole.mil())
            ));
            out.push(format!("{} to {}", layer(a), layer(z)));
        }
        Ok(Source::Pad(k)) => {
            let k = g.pads.get(k)?;
            let part = (k.component)
                .and_then(|c| b.components.get(c as usize))
                .map_or(String::new(), |c| format!("{}.", c.designator));
            out.push(format!(
                "Pad {part}{}, {} by {}",
                k.name,
                len(k.size_x.mil()),
                len(k.size_y.mil())
            ));
        }
    }
    if let (Some(n), Some(id)) = (net, id) {
        out.push(format!(
            "Net: {} long, {} pads, {} vias",
            len(b.net_length(id).mil()),
            n.pads,
            n.vias
        ));
        if n.pieces > 1 {
            out.push(format!("Not finished: in {} pieces", n.pieces));
        }
    }
    Some(out)
}

/// The design rules broken by what is at `p`, for the lens: two in full,
/// the rest counted.
pub fn faults(
    scene: &crate::scene::Scene,
    list: &[trace_core::drc::Violation],
    [x, y]: [f32; 2],
    tol: f32,
) -> Vec<(String, Color32)> {
    use crate::scene::Source;
    use trace_core::drc::Item;
    if list.is_empty() {
        return Vec::new();
    }
    let at: Vec<_> = (scene.prims.iter())
        .filter(|p| p.geom.distance(x, y) <= tol)
        .filter(|p| scene.layer_visible(p.slot))
        .collect();
    let on = |it: &Item| {
        at.iter().any(|p| match *it {
            Item::Track(i) => p.source == Source::Track(i),
            Item::Arc(i) => p.source == Source::Arc(i),
            Item::Via(i) => p.source == Source::Via(i),
            Item::Pad(i) => p.source == Source::Pad(i),
            Item::Part(c) => p.component == Some(c as u32),
            _ => false,
        })
    };
    let near = |v: &trace_core::drc::Violation| {
        (v.at[0] as f32 - x).hypot(v.at[1] as f32 - y) <= 2.0 * tol
    };
    let shown = |v: &trace_core::drc::Violation| {
        v.layer.is_none_or(|l| scene.layer_visible(Slot::Copper(l)))
    };
    let hit: Vec<_> = (list.iter())
        .filter(|v| shown(v) && (near(v) || v.items.iter().flatten().any(on)))
        .collect();
    let mut out = Vec::new();
    for v in hit.iter().take(2) {
        out.push((format!("Rule broken: {}", v.kind.label()), BAD));
        // Long sentences in lines the card can hold.
        let text = trace_core::drc::describe(&scene.board, v);
        let mut line = String::new();
        for w in text.split(' ') {
            if !line.is_empty() && line.chars().count() + w.chars().count() > 58 {
                out.push((std::mem::take(&mut line), QUIET));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line += w;
        }
        out.push((line, QUIET));
    }
    if hit.len() > 2 {
        out.push((format!("and {} more", hit.len() - 2), QUIET));
    }
    out
}

/// The lens's lines in their colours.
pub fn lens_colours(lines: Vec<String>) -> Vec<(String, Color32)> {
    (lines.into_iter().enumerate())
        .map(|(i, l)| {
            let c = match i {
                0 => Color32::WHITE,
                _ if l.starts_with("Not finished") => WARN,
                _ => QUIET,
            };
            (l, c)
        })
        .collect()
}

pub const WARN: Color32 = Color32::from_rgb(255, 190, 90);
pub const GOOD: Color32 = Color32::from_rgb(110, 220, 140);
pub const BAD: Color32 = Color32::from_rgb(255, 120, 110);
pub const QUIET: Color32 = Color32::from_gray(195);

/// The card beside a part being moved: what the place does to its
/// connections.
pub fn pull_lines(name: &str, p: &crate::placing::Pull, mm: bool) -> Vec<(String, Color32)> {
    let len = |v: f64| {
        if mm {
            format!("{:.2} mm", v * 0.0254)
        } else {
            format!("{v:.0} mil")
        }
    };
    let d = p.now - p.was;
    let (word, c) = match d {
        d if d < -1.0 => ("shorter", GOOD),
        d if d > 1.0 => ("longer", BAD),
        _ => ("", QUIET),
    };
    let mut out = vec![
        (name.to_string(), Color32::WHITE),
        (format!("Connections {}", len(p.now)), QUIET),
    ];
    if !word.is_empty() {
        out.push((format!("{} {word} than before", len(d.abs())), c));
    }
    if let Some((k, l)) = p.turn {
        let times = ["", "", " twice", " three times"][k as usize];
        out.push((format!("Space{times} saves {}", len(p.now - l)), WARN));
    }
    out
}

/// A card beside the cursor, kept on the canvas.
pub fn lens_card(
    ui: &egui::Ui,
    shapes: &mut Vec<egui::Shape>,
    area: egui::Rect,
    at: egui::Pos2,
    lines: &[(String, Color32)],
) {
    card_at(ui, shapes, area, at, &[], lines);
}

/// Like [`lens_card`], in the corner by the cursor that is clearest of
/// `ways`: lines from the cursor, relative to it.
pub fn card_at(
    ui: &egui::Ui,
    shapes: &mut Vec<egui::Shape>,
    area: egui::Rect,
    at: egui::Pos2,
    ways: &[egui::Vec2],
    lines: &[(String, Color32)],
) {
    let galleys: Vec<_> = (lines.iter().enumerate())
        .map(|(i, (l, c))| {
            let size = if i == 0 { 14.0 } else { 12.5 };
            ui.fonts(|f| f.layout_no_wrap(l.clone(), FontId::proportional(size), *c))
        })
        .collect();
    let pad = 9.0;
    let w = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + 2.0 * pad;
    let h = galleys.iter().map(|g| g.size().y + 2.0).sum::<f32>() + 2.0 * pad;
    let place = |at: f32, size: f32, side: f32, lo: f32, hi: f32| {
        let (before, after) = (at - 20.0 - size, at + 20.0);
        if after + size > hi || (side < 0.0 && before >= lo) {
            before
        } else {
            after
        }
    };
    // How much of the ways the card would hide, by points along them.
    let hides = |r: &egui::Rect| {
        let on = |v: egui::Vec2| (0..=40).map(move |i| at + v * (i as f32 / 40.0));
        (ways.iter().flat_map(|v| on(*v)))
            .filter(|p| r.contains(*p))
            .count()
    };
    let r = [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)]
        .map(|(sx, sy)| {
            let x = place(at.x, w, sx, area.left(), area.right());
            let y = place(at.y, h, sy, area.top(), area.bottom());
            // Whole in a narrow view, if need be under the pointer.
            let x = x.min(area.right() - w).max(area.left());
            egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
        })
        .into_iter()
        .min_by_key(hides)
        .unwrap_or(egui::Rect::NOTHING);
    shapes.push(egui::Shape::rect_filled(
        r,
        7.0,
        Color32::from_rgba_unmultiplied(28, 31, 37, 242),
    ));
    let edge = Stroke::new(1.0_f32, crate::studio::ACCENT);
    shapes.push(egui::Shape::rect_stroke(r, 7.0, edge));
    let mut p = r.min + egui::vec2(pad, pad);
    for g in galleys {
        let h = g.size().y + 2.0;
        shapes.push(egui::Shape::galley(p, g, Color32::WHITE));
        p.y += h;
    }
}

/// `color` at strength `k` over the board, opaque: copper under copper
/// does not pile up into a pale wash.
pub fn strength(look: &Look, slot: Slot, active: bool) -> f32 {
    match slot {
        Slot::Copper(_) if active => look.active,
        Slot::Copper(_) => look.copper,
        Slot::Vias => look.pins,
        Slot::TopSilk | Slot::BottomSilk => look.silk,
        Slot::Keepout => 0.7,
        _ => look.mech,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_ranks_word_starts_first() {
        assert!(score("fan", "Fan out…") > score("fan", "Infant"));
        assert!(score("via st", "Stitch vias").is_some());
        assert_eq!(score("via xyz", "Stitch vias"), None);
        assert_eq!(Mode::from_key("route"), Some(Mode::Route));
        // The strips' commands are the menus' own.
        let menus = include_str!("menus.rs");
        for (_, l) in Mode::ALL.iter().flat_map(|m| m.commands()) {
            assert!(menus.contains(&format!("\"{l}\"")), "{l}");
        }
    }
}
