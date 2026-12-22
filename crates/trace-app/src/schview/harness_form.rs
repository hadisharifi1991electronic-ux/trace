//! The form for the selected harness connector: its type, size and
//! entries.

use super::*;
use trace_core::Harness;

/// The connector being edited: its sheet and number, what the drawing
/// holds, what the form shows, and which entry each shown one was.
#[derive(Default)]
pub struct HarnessForm {
    of: (usize, usize),
    was: Harness,
    now: Harness,
    from: Vec<Option<usize>>,
}

impl Schematics {
    /// The selected harness connector, when it is all that is selected.
    pub fn harness_selected(&self) -> Option<usize> {
        (self.sel.len() == 1)
            .then(|| self.sel.harnesses.first().copied())
            .flatten()
    }

    /// The form for the selected connector; `at` tells its copies apart.
    pub fn harness_form(&mut self, ui: &mut egui::Ui, at: &str) {
        let Some(i) = self.harness_selected() else {
            return;
        };
        let cur = self.current;
        let Some(was) = (self.slots.get(cur))
            .and_then(|s| s.sheet.as_ref())
            .and_then(|s| s.drawing.harnesses.get(i).cloned())
        else {
            return;
        };
        if self.harness.of != (cur, i) || self.harness.was != was {
            self.harness = HarnessForm {
                of: (cur, i),
                now: was.clone(),
                from: (0..was.entries.len()).map(Some).collect(),
                was,
            };
        }
        let mut h = self.harness.now.clone();
        let mut from = self.harness.from.clone();
        let mut left = !h.entries_right();
        ui.push_id(("harness", at), |ui| {
            ui.label(RichText::new("Harness connector").strong());
            egui::Grid::new("harness").num_columns(2).show(ui, |ui| {
                ui.label("Type");
                ui.add(egui::TextEdit::singleline(&mut h.kind).desired_width(120.0));
                ui.end_row();
                ui.label("Width");
                let mut w = h.max[0] - h.min[0];
                let r = egui::DragValue::new(&mut w)
                    .speed(5.0)
                    .range(200.0..=5000.0)
                    .suffix(" mil");
                if ui.add(r).changed() {
                    h.max[0] = h.min[0] + (w / 50.0).round() * 50.0;
                }
                ui.end_row();
                ui.label("Height");
                let mut v = h.max[1] - h.min[1];
                let r = egui::DragValue::new(&mut v)
                    .speed(5.0)
                    .range(200.0..=20000.0)
                    .suffix(" mil");
                if ui.add(r).changed() {
                    h.min[1] = h.max[1] - (v / 50.0).round() * 50.0;
                }
                ui.end_row();
                ui.label("Harness at");
                let r = egui::DragValue::new(&mut h.primary)
                    .speed(2.0)
                    .range(50.0..=20000.0)
                    .suffix(" mil");
                if ui
                    .add(r)
                    .on_hover_text("Where its signal harness attaches, below the top edge")
                    .changed()
                {
                    h.primary = (h.primary / 50.0).round() * 50.0;
                }
                ui.end_row();
            });
            if ui.checkbox(&mut left, "Entries on the left").changed() {
                h.entries.iter_mut().for_each(|e| e.side = u8::from(!left));
            }
            let mut gone = None;
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new("entries").num_columns(3).show(ui, |ui| {
                        for (k, e) in h.entries.iter_mut().enumerate() {
                            ui.add_sized([110.0, 20.0], egui::TextEdit::singleline(&mut e.name));
                            let r = egui::DragValue::new(&mut e.dist)
                                .speed(2.0)
                                .range(50.0..=20000.0)
                                .suffix(" mil");
                            if ui.add(r).on_hover_text("Below the top edge").changed() {
                                e.dist = (e.dist / 50.0).round() * 50.0;
                            }
                            if ui.small_button("×").on_hover_text("Delete entry").clicked() {
                                gone = Some(k);
                            }
                            ui.end_row();
                        }
                    });
                });
            if let Some(k) = gone {
                h.entries.remove(k);
                from.remove(k);
            }
            if ui.button("+ Entry").clicked() {
                let name = (1..)
                    .map(|n| format!("E{n}"))
                    .find(|n| !h.entries.iter().any(|e| e.name == *n))
                    .unwrap_or_default();
                h.add_entry(&name);
                from.push(None);
            }
        });
        h.fit();
        self.harness.now = h.clone();
        self.harness.from = from.clone();
        let busy = ui.memory(|m| m.focused().is_some()) || ui.input(|i| i.pointer.any_down());
        let whole = h.entries.iter().all(|e| !e.name.trim().is_empty());
        if !busy && whole && h != self.harness.was {
            self.edit(|s| s.drawing.set_harness(i, h, &from));
        }
    }
}
