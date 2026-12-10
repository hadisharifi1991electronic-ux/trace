//! The Parameter Manager window: every part on the open sheets in one
//! table; values, footprints and descriptions edited in place or by find
//! and replace, then applied as one undo step.

use super::Schematics;
use eframe::egui::{self, Color32, RichText};
use std::collections::BTreeMap;
use trace_core::params::{self, Field, Row};

#[derive(Default)]
pub struct ParamState {
    pub open: bool,
    /// The parts as read from the sheets (row.sheet is the slot).
    rows: Vec<Row>,
    /// Edits not applied yet: (slot, designator, field) -> new text.
    edits: BTreeMap<(usize, String, Field), String>,
    filter: String,
    find: String,
    with: String,
    column: Option<Field>,
    whole: bool,
    note: Option<String>,
    read: bool,
}

impl ParamState {
    fn cell(&self, r: &Row, f: Field) -> String {
        self.edits
            .get(&(r.sheet, r.designator.clone(), f))
            .cloned()
            .unwrap_or_else(|| r.get(f).to_string())
    }

    fn put(&mut self, r: &Row, f: Field, v: String) {
        let k = (r.sheet, r.designator.clone(), f);
        if v == r.get(f) {
            self.edits.remove(&k);
        } else {
            self.edits.insert(k, v);
        }
    }
}

const W: [f32; 6] = [110.0, 70.0, 140.0, 110.0, 150.0, 240.0];

impl Schematics {
    pub fn open_params(&mut self) {
        self.params.open = true;
        self.params.read = false;
    }

    fn read_params(&mut self) {
        let sheets: Vec<Option<&trace_core::Sheet>> =
            self.slots.iter().map(|s| s.sheet.as_ref()).collect();
        self.params.rows = params::rows(&sheets);
        self.params.edits.clear();
        self.params.read = true;
    }

    /// Writes the pending edits to the sheets: one undo step.
    fn apply_params(&mut self) -> usize {
        let edits = std::mem::take(&mut self.params.edits);
        let mut group: BTreeMap<usize, trace_core::Sheet> = BTreeMap::new();
        let mut n = 0;
        for ((slot, des, f), v) in &edits {
            let Some(sh) = self.slots.get_mut(*slot).and_then(|s| s.sheet.as_mut()) else {
                continue;
            };
            let before = sh.clone();
            let k = params::set(sh, des, *f, v);
            if k > 0 {
                group.entry(*slot).or_insert(before);
                n += k;
            }
        }
        if n > 0 {
            let touched: Vec<usize> = group.keys().copied().collect();
            self.undo.push(group.into_iter().collect());
            self.redo.clear();
            for i in touched {
                self.after_edit(i);
            }
            self.dirty = true;
            self.erc.stale = true;
        }
        n
    }

    pub(super) fn params_window(&mut self, ctx: &egui::Context) {
        if !self.params.open {
            return;
        }
        if !self.params.read {
            self.read_params();
        }
        let mut open = true;
        let mut apply = false;
        let mut reread = false;
        let names: Vec<String> = self.slots.iter().map(|s| s.name.clone()).collect();
        let p = &mut self.params;
        egui::Window::new("Parameter Manager")
            .open(&mut open)
            .default_size([960.0, 560.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Show parts matching");
                    ui.add(egui::TextEdit::singleline(&mut p.filter).desired_width(160.0))
                        .on_hover_text("Any of designator, library part, value, footprint or description contains this (case ignored)");
                    ui.separator();
                    ui.label("Find");
                    ui.add(egui::TextEdit::singleline(&mut p.find).desired_width(110.0));
                    ui.label("replace with");
                    ui.add(egui::TextEdit::singleline(&mut p.with).desired_width(110.0));
                    ui.label("in");
                    egui::ComboBox::from_id_salt("param_col")
                        .selected_text(p.column.map_or("Value", Field::label))
                        .show_ui(ui, |ui| {
                            for f in Field::ALL {
                                ui.selectable_value(&mut p.column, Some(f), f.label());
                            }
                        });
                    ui.checkbox(&mut p.whole, "whole text");
                    if ui
                        .button("Replace")
                        .on_hover_text("In the parts shown: changes are listed until Apply")
                        .clicked()
                    {
                        let f = p.column.unwrap_or(Field::Value);
                        let shown: Vec<Row> = p.rows.iter().filter(|r| matches(r, &p.filter)).cloned().collect();
                        let mut k = 0;
                        for r in &shown {
                            let now = p.cell(r, f);
                            if let Some(v) = params::replace(&now, &p.find, &p.with, p.whole) {
                                if v != now {
                                    p.put(r, f, v);
                                    k += 1;
                                }
                            }
                        }
                        p.note = Some(format!("{k} cells changed; Apply writes them to the sheets"));
                    }
                });
                ui.horizontal(|ui| {
                    let n = p.edits.len();
                    if ui
                        .add_enabled(n > 0, egui::Button::new(format!("Apply {n} changes")))
                        .on_hover_text("Writes the changes to the sheets as one step (Ctrl+Z undoes it); Update PCB then takes values and footprints to the board")
                        .clicked()
                    {
                        apply = true;
                    }
                    if ui.add_enabled(n > 0, egui::Button::new("Revert")).clicked() {
                        p.edits.clear();
                        p.note = None;
                    }
                    if ui
                        .button("Read the sheets again")
                        .on_hover_text("Drops changes not applied")
                        .clicked()
                    {
                        reread = true;
                    }
                    if let Some(t) = &p.note {
                        ui.label(t);
                    }
                });
                ui.separator();
                let shown: Vec<usize> = (0..p.rows.len())
                    .filter(|&i| matches(&p.rows[i], &p.filter))
                    .collect();
                ui.label(format!("{} of {} parts", shown.len(), p.rows.len()));
                ui.horizontal(|ui| {
                    for (t, w) in ["Sheet", "Designator", "Library part", "Value", "Footprint", "Description"]
                        .iter()
                        .zip(W)
                    {
                        ui.add_sized([w, 18.0], egui::Label::new(RichText::new(*t).strong()));
                    }
                });
                let h = ui.spacing().interact_size.y + 2.0;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, h, shown.len(), |ui, range| {
                        for &i in &shown[range] {
                            let r = p.rows[i].clone();
                            ui.horizontal(|ui| {
                                let sheet = names.get(r.sheet).map_or("", |s| s.as_str());
                                ui.add_sized([W[0], h], egui::Label::new(sheet).truncate());
                                ui.add_sized([W[1], h], egui::Label::new(&r.designator));
                                ui.add_sized([W[2], h], egui::Label::new(&r.library_ref).truncate());
                                for (f, w) in Field::ALL.into_iter().zip(&W[3..]) {
                                    let mut v = p.cell(&r, f);
                                    let changed = v != r.get(f);
                                    let mut te = egui::TextEdit::singleline(&mut v).desired_width(*w);
                                    if changed {
                                        te = te.text_color(Color32::from_rgb(230, 150, 40));
                                    }
                                    let resp = ui.add(te);
                                    if changed {
                                        resp.clone().on_hover_text(format!("was: {}", r.get(f)));
                                    }
                                    if resp.changed() {
                                        p.put(&r, f, v);
                                    }
                                }
                            });
                        }
                    });
            });
        if reread {
            self.read_params();
            self.params.note = None;
        }
        if apply {
            let n = self.apply_params();
            self.read_params();
            self.params.note = Some(format!("Applied: {n} symbols changed (Ctrl+Z undoes it)"));
        }
        self.params.open = open;
    }
}

fn matches(r: &Row, filter: &str) -> bool {
    let f = filter.trim().to_lowercase();
    f.is_empty()
        || [
            &r.designator,
            &r.library_ref,
            &r.value,
            &r.footprint,
            &r.description,
        ]
        .iter()
        .any(|s| s.to_lowercase().contains(&f))
}
