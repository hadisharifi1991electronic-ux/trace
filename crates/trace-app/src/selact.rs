//! What can be done with the board's selection from its right-click menu,
//! locking, and the Array window.

use crate::App;
use eframe::egui;
use trace_core::array::{array, Array};
use trace_core::select::{self, Sel};
use trace_core::{Board, Side};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SelAct {
    Cut,
    Copy,
    Paste,
    Array,
    Rotate,
    Flip,
    Lock(bool),
    Delete,
    /// Say that what is selected is locked.
    Say,
}

/// The right-click menu's part on the selection.
pub fn menu(ui: &mut egui::Ui, board: &Board, sel: &Sel, clip: bool) -> Option<SelAct> {
    let any = !sel.is_empty();
    let parts = !sel.parts.is_empty();
    let locked = parts && sel.parts.iter().all(|&i| is_locked(board, i));
    let mut out = None;
    let mut item = |on: bool, name: &str, key: &str, act: SelAct| {
        let b = egui::Button::new(name).shortcut_text(key);
        if ui.add_enabled(on, b).clicked() {
            out = Some(act);
            ui.close_menu();
        }
    };
    item(any, "Cut", "Ctrl+X", SelAct::Cut);
    item(any, "Copy", "Ctrl+C", SelAct::Copy);
    item(clip, "Paste here", "Ctrl+V", SelAct::Paste);
    item(any, "Array…", "", SelAct::Array);
    item(any, "Rotate 90°", "Ctrl+R", SelAct::Rotate);
    item(parts, "Flip to the other side", "", SelAct::Flip);
    let name = if locked { "Unlock" } else { "Lock" };
    item(parts, name, "", SelAct::Lock(!locked));
    item(any, "Delete", "Del", SelAct::Delete);
    out
}

pub fn is_locked(board: &Board, part: usize) -> bool {
    board.components.get(part).is_some_and(|c| c.locked)
}

/// "U1 is locked": said when nothing moves for that.
fn locked_words(board: &Board, sel: &Sel) -> Option<String> {
    let v: Vec<&str> = (sel.parts.iter())
        .filter(|&&i| is_locked(board, i))
        .map(|&i| board.components[i].designator.as_str())
        .collect();
    match v[..] {
        [] => None,
        [d] => Some(format!("{d} is locked. Right-click it to unlock.")),
        [d, ..] => Some(format!(
            "{d} and {} more are locked. Right-click to unlock.",
            v.len() - 1
        )),
    }
}

/// The Array window.
pub struct ArrayWin {
    pub open: bool,
    circle: bool,
    n: [usize; 2],
    step: [f64; 2],
    count: usize,
    centre: [f64; 2],
    /// The whole angle the copies are spread over.
    over: f64,
    turn: bool,
}

impl Default for ArrayWin {
    fn default() -> Self {
        ArrayWin {
            open: false,
            circle: false,
            n: [2, 1],
            step: [100.0, 100.0],
            count: 4,
            centre: [0.0; 2],
            over: 360.0,
            turn: true,
        }
    }
}

impl ArrayWin {
    fn spec(&self) -> Array {
        if !self.circle {
            return Array::Grid {
                n: self.n,
                step: self.step,
            };
        }
        // Over a whole turn the last is one step short of the first.
        let gaps = match self.over.abs() >= 360.0 {
            true => self.count,
            false => self.count.saturating_sub(1).max(1),
        };
        Array::Circle {
            n: self.count,
            centre: self.centre,
            step: self.over / gaps as f64,
            turn: self.turn,
        }
    }
}

fn many(v: &mut usize) -> egui::DragValue<'_> {
    egui::DragValue::new(v).speed(0.05).range(1..=200)
}

impl App {
    pub(crate) fn sel_act(&mut self, act: SelAct) {
        match act {
            SelAct::Cut => self.copy_sel(true),
            SelAct::Copy => self.copy_sel(false),
            SelAct::Paste => {
                self.cursor = self.menu_at;
                self.paste_clip();
            }
            SelAct::Array => self.open_array(),
            SelAct::Rotate => self.rotate_sel(90.0),
            SelAct::Flip => self.flip_sel(),
            SelAct::Lock(on) => self.lock_sel(on),
            SelAct::Delete => self.delete_sel(),
            SelAct::Say => self.say_locked(),
        }
    }

    pub(crate) fn lock_sel(&mut self, on: bool) {
        let Some(s) = &self.scene else { return };
        if let Some(e) = select::lock(&s.board, &self.edit.sel, on) {
            let what = if on { "Locked" } else { "Unlocked" };
            let n = self.edit.sel.parts.len();
            let names = match self.edit.sel.parts.first() {
                Some(&i) if n == 1 => s.board.components[i].designator.clone(),
                _ => format!("{n} parts"),
            };
            self.sel_edit(format!("{what} {names}"), vec![e]);
        }
    }

    /// Says so when what is selected did not move, being locked.
    pub(crate) fn say_locked(&mut self) {
        let Some(s) = &self.scene else { return };
        if let Some(w) = locked_words(&s.board, &self.edit.sel) {
            self.message = Some((w, true));
        }
    }

    /// Side, turn and lock of several parts at once.
    pub(crate) fn parts_fields(&mut self, ui: &mut egui::Ui, sel: &Sel) {
        let Some(s) = &self.scene else { return };
        let b = &s.board;
        let parts: Vec<_> = sel
            .parts
            .iter()
            .filter_map(|&i| b.components.get(i))
            .collect();
        let Some(first) = parts.first() else { return };
        let same = |f: &dyn Fn(&trace_core::Component) -> bool| parts.iter().all(|c| f(c));
        let (top, bottom) = (
            same(&|c| c.side == Side::Top),
            same(&|c| c.side != Side::Top),
        );
        let deg = first.rotation_deg;
        let one_turn = same(&|c| (c.rotation_deg - deg).abs() < 1e-6);
        let mut locked = same(&|c| c.locked);
        let mixed = !locked && !same(&|c| !c.locked);
        let (mut side, mut turn, mut lock) = (None, None, None);
        egui::Grid::new("prop_parts")
            .num_columns(2)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                ui.label("Side");
                ui.horizontal(|ui| {
                    if ui.selectable_label(top, "Top").clicked() {
                        side = Some(Side::Top);
                    }
                    if ui.selectable_label(bottom, "Bottom").clicked() {
                        side = Some(Side::Bottom);
                    }
                });
                ui.end_row();
                ui.label("Rotation");
                ui.horizontal(|ui| {
                    for d in [0.0, 90.0, 180.0, 270.0] {
                        let on = one_turn && (deg - d).abs() < 1e-6;
                        if ui.selectable_label(on, format!("{d}°")).clicked() {
                            turn = Some(d);
                        }
                    }
                });
                ui.end_row();
                ui.label("Locked");
                let c = egui::Checkbox::without_text(&mut locked).indeterminate(mixed);
                if ui.add(c).changed() {
                    lock = Some(locked);
                }
                ui.end_row();
            });
        if side.is_some() || turn.is_some() {
            let e = select::set_parts(b, sel, turn, side);
            if e.is_empty() {
                self.say_locked();
            }
            self.sel_edit(format!("Changed {} parts", sel.parts.len()), e);
        }
        if let Some(on) = lock {
            self.lock_sel(on);
        }
    }

    pub(crate) fn open_array(&mut self) {
        let Some(s) = &self.scene else { return };
        let Some(b) = self.edit.sel.bounds(&s.board) else {
            self.message = Some(("Select what to copy into an array first.".into(), true));
            return;
        };
        // Steps that leave a little room between the copies.
        let room = |v: f64| ((v + 20.0) / 5.0).ceil() * 5.0;
        self.array.step = [room(b[2] - b[0]), room(b[3] - b[1])];
        // Round the middle of the board, until another centre is given.
        if self.array.centre == [0.0; 2] {
            let mid = |f: fn(&trace_core::Point) -> f64| {
                let v = s.board.geometry.outline.iter().map(f);
                let (lo, hi) = v.fold((f64::MAX, f64::MIN), |a, x| (a.0.min(x), a.1.max(x)));
                if lo <= hi {
                    (lo + hi) / 2.0
                } else {
                    0.0
                }
            };
            self.array.centre = [mid(|p| p.x.mil()), mid(|p| p.y.mil())];
        }
        self.array.open = true;
    }

    pub(crate) fn array_window(&mut self, ctx: &egui::Context) {
        if !self.array.open {
            return;
        }
        let (mut open, mut go) = (true, false);
        let mm = self.studio.mm;
        let w = &mut self.array;
        let len = |ui: &mut egui::Ui, v: &mut f64| {
            let k = if mm { 0.0254 } else { 1.0 };
            let mut shown = *v * k;
            let d = egui::DragValue::new(&mut shown)
                .speed(if mm { 0.05 } else { 1.0 })
                .max_decimals(4)
                .suffix(if mm { " mm" } else { " mil" });
            if ui.add(d).changed() {
                *v = shown / k;
            }
        };
        egui::Window::new("Array")
            .open(&mut open)
            .default_pos([520.0, 200.0])
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut w.circle, false, "Rows and columns");
                    ui.selectable_value(&mut w.circle, true, "Round a circle");
                });
                egui::Grid::new("array_g").num_columns(3).show(ui, |ui| {
                    if w.circle {
                        ui.label("How many");
                        ui.add(many(&mut w.count));
                        ui.end_row();
                        ui.label("Over");
                        ui.add(
                            egui::DragValue::new(&mut w.over)
                                .range(-360.0..=360.0)
                                .suffix("°"),
                        );
                        ui.end_row();
                        ui.label("Centre X, Y");
                        len(ui, &mut w.centre[0]);
                        len(ui, &mut w.centre[1]);
                        ui.end_row();
                        ui.label("");
                        ui.checkbox(&mut w.turn, "Turn each");
                        ui.end_row();
                    } else {
                        for (k, name) in ["Columns", "Rows"].into_iter().enumerate() {
                            ui.label(name);
                            ui.add(many(&mut w.n[k]));
                            len(ui, &mut w.step[k]);
                            ui.end_row();
                        }
                    }
                });
                ui.weak("The selection is the first of them.");
                let n = w.spec().count();
                ui.horizontal(|ui| {
                    let b = egui::Button::new("OK");
                    go = ui.add_enabled((2..=2000).contains(&n), b).clicked();
                    ui.weak(format!("{n} in all"));
                });
            });
        self.array.open = open;
        if go {
            self.array.open = false;
            let Some(s) = &self.scene else { return };
            let spec = self.array.spec();
            let what = trace_core::note::describe(&s.board, &self.edit.sel);
            let p = array(&s.board, &self.edit.sel, &spec);
            self.apply_edits(&format!("Array of {}: {what}", spec.count()), p.edits);
            self.edit.sel.add(&p.sel);
            self.picked = None;
        }
    }
}
