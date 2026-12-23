//! The properties of the selected part: designator, value, footprint and
//! description, and its datasheet.

use super::*;

impl Schematics {
    /// The footprints of the open libraries that fit part `pi` (as many
    /// pads as it has pins), to pick one.
    fn pick_footprint(&self, ui: &mut egui::Ui, pi: usize) -> Option<String> {
        let sheet = self.slots.get(self.current)?.sheet.as_ref()?;
        let part = sheet.drawing.parts.get(pi)?;
        // Every unit's pins; units on other sheets are not counted.
        let units: Vec<u32> = (sheet.drawing.parts.iter().enumerate())
            .filter(|(_, p)| p.designator == part.designator)
            .map(|(i, _)| i as u32)
            .collect();
        let pins: HashSet<&str> = (sheet.drawing.pins.iter())
            .filter(|p| units.contains(&p.part))
            .map(|p| p.number.as_str())
            .collect();
        let mut picked = None;
        let mut any = false;
        egui::ScrollArea::vertical()
            .max_height(260.0)
            .show(ui, |ui| {
                for f in self.libs.footprints() {
                    let pads: HashSet<&str> = (f.pads.iter())
                        .map(|p| p.name.as_str())
                        .filter(|n| !n.is_empty())
                        .collect();
                    if pads != pins {
                        continue;
                    }
                    any = true;
                    let r = ui.selectable_label(false, &f.name);
                    if r.on_hover_text(&f.description).clicked() {
                        picked = Some(f.name.clone());
                    }
                }
            });
        if !any {
            ui.weak("No open library has one with these pins.");
        }
        picked
    }

    /// The form for the selected part; `at` tells its copies apart.
    pub fn part_form(&mut self, ui: &mut egui::Ui, at: &str, scene: Option<&Scene>) {
        let cur = self.current;
        let Some(pi) = self.sel_part else { return };
        let found = self
            .slots
            .get(cur)
            .and_then(|s| s.sheet.as_ref())
            .and_then(|sheet| {
                let p = sheet.drawing.parts.get(pi)?;
                let sym = sheet.symbols.get(p.symbol)?;
                Some((
                    p.designator.clone(),
                    sym.value.clone().unwrap_or_default(),
                    sym.library_ref.clone(),
                    sym.description.clone(),
                    sym.footprint.clone(),
                ))
            });
        if let Some((name, value, lib, desc, foot)) = found {
            if self.edit_for != Some((cur, pi)) {
                self.edit_for = Some((cur, pi));
                self.edit_name = name.clone();
                self.edit_value = value.clone();
                self.edit_desc = desc.clone();
                self.edit_foot = foot.clone();
            }
            ui.label(RichText::new(&name).strong().size(16.0));
            let mut apply = false;
            egui::Grid::new(("part_fields", at))
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Designator");
                    let r = ui.text_edit_singleline(&mut self.edit_name);
                    apply |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.end_row();
                    ui.label("Value");
                    let r = ui.text_edit_singleline(&mut self.edit_value);
                    apply |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.end_row();
                    ui.label("Footprint");
                    ui.horizontal(|ui| {
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut self.edit_foot)
                                .desired_width(ui.available_width() - 30.0),
                        );
                        apply |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.menu_button("…", |ui| {
                            if let Some(f) = self.pick_footprint(ui, pi) {
                                self.edit_foot = f;
                                apply = true;
                                ui.close_menu();
                            }
                        });
                    });
                    ui.end_row();
                    ui.label("Description");
                    let r = ui.add(
                        egui::TextEdit::multiline(&mut self.edit_desc)
                            .desired_rows(2)
                            .hint_text("what the part does, notes…"),
                    );
                    apply |= r.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.ctrl);
                    ui.end_row();
                });
            let changed = self.edit_name.trim() != name
                || self.edit_value.trim() != value
                || self.edit_foot.trim() != foot
                || self.edit_desc.trim() != desc.trim();
            let mut copy = false;
            ui.horizontal(|ui| {
                    if ui
                        .add_enabled(changed, egui::Button::new("Apply"))
                        .clicked()
                    {
                        apply = true;
                    }
                    copy = ui
                        .button("Copy part")
                        .on_hover_text("A copy beside it with the next free designator and the same footprint (Ctrl+D)")
                        .clicked();
                });
            if copy {
                self.copy_part(pi, scene);
            }
            if apply && changed {
                let (new_name, new_value) = (
                    self.edit_name.trim().to_string(),
                    self.edit_value.trim().to_string(),
                );
                let taken = new_name != name
                    && self.slots.iter().filter_map(|s| s.sheet.as_ref()).any(|s| {
                        s.drawing
                            .parts
                            .iter()
                            .any(|p| p.designator.eq_ignore_ascii_case(&new_name))
                    });
                if new_name.is_empty() || taken {
                    self.note = Some(format!(
                        "{new_name} is already used; pick another designator."
                    ));
                } else {
                    if new_name != name {
                        // Every unit of a multi-part component shares the name.
                        let was = self
                            .renames
                            .remove(&name.to_ascii_uppercase())
                            .unwrap_or_else(|| name.to_ascii_uppercase());
                        self.renames.insert(new_name.to_ascii_uppercase(), was);
                        let first = self
                            .original_renames
                            .remove(&name.to_ascii_uppercase())
                            .unwrap_or_else(|| name.to_ascii_uppercase());
                        self.original_renames
                            .insert(new_name.to_ascii_uppercase(), first);
                    }
                    let (n2, v2, old) = (new_name.clone(), new_value.clone(), name.clone());
                    let d2 = self.edit_desc.trim().to_string();
                    let f2 = self.edit_foot.trim().to_string();
                    self.edit(move |sheet| {
                        let units: Vec<usize> = sheet
                            .drawing
                            .parts
                            .iter()
                            .enumerate()
                            .filter(|(_, p)| p.designator == old)
                            .map(|(i, _)| i)
                            .collect();
                        for i in units {
                            if n2 != old {
                                sheet.drawing.rename_part(i, &n2);
                            }
                            sheet.set_value(i, &v2);
                            let k = sheet.drawing.parts[i].symbol;
                            if let Some(y) = sheet.symbols.get_mut(k) {
                                y.description = d2.clone();
                                y.footprint = f2.clone();
                            }
                        }
                    });
                    self.edit_for = None;
                    self.note =
                        Some("Changed on the sheet. Update PCB carries it to the board.".into());
                }
            }
            ui.label(RichText::new(&lib).weak());
            // The datasheet, searched on the web for the selected part.
            ui.separator();
            ui.label(RichText::new("Datasheet").strong());
            match crate::datasheet::part_number(&value, &lib) {
                Some(pn) => {
                    let ctx = ui.ctx().clone();
                    let mut retry = false;
                    match self.datasheet.get(&pn, &ctx) {
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(format!("Searching the web for {pn}…"));
                            });
                        }
                        Some(Ok(found)) => {
                            for f in found {
                                let t = if f.title.is_empty() { &f.url } else { &f.title };
                                ui.hyperlink_to(t, &f.url).on_hover_text(&f.url);
                            }
                        }
                        Some(Err(e)) => {
                            ui.label(RichText::new(format!("{pn}: {e}")).weak());
                            retry = ui.small_button("Search again").clicked();
                        }
                    }
                    if retry {
                        self.datasheet.retry(&pn);
                    }
                    ui.hyperlink_to(
                        format!("Search for {pn} in the browser"),
                        crate::datasheet::search_url(&pn),
                    );
                }
                None => {
                    ui.label(
                        RichText::new("No part number in its value or library name.")
                            .weak()
                            .small(),
                    );
                    let q = if value.is_empty() { &lib } else { &value };
                    ui.hyperlink_to("Search in the browser", crate::datasheet::search_url(q));
                }
            }
        }
    }

    pub fn part_selected(&self) -> bool {
        self.sel_part.is_some()
    }

    /// What Properties shows with nothing selected: the sheet.
    pub fn sheet_summary(&mut self, ui: &mut egui::Ui) {
        let Some(slot) = self.slots.get(self.current) else {
            return;
        };
        ui.label(RichText::new(&slot.name).strong().size(16.0));
        let Some(sheet) = &slot.sheet else { return };
        let d = &sheet.drawing;
        if let Some(n) = self.sel_net.and_then(|n| d.nets.get(n)) {
            let name = n.name.as_deref().unwrap_or("Unnamed net");
            ui.label(format!("Net {name}, on this sheet:"));
            let mut pins: Vec<String> = (n.pins.iter())
                .filter_map(|&i| {
                    let pin = d.pins.get(i as usize)?;
                    let part = d.parts.get(pin.part as usize)?;
                    let name = pin.name.replace('\\', "");
                    let name = if name == pin.number { "" } else { &name };
                    Some(format!("{}.{}  {name}", part.designator, pin.number))
                })
                .collect();
            pins.sort();
            egui::ScrollArea::vertical()
                .id_salt("net_pins")
                .show(ui, |ui| {
                    for p in pins {
                        ui.label(p);
                    }
                });
            return;
        }
        egui::Grid::new("sheet_sum").num_columns(2).show(ui, |ui| {
            let paper = trace_core::sheet_template::PAPERS
                .iter()
                .find(|(_, s)| (s[0] - d.size[0]).hypot(s[1] - d.size[1]) < 20.0)
                .map(|p| format!("{}, ", p.0))
                .unwrap_or_default();
            for (name, text) in [
                (
                    "Paper",
                    format!("{paper}{:.0} × {:.0} mil", d.size[0], d.size[1]),
                ),
                ("Parts", d.parts.len().to_string()),
                ("Nets", d.nets.len().to_string()),
            ] {
                ui.label(name);
                ui.label(text);
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Place part…").clicked() {
                self.place_part();
            }
            if ui.button("Template…").clicked() {
                self.open_template();
            }
            if ui.button("Check (ERC)").clicked() {
                self.run_erc();
            }
        });
        ui.weak("Click a part, wire or label to see and change it here.");
    }
}
