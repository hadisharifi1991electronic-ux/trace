//! The Allegro look for the PCB view (View > Allegro look): solid layer
//! colours on black, grid dots, Allegro's function keys (F2 fit, F10
//! grid, F11 / F12 zoom), a Find panel for what clicks pick, a command
//! line (`x 100 200`, `ix 50`, `zoom fit`, `done`, `oops`) and Done, Oops
//! and Cancel on the right-click menu while routing.

use crate::canvas::View;
use crate::{App, Tool};
use eframe::egui::{self, Color32, Pos2, RichText, Shape};

/// The command line's state.
#[derive(Default)]
pub struct Cmd {
    pub text: String,
    /// A plus or minus typed alone into the empty command line: the layer
    /// keys, taken by the board (true: the next layer down).
    pub layer_step: Option<bool>,
    /// A point typed (`x`, `ix`, `iy`), to be taken as a click on the
    /// board next frame.
    pub pick: Option<[f32; 2]>,
    /// The last point picked, for relative picks.
    pub last: Option<[f32; 2]>,
    /// What the last command said, and whether it was an error.
    pub said: Option<(String, bool)>,
    history: Vec<String>,
    back: usize,
}

/// What a stroke (Ctrl + right drag) asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stroke {
    /// A diagonal line: zoom to the box it spans (screen corners).
    ZoomBox([f32; 2], [f32; 2]),
    /// Z: zoom to fit.
    Fit,
    /// ^: undo (Allegro's oops).
    Undo,
    /// V: redo.
    Redo,
}

/// The strokes, as the directions they are drawn in (0 east, 1 north
/// east ... 7 south east, screen y down): what each runs through.
const STROKES: [(&[u8], &str); 3] = [(&[0, 5, 0], "Z"), (&[1, 7], "^"), (&[7, 1], "V")];

/// Reads a stroke: its path cut into runs of one of 8 directions (runs
/// under 12 px dropped, so a wobble is not a turn).
pub fn read_stroke(pts: &[[f32; 2]]) -> Option<Stroke> {
    let (first, last) = (*pts.first()?, *pts.last()?);
    let mut dirs: Vec<u8> = Vec::new();
    let mut from = first;
    for &p in pts {
        let (dx, dy) = (p[0] - from[0], p[1] - from[1]);
        if dx.hypot(dy) < 12.0 {
            continue;
        }
        let a = (-dy).atan2(dx).to_degrees().rem_euclid(360.0);
        let d = ((a + 22.5) / 45.0).floor() as u8 % 8;
        if dirs.last() != Some(&d) {
            dirs.push(d);
        }
        from = p;
    }
    // A run that is only a corner's rounding (one step between two
    // directions next to it) goes.
    let mut clean: Vec<u8> = Vec::new();
    for &d in &dirs {
        if clean.last() != Some(&d) {
            clean.push(d);
        }
    }
    if clean.len() == 1 && clean[0] % 2 == 1 {
        let (dx, dy) = (last[0] - first[0], last[1] - first[1]);
        return (dx.abs() > 20.0 && dy.abs() > 20.0).then_some(Stroke::ZoomBox(first, last));
    }
    let near = |a: u8, b: u8| {
        let d = (a as i8 - b as i8).rem_euclid(8);
        d == 0 || d == 1 || d == 7
    };
    for (shape, name) in STROKES {
        // Each of the shape's runs in order, a neighbouring direction
        // allowed, nothing else between.
        let mut k = 0;
        for &d in &clean {
            if k < shape.len() && d == shape[k] {
                k += 1;
            } else if !(k > 0 && near(d, shape[k - 1]) || k < shape.len() && near(d, shape[k])) {
                k = usize::MAX - 1;
                break;
            }
        }
        if k == shape.len() {
            return Some(match name {
                "Z" => Stroke::Fit,
                "^" => Stroke::Undo,
                _ => Stroke::Redo,
            });
        }
    }
    None
}

/// The background of the Allegro look.
pub const CANVAS: Color32 = Color32::from_rgb(10, 12, 15);
/// The bare board, which quieter layers fade towards.
pub const BOARD: [u8; 3] = [23, 27, 32];

/// A snap grid step from the command line: "5" or "5mil" (mil), "0.1mm",
/// "0" (off). None for anything else.
pub fn grid_step(w: &str) -> Option<f32> {
    let (num, scale) = if let Some(n) = w.strip_suffix("mm") {
        (n, 1000.0 / 25.4)
    } else {
        (w.strip_suffix("mil").unwrap_or(w), 1.0)
    };
    let v: f32 = num.parse().ok()?;
    (v >= 0.0 && v.is_finite()).then_some(v * scale)
}

/// Grid dots over `rect`: every `step` mil, coarsened until they are at
/// least 8 px apart, with a brighter dot every fifth line.
pub fn draw_grid(shapes: &mut Vec<Shape>, view: &View, rect: egui::Rect, step: f32) {
    let mut s = step;
    while s * view.scale < 8.0 {
        s *= 2.0;
    }
    let [x0, y0, x1, y1] = view.visible();
    let (lo_x, hi_x) = (x0.min(x1), x0.max(x1));
    let (lo_y, hi_y) = (y0.min(y1), y0.max(y1));
    let (i0, i1) = ((lo_x / s).floor() as i64, (hi_x / s).ceil() as i64);
    let (j0, j1) = ((lo_y / s).floor() as i64, (hi_y / s).ceil() as i64);
    if (i1 - i0) * (j1 - j0) > 40_000 {
        return;
    }
    let dim = Color32::from_gray(44);
    let bright = Color32::from_gray(78);
    for i in i0..=i1 {
        for j in j0..=j1 {
            let p: Pos2 = view.to_screen(i as f32 * s, j as f32 * s);
            if !rect.contains(p) {
                continue;
            }
            let major = i % 5 == 0 && j % 5 == 0;
            shapes.push(Shape::rect_filled(
                egui::Rect::from_center_size(p, egui::vec2(1.0, 1.0)),
                0.0,
                if major { bright } else { dim },
            ));
        }
    }
}

/// A number in the board's units (mil, or mm when the app shows mm).
pub(crate) fn parse_len(s: &str, mm: bool) -> Option<f32> {
    let t = s.trim().to_ascii_lowercase();
    let (num, unit) = match t.find(|c: char| c.is_ascii_alphabetic()) {
        Some(i) => (&t[..i], &t[i..]),
        None => (t.as_str(), if mm { "mm" } else { "mil" }),
    };
    let v: f32 = num.trim().parse().ok()?;
    match unit {
        "mil" => Some(v),
        "mm" => Some(v / 0.0254),
        "in" | "inch" => Some(v * 1000.0),
        _ => None,
    }
}

impl App {
    /// Allegro's function keys, in the Allegro look: F2 zoom fit, F10 grid
    /// on and off, F11 zoom in, F12 zoom out, F9 cancel, F6 done.
    pub(crate) fn allegro_keys(&mut self, ctx: &egui::Context) {
        if self.scene.is_some()
            && !self.mode_sch
            && !self.mode_fp
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F5))
        {
            self.colors_open = !self.colors_open;
        }
        if !self.studio.allegro || self.scene.is_none() || self.mode_sch || self.mode_fp {
            return;
        }
        let k = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        if k(egui::Key::F2) {
            self.needs_fit = true;
        }
        if k(egui::Key::F10) {
            self.grid_dots = !self.grid_dots;
        }
        if k(egui::Key::F11) {
            self.zoom_by(1.5);
        }
        if k(egui::Key::F12) {
            self.zoom_by(1.0 / 1.5);
        }
        if k(egui::Key::F6) {
            self.route_done();
        }
        if k(egui::Key::F9) {
            self.router.cancel();
        }
    }

    /// Does what a stroke drawn on the board asks for.
    pub(crate) fn do_stroke(&mut self, pts: &[[f32; 2]]) {
        let said = match read_stroke(pts) {
            Some(Stroke::ZoomBox(a, b)) => {
                let (p, q) = (
                    self.view.to_board(Pos2::new(a[0], a[1])),
                    self.view.to_board(Pos2::new(b[0], b[1])),
                );
                self.focus = Some(crate::Focus::Area([
                    p[0].min(q[0]),
                    p[1].min(q[1]),
                    p[0].max(q[0]),
                    p[1].max(q[1]),
                ]));
                "Stroke: zoom to the box"
            }
            Some(Stroke::Fit) => {
                self.needs_fit = true;
                "Stroke Z: zoom fit"
            }
            Some(Stroke::Undo) => {
                self.undo();
                "Stroke ^: undo"
            }
            Some(Stroke::Redo) => {
                self.redo();
                "Stroke V: redo"
            }
            None => "Stroke not known: a diagonal zooms to its box, Z fits, ^ undoes, V redoes",
        };
        self.message = Some((said.into(), false));
    }

    /// Finishes the route being drawn (Allegro's Done).
    pub(crate) fn route_done(&mut self) {
        let Some(scene) = self.scene.as_ref() else {
            return;
        };
        if let Some(edits) = self.router.finish(&scene.board) {
            self.apply_edits("Routed a track", edits);
        }
    }

    /// Runs one command, Allegro's way. Returns what to show.
    pub(crate) fn allegro_command(&mut self, line: &str) -> Result<String, String> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let mm = self.studio.mm;
        let len = |i: usize| -> Result<f32, String> {
            words
                .get(i)
                .and_then(|w| parse_len(w, mm))
                .ok_or_else(|| format!("{}: a number is missing", words[0]))
        };
        let Some(first) = words.first().map(|w| w.to_ascii_lowercase()) else {
            return Ok(String::new());
        };
        let pick = |app: &mut App, p: [f32; 2]| {
            app.cmd.pick = Some(p);
            app.cmd.last = Some(p);
            Ok(format!("Pick at {:.2}, {:.2}", p[0], p[1]))
        };
        let last = self.cmd.last.or(self.cursor).unwrap_or([0.0, 0.0]);
        match first.as_str() {
            "x" => {
                let p = [len(1)?, len(2)?];
                pick(self, p)
            }
            "ix" => pick(self, [last[0] + len(1)?, last[1]]),
            "iy" => pick(self, [last[0], last[1] + len(1)?]),
            "ixy" => pick(self, [last[0] + len(1)?, last[1] + len(2)?]),
            "zoom" => match words.get(1).map(|w| w.to_ascii_lowercase()).as_deref() {
                Some("fit") | None => {
                    self.needs_fit = true;
                    Ok("Zoom fit".into())
                }
                Some("in") => {
                    self.zoom_by(1.5);
                    Ok("Zoom in".into())
                }
                Some("out") => {
                    self.zoom_by(1.0 / 1.5);
                    Ok("Zoom out".into())
                }
                Some("center") => {
                    let p = [len(2)?, len(3)?];
                    // An optional scale, pixels per mil.
                    let s = words
                        .get(4)
                        .and_then(|w| w.parse::<f32>().ok())
                        .filter(|s| *s > 0.0)
                        .unwrap_or(self.view.scale);
                    self.needs_fit = false;
                    self.view.center_on(p, s);
                    Ok(format!("Centred on {:.2}, {:.2}", p[0], p[1]))
                }
                Some(w) => Err(format!("zoom {w}: not known (fit, in, out, center X Y [PX_PER_MIL])")),
            },
            "grid" => {
                let w = words.get(1).map(|w| w.to_ascii_lowercase());
                // "grid 5" (mil) or "grid 0.1mm": the snap grid; "grid snap off".
                if let Some(step) = w.as_deref().and_then(grid_step) {
                    self.grid_snap = step;
                    self.grid_dots = true;
                    return Ok(if step > 0.0 {
                        format!("Snap grid {step} mil")
                    } else {
                        "Snap grid off".into()
                    });
                }
                if w.as_deref() == Some("snap") {
                    self.grid_snap = 0.0;
                    return Ok("Snap grid off".into());
                }
                self.grid_dots = match w.as_deref() {
                    Some("on") => true,
                    Some("off") => false,
                    _ => !self.grid_dots,
                };
                Ok(format!("Grid {}", if self.grid_dots { "on" } else { "off" }))
            }
            "done" => {
                self.route_done();
                Ok("Done".into())
            }
            "oops" => {
                self.router.back();
                Ok("Oops".into())
            }
            "cancel" => {
                self.router.cancel();
                Ok("Cancelled".into())
            }
            "add" if words.get(1).is_some_and(|w| w.eq_ignore_ascii_case("connect")) => {
                self.set_tool(Tool::Route);
                Ok("Add connect: click a pin, via or track to route from".into())
            }
            "measure" | "show" => {
                self.set_tool(Tool::Measure);
                Ok("Measure: click two points".into())
            }
            "select" | "idle" => {
                self.set_tool(Tool::Select);
                Ok("Select".into())
            }
            "undo" => {
                self.undo();
                Ok("Undo".into())
            }
            "color" | "colour" => {
                self.colors_open = true;
                Ok("Color dialog".into())
            }
            "help" | "?" => Ok("x X Y · ix D · iy D · ixy DX DY · zoom fit|in|out|center X Y · grid [on|off|MIL|0.1mm] · add connect · done · oops · cancel · measure · select · undo · color".into()),
            w => Err(format!("{w}: not a command (help lists them)")),
        }
    }

    /// The command line under the board, Allegro's console.
    pub(crate) fn command_line(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Command >")
                    .monospace()
                    .color(Color32::from_gray(200)),
            );
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.cmd.text)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(320.0)
                    .hint_text("x 100 200 · zoom fit · help"),
            );
            // + and - alone change the layer, as on the board.
            if matches!(self.cmd.text.as_str(), "+" | "=" | "-") {
                self.cmd.layer_step = Some(self.cmd.text != "-");
                self.cmd.text.clear();
            }
            if r.has_focus() {
                let (up, down) = ui.input(|i| {
                    (
                        i.key_pressed(egui::Key::ArrowUp),
                        i.key_pressed(egui::Key::ArrowDown),
                    )
                });
                let h = &self.cmd.history;
                if up && self.cmd.back < h.len() {
                    self.cmd.back += 1;
                    self.cmd.text = h[h.len() - self.cmd.back].clone();
                }
                if down && self.cmd.back > 0 {
                    self.cmd.back -= 1;
                    self.cmd.text = if self.cmd.back == 0 {
                        String::new()
                    } else {
                        h[h.len() - self.cmd.back].clone()
                    };
                }
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let line = std::mem::take(&mut self.cmd.text);
                if !line.trim().is_empty() {
                    self.cmd.history.push(line.trim().to_string());
                    self.cmd.back = 0;
                    self.cmd.said = Some(match self.allegro_command(&line) {
                        Ok(s) => (s, false),
                        Err(e) => (e, true),
                    });
                }
                r.request_focus();
            }
            if let Some((s, err)) = &self.cmd.said {
                let c = if *err {
                    Color32::from_rgb(255, 110, 100)
                } else {
                    Color32::from_gray(170)
                };
                ui.label(RichText::new(s).monospace().color(c));
            }
        });
    }

    /// The Find panel: which kinds of object a click picks.
    pub(crate) fn find_pane(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Clicks on the board pick only what is ticked.")
                .weak()
                .small(),
        );
        let f = &mut self.find;
        let any = f.comps || f.pins || f.vias || f.clines || f.shapes;
        ui.horizontal(|ui| {
            if ui.button("All on").clicked() {
                *f = crate::scene::Find::default();
            }
            if ui.add_enabled(any, egui::Button::new("All off")).clicked() {
                *f = crate::scene::Find {
                    comps: false,
                    pins: false,
                    vias: false,
                    clines: false,
                    shapes: false,
                };
            }
        });
        ui.checkbox(&mut f.comps, "Comps")
            .on_hover_text("Parts, picked by their pads; dragging one moves it");
        ui.checkbox(&mut f.pins, "Pins")
            .on_hover_text("Pads alone: their net, when Comps is off");
        ui.checkbox(&mut f.vias, "Vias");
        ui.checkbox(&mut f.clines, "Clines")
            .on_hover_text("Tracks and arcs");
        ui.checkbox(&mut f.shapes, "Shapes")
            .on_hover_text("Copper pours and planes");
    }
}

impl App {
    /// The Options panel: the active command's settings, Allegro's way.
    pub(crate) fn options_pane(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = &self.scene else {
            ui.label(RichText::new("No board open.").weak());
            return;
        };
        let tool = match self.tool {
            Tool::Select => "Select",
            Tool::Measure => "Measure",
            Tool::Cut => "Cut",
            Tool::Route => "Add connect (route)",
            Tool::Tune => "Delay tune",
            Tool::Text => "Add text",
            Tool::Dimension => "Dimension",
            Tool::Line => "Add line",
            Tool::Via => "Add via",
            Tool::Pad => "Add pad",
            Tool::Shape => "Shape",
            Tool::Step => "Board step",
            Tool::Bond => "Bond wire",
        };
        ui.label(RichText::new(tool).strong());
        // The active etch subclass.
        let copper: Vec<(crate::scene::Slot, String)> = scene
            .layers
            .iter()
            .filter(|l| matches!(l.slot, crate::scene::Slot::Copper(_)))
            .map(|l| (l.slot, l.name.clone()))
            .collect();
        let current = copper
            .iter()
            .find(|(s, _)| *s == self.active)
            .map(|(_, n)| n.clone())
            .unwrap_or_default();
        egui::Grid::new("allegro_options").num_columns(2).show(ui, |ui| {
            ui.label("Etch");
            egui::ComboBox::from_id_salt("opt_layer")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for (slot, name) in &copper {
                        ui.selectable_value(&mut self.active, *slot, name);
                    }
                });
            ui.end_row();
            if matches!(self.tool, Tool::Route) {
                let r = &mut self.router;
                ui.label("Line width");
                ui.add(egui::DragValue::new(&mut r.width).speed(0.1).range(0.5..=500.0).suffix(" mil"));
                ui.end_row();
                ui.label("Clearance");
                ui.add(egui::DragValue::new(&mut r.clearance).speed(0.1).range(0.0..=500.0).suffix(" mil"));
                ui.end_row();
                ui.label("Sizes from rules");
                ui.checkbox(&mut r.rule_sizes, "")
                    .on_hover_text("Each route starts at its net's width, clearance and via from the design rules");
                ui.end_row();
                ui.label("Corners");
                egui::ComboBox::from_id_salt("opt_corner")
                    .selected_text(r.corner.label())
                    .show_ui(ui, |ui| {
                        let mut c = trace_core::route::Corner::Line45;
                        for _ in 0..5 {
                            ui.selectable_value(&mut r.corner, c, c.label());
                            c = c.next();
                        }
                    });
                ui.end_row();
                ui.label("Arc size");
                ui.add(egui::Slider::new(&mut r.arc, 0.1..=1.0));
                ui.end_row();
                ui.label("Obstacles");
                egui::ComboBox::from_id_salt("opt_mode")
                    .selected_text(r.mode.label())
                    .show_ui(ui, |ui| {
                        for m in crate::router::Mode::ALL {
                            ui.selectable_value(&mut r.mode, m, m.label());
                        }
                    });
                ui.end_row();
                ui.label("Through via");
                ui.label(format!("{:.1} / {:.1} mil", r.via_d, r.via_hole));
                ui.end_row();
                ui.label("Pairs together");
                ui.checkbox(&mut r.pairs, "");
                ui.end_row();
            }
            ui.label("Grid dots");
            ui.checkbox(&mut self.grid_dots, "F10");
            ui.end_row();
            ui.label("Snap grid");
            ui.add(
                egui::DragValue::new(&mut self.grid_snap)
                    .range(0.0..=1000.0)
                    .speed(0.5)
                    .suffix(" mil"),
            )
            .on_hover_text("Moved parts, free route points and measuring snap to it; 0 is off");
            ui.end_row();
            ui.label("Net lens");
            ui.checkbox(&mut self.studio.lens, "")
                .on_hover_text("Rest the pointer on copper to see its net, width, impedance and length");
            ui.end_row();
            ui.label("Quick bar");
            ui.checkbox(&mut self.studio.quick, "")
                .on_hover_text("Width, layer, turn and the like beside what is selected");
            ui.end_row();
            ui.label("Guides");
            ui.checkbox(&mut self.studio.guides, "").on_hover_text(
                "A part being dragged falls into line with its neighbours, its row's gap and the pins it connects to; hold Alt to move freely",
            );
            ui.end_row();
            ui.label("Way ahead");
            ui.checkbox(&mut self.studio.ahead, "").on_hover_text(
                "While a track is routed, a clear way from the pointer to the pin; G takes it",
            );
            ui.end_row();
            ui.label("Step aside");
            ui.checkbox(&mut self.studio.aside, "").on_hover_text(
                "Tracks and vias of other nets make room for a part being dragged, where they can",
            );
            ui.end_row();
            ui.label("Board map");
            ui.checkbox(&mut self.studio.map, "").on_hover_text(
                "The whole board in the corner while zoomed in: click or drag on it to go there",
            );
            ui.end_row();
            ui.label("Off board");
            ui.checkbox(&mut self.off_board, "white")
                .on_hover_text("Shade everything outside the board's edge, and its cutouts, white");
            ui.end_row();
        });
        ui.add_space(6.0);
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Layers").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Colours…").clicked() {
                    self.colors_open = true;
                }
                if ui.small_button("Show all").clicked() {
                    if let Some(s) = &mut self.scene {
                        s.layers.iter_mut().for_each(|l| l.visible = true);
                    }
                }
            });
        });
        ui.add_space(2.0);
        self.layers_pane(ui);
    }

    /// Allegro's Color dialog: each layer's colour and visibility, kept
    /// per look and between sessions.
    pub(crate) fn color_dialog(&mut self, ctx: &egui::Context) {
        if !self.colors_open {
            return;
        }
        let Some(scene) = &mut self.scene else {
            return;
        };
        let mut open = true;
        let look = if self.studio.allegro {
            "Allegro look"
        } else {
            "Altium look"
        };
        let n = scene.copper_count;
        let studio = &mut self.studio;
        egui::Window::new("Color")
            .open(&mut open)
            // Clear of the floating tool bar over the board.
            .default_pos(ctx.screen_rect().left_top() + egui::vec2(320.0, 160.0))
            .resizable(true)
            .default_width(320.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!("Colours for the {look}, kept between sessions."))
                        .small()
                        .weak(),
                );
                egui::ScrollArea::vertical()
                    .max_height(420.0)
                    .show(ui, |ui| {
                        egui::Grid::new("color_dialog")
                            .num_columns(4)
                            .striped(true)
                            .show(ui, |ui| {
                                for l in scene.layers.iter_mut() {
                                    let key = studio.color_key(l.slot);
                                    let mut c = studio.color(l.slot, n);
                                    if ui.color_edit_button_srgb(&mut c).changed() {
                                        studio.colors.insert(key.clone(), c);
                                    }
                                    ui.checkbox(&mut l.visible, "");
                                    ui.label(&l.name);
                                    let set = studio.colors.contains_key(&key);
                                    if ui
                                        .add_enabled(set, egui::Button::new("Default").small())
                                        .clicked()
                                    {
                                        studio.colors.remove(&key);
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                ui.separator();
                if ui.button("All back to the look's colours").clicked() {
                    let allegro = studio.allegro;
                    studio.colors.retain(|k, _| k.starts_with("a.") != allegro);
                }
            });
        self.colors_open = open;
    }

    /// The Visibility panel: etch and pins per copper layer, and the rest.
    pub(crate) fn visibility_pane(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = &mut self.scene else {
            ui.label(RichText::new("No board open.").weak());
            return;
        };
        let vis = &mut self.vis;
        let toggle = |list: &mut Vec<u8>, i: u8, on: bool| {
            list.retain(|&x| x != i);
            if !on {
                list.push(i);
            }
        };
        ui.horizontal(|ui| {
            if ui.button("All on").clicked() {
                vis.etch_off.clear();
                vis.pins_off.clear();
                for l in scene.layers.iter_mut() {
                    l.visible = true;
                }
            }
            if ui.button("All off").clicked() {
                for l in scene.layers.iter_mut() {
                    l.visible = false;
                }
            }
        });
        egui::Grid::new("allegro_vis")
            .num_columns(5)
            .striped(true)
            .show(ui, |ui| {
                ui.label(RichText::new("Conductors").small().strong());
                ui.label(RichText::new("Etch").small());
                ui.label(RichText::new("Pin").small());
                ui.label(RichText::new("All").small());
                ui.label("");
                ui.end_row();
                for l in scene.layers.iter_mut() {
                    let crate::scene::Slot::Copper(i) = l.slot else {
                        continue;
                    };
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().rect_filled(
                        rect,
                        1.0,
                        Color32::from_rgb(l.color[0], l.color[1], l.color[2]),
                    );
                    let mut etch = !vis.etch_off.contains(&i);
                    let mut pin = !vis.pins_off.contains(&i);
                    if ui.checkbox(&mut etch, "").changed() {
                        toggle(&mut vis.etch_off, i, etch);
                    }
                    if ui.checkbox(&mut pin, "").changed() {
                        toggle(&mut vis.pins_off, i, pin);
                    }
                    ui.checkbox(&mut l.visible, "");
                    ui.label(&l.name);
                    ui.end_row();
                }
            });
        ui.separator();
        for l in scene
            .layers
            .iter_mut()
            .filter(|l| !matches!(l.slot, crate::scene::Slot::Copper(_)))
        {
            ui.checkbox(&mut l.visible, &l.name);
        }
        ui.checkbox(&mut self.drc.markers, "DRC markers");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn grid_steps_from_the_command_line() {
        assert_eq!(super::grid_step("5"), Some(5.0));
        assert_eq!(super::grid_step("2.5mil"), Some(2.5));
        assert!((super::grid_step("0.1mm").unwrap() - 3.937).abs() < 1e-3);
        assert_eq!(super::grid_step("0"), Some(0.0));
        assert_eq!(super::grid_step("on"), None);
        assert_eq!(super::grid_step("-1"), None);
    }

    use super::*;

    #[test]
    fn strokes_are_read() {
        // Screen points every 4 px along straight runs.
        let path = |runs: &[(f32, f32, usize)]| {
            let mut p = [100.0f32, 100.0];
            let mut v = vec![p];
            for &(dx, dy, n) in runs {
                for _ in 0..n {
                    p = [p[0] + dx, p[1] + dy];
                    v.push(p);
                }
            }
            v
        };
        assert_eq!(
            read_stroke(&path(&[(4.0, 0.0, 20), (-3.0, 3.0, 20), (4.0, 0.0, 20)])),
            Some(Stroke::Fit)
        );
        assert_eq!(
            read_stroke(&path(&[(3.0, -3.0, 15), (3.0, 3.0, 15)])),
            Some(Stroke::Undo)
        );
        assert_eq!(
            read_stroke(&path(&[(3.0, 3.0, 15), (3.0, -3.0, 15)])),
            Some(Stroke::Redo)
        );
        assert!(matches!(
            read_stroke(&path(&[(3.0, 3.0, 30)])),
            Some(Stroke::ZoomBox(..))
        ));
        // A wobbly line along the diagonal is still one.
        let mut w = path(&[(3.0, 3.0, 30)]);
        for (i, p) in w.iter_mut().enumerate() {
            p[0] += if i % 2 == 0 { 1.5 } else { -1.5 };
        }
        assert!(matches!(read_stroke(&w), Some(Stroke::ZoomBox(..))));
        assert_eq!(read_stroke(&path(&[(4.0, 0.0, 30)])), None);
        assert_eq!(read_stroke(&path(&[(0.0, 4.0, 30), (4.0, 0.0, 30)])), None);
    }

    #[test]
    fn lengths_take_the_board_units() {
        assert_eq!(parse_len("100", false), Some(100.0));
        assert!((parse_len("2.54", true).unwrap() - 100.0).abs() < 1e-3);
        assert_eq!(parse_len("1in", true), Some(1000.0));
        assert_eq!(parse_len("abc", false), None);
    }
}
