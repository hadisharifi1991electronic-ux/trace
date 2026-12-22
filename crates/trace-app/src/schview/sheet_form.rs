//! Sheet symbols in the editor: placing one, and the form for the selected
//! one (its name, sheet, size and entries).

use super::*;
use trace_core::sch_sheet::SheetSymbol;

const SIDES: [&str; 4] = ["Left", "Right", "Top", "Bottom"];

fn size_box(v: &mut f64) -> egui::DragValue<'_> {
    egui::DragValue::new(v).speed(5.0).range(200.0..=20000.0)
}

/// The symbol being edited: its sheet and number, what the drawing holds
/// and what the form shows, put back when nothing is being typed.
#[derive(Default)]
pub struct SymbolForm {
    of: (usize, usize),
    was: SheetSymbol,
    now: SheetSymbol,
}

impl Schematics {
    /// The selected sheet symbol, when it is all that is selected.
    pub fn symbol_selected(&self) -> Option<usize> {
        (self.sel.len() == 1)
            .then(|| self.sel.links.first().copied())
            .flatten()
    }

    /// The slot of the sheet a symbol's file names.
    fn sheet_slot(&self, file: &str) -> Option<usize> {
        let want = hier::sheet_key(file);
        (self.slots.iter()).position(|s| hier::sheet_key(&s.name) == want)
    }

    /// The names of a sheet's ports, in order down the sheet.
    fn ports_of(&self, slot: usize) -> Vec<String> {
        let Some(sheet) = self.slots.get(slot).and_then(|s| s.sheet.as_ref()) else {
            return Vec::new();
        };
        let mut ports: Vec<_> = (sheet.drawing.tags.iter())
            .filter(|t| t.kind == TagKind::Port && !t.at.is_empty())
            .collect();
        ports.sort_by(|a, b| b.at[0][1].total_cmp(&a.at[0][1]));
        let mut names: Vec<String> = Vec::new();
        for p in ports {
            if !names.contains(&p.text) {
                names.push(p.text.clone());
            }
        }
        names
    }

    fn sheet_file(&self, slot: usize) -> String {
        format!("{}.SchDoc", self.slots[slot].name)
    }

    /// Places a sheet symbol between two corners. It stands for the first
    /// sheet no symbol places yet, with an entry for each of its ports,
    /// or for a sheet still to be made.
    pub(super) fn place_symbol(&mut self, a: Pt, b: Pt) {
        let cur = self.current;
        let used: Vec<String> = (self.slots.iter())
            .filter_map(|s| s.sheet.as_ref())
            .flat_map(|s| s.drawing.links.iter().map(|l| hier::sheet_key(&l.file)))
            .collect();
        let next = (0..self.slots.len())
            .find(|&i| i != cur && !used.contains(&hier::sheet_key(&self.slots[i].name)));
        let mut s = SheetSymbol {
            min: [a[0].min(b[0]), a[1].min(b[1])],
            max: [a[0].max(b[0]), a[1].max(b[1])],
            ..Default::default()
        };
        match next {
            Some(i) => {
                s.file = self.sheet_file(i);
                s.name = self.slots[i].name.clone();
                let ports = self.ports_of(i);
                let half = ports.len().div_ceil(2);
                for (k, p) in ports.iter().enumerate() {
                    s.add_entry(p, u8::from(k >= half));
                }
            }
            None => {
                let n = (1..)
                    .find(|n| {
                        let f = format!("Sheet{n}");
                        let key = hier::sheet_key(&f);
                        self.sheet_slot(&f).is_none() && !used.contains(&key)
                    })
                    .unwrap_or(1);
                s.name = format!("Sheet{n}");
                s.file = format!("Sheet{n}.SchDoc");
            }
        }
        let mut at = 0;
        self.edit(|sh| {
            s.name = sh.drawing.free_symbol_name(&s.name);
            at = sh.drawing.add_sheet_symbol(&s);
            sh.drawing.connect();
        });
        self.pick_sel(SchSel {
            links: vec![at],
            ..Default::default()
        });
        self.tool = SchTool::Select;
        self.note =
            Some("Sheet symbol placed: its sheet and entries are in the side panel.".into());
    }

    /// Makes the sheet a symbol names, with a port for each entry.
    fn make_sheet(&mut self, s: &SheetSymbol) {
        let stem = trace_core::hier::sheet_stem(&s.file);
        let made = self.run_script(&format!("newsheet {stem}.SchDoc A4 | {}", s.name));
        if let Err(e) = made {
            self.note = Some(e);
            return;
        }
        let Some(i) = self.sheet_slot(&s.file) else {
            return;
        };
        if let Some(sheet) = self.slots[i].sheet.as_mut() {
            let d = &mut sheet.drawing;
            let top = (d.size[1] / 100.0).floor() * 100.0 - 1500.0;
            let right = (d.size[0] / 100.0).floor() * 100.0 - 1500.0;
            let mut rows = [0.0, 0.0];
            for e in &s.entries {
                let k = usize::from(e.side == 1);
                let at = [[1000.0, right][k], top - rows[k]];
                rows[k] += 200.0;
                d.add_drawn_tag(&trace_altium::port_drawing(at, &e.name, 500.0));
            }
        }
        self.after_edit(i);
        self.note = Some(format!(
            "Made {stem} with {} ports: double-click the symbol to open it.",
            s.entries.len()
        ));
    }

    /// The form for the selected sheet symbol; `at` tells its copies apart.
    pub fn symbol_form(&mut self, ui: &mut egui::Ui, at: &str) {
        let Some(i) = self.symbol_selected() else {
            return;
        };
        let cur = self.current;
        let Some(was) = (self.slots.get(cur))
            .and_then(|s| s.sheet.as_ref())
            .and_then(|s| s.drawing.sheet_symbol(i))
        else {
            return;
        };
        if self.symbol.of != (cur, i) || self.symbol.was != was {
            self.symbol = SymbolForm {
                of: (cur, i),
                now: was.clone(),
                was,
            };
        }
        let mut s = self.symbol.now.clone();
        let target = self.sheet_slot(&s.file);
        let ports = target.map(|t| self.ports_of(t));
        let sheets: Vec<String> = (0..self.slots.len())
            .filter(|&k| k != cur)
            .map(|k| self.sheet_file(k))
            .collect();
        let missing: Vec<String> = (ports.iter().flatten())
            .filter(|p| !s.entries.iter().any(|e| e.name.eq_ignore_ascii_case(p)))
            .cloned()
            .collect();
        let (mut open, mut make) = (false, false);
        let amber = Color32::from_rgb(230, 160, 40);
        ui.push_id(("symbol", at), |ui| {
            ui.label(RichText::new("Sheet symbol").strong());
            egui::Grid::new("symbol").num_columns(2).show(ui, |ui| {
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(150.0))
                    .on_hover_text("The channel: CH1, or Repeat(CH,1,4) for four from one symbol");
                ui.end_row();
                ui.label("Sheet");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut s.file).desired_width(150.0));
                    egui::ComboBox::from_id_salt("sheets")
                        .width(20.0)
                        .selected_text("")
                        .show_ui(ui, |ui| {
                            for f in &sheets {
                                ui.selectable_value(&mut s.file, f.clone(), f);
                            }
                        });
                });
                ui.end_row();
                ui.label("");
                ui.horizontal(|ui| match target {
                    Some(t) if t != cur => open = ui.button("Open sheet").clicked(),
                    Some(_) => {
                        ui.colored_label(amber, "This is the sheet it is on.");
                    }
                    None => {
                        ui.colored_label(amber, "Not in the project.");
                        make = ui
                            .button("Make it")
                            .on_hover_text("A new sheet of that name, with a port for each entry")
                            .clicked();
                    }
                });
                ui.end_row();
                ui.label("Size");
                ui.horizontal(|ui| {
                    let mut w = s.max[0] - s.min[0];
                    let mut h = s.max[1] - s.min[1];
                    if ui.add(size_box(&mut w)).changed() {
                        s.max[0] = s.min[0] + (w / 50.0).round() * 50.0;
                    }
                    ui.label("×");
                    if ui.add(size_box(&mut h)).changed() {
                        s.min[1] = s.max[1] - (h / 50.0).round() * 50.0;
                    }
                    ui.label("mil");
                });
                ui.end_row();
            });
            ui.label("Entries");
            let mut gone = None;
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new("entries").num_columns(4).show(ui, |ui| {
                        let room = [0, 1, 2, 3].map(|k| (s.edge(k) - 50.0).max(50.0));
                        for (k, e) in s.entries.iter_mut().enumerate() {
                            let lost = (ports.as_ref()).is_some_and(|p| {
                                !p.iter().any(|p| p.eq_ignore_ascii_case(&e.name))
                            });
                            let mut t = egui::TextEdit::singleline(&mut e.name).desired_width(84.0);
                            if lost {
                                t = t.text_color(amber);
                            }
                            let r = ui.add_sized([84.0, 20.0], t);
                            if lost {
                                r.on_hover_text("Its sheet has no port of this name.");
                            }
                            let side = (e.side as usize).min(3);
                            egui::ComboBox::from_id_salt(("side", k))
                                .width(60.0)
                                .selected_text(SIDES[side])
                                .show_ui(ui, |ui| {
                                    for (n, name) in SIDES.iter().enumerate() {
                                        ui.selectable_value(&mut e.side, n as u8, *name);
                                    }
                                });
                            let r = ui
                                .add(egui::DragValue::new(&mut e.dist).speed(2.0).suffix(" mil"))
                                .on_hover_text("From the top edge, or from the left edge");
                            if r.changed() || side != e.side as usize {
                                let room = room[(e.side as usize).min(3)];
                                e.dist = ((e.dist / 50.0).round() * 50.0).clamp(50.0, room);
                            }
                            if ui.small_button("×").on_hover_text("Delete entry").clicked() {
                                gone = Some(k);
                            }
                            ui.end_row();
                        }
                    });
                });
            if let Some(k) = gone {
                s.entries.remove(k);
            }
            ui.horizontal(|ui| {
                for (side, label) in [(0, "+ Left"), (1, "+ Right")] {
                    if ui.button(label).clicked() {
                        let name = (1..)
                            .map(|n| format!("E{n}"))
                            .find(|n| !s.entries.iter().any(|e| e.name == *n))
                            .unwrap_or_default();
                        s.add_entry(&name, side);
                    }
                }
                if !missing.is_empty()
                    && ui
                        .button(format!("+ {} from ports", missing.len()))
                        .on_hover_text(format!(
                            "The sheet's ports with no entry yet: {}",
                            missing.join(", ")
                        ))
                        .clicked()
                {
                    for p in &missing {
                        let on = |k: u8| s.entries.iter().filter(|e| e.side == k).count();
                        let side = u8::from(on(1) < on(0));
                        s.add_entry(p, side);
                    }
                }
            });
        });
        // A smaller box still holds its entries.
        s.fit();
        self.symbol.now = s.clone();
        let busy = ui.memory(|m| m.focused().is_some()) || ui.input(|i| i.pointer.any_down());
        let whole =
            !s.file.trim().is_empty() && s.entries.iter().all(|e| !e.name.trim().is_empty());
        if !busy && whole && s != self.symbol.was {
            self.edit(|sh| sh.drawing.set_sheet_symbol(i, &s));
        }
        if make {
            self.make_sheet(&s);
        } else if let Some(t) = target.filter(|_| open) {
            self.select_sheet(t);
        }
    }
}
