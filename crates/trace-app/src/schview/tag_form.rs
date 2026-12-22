//! The properties of a placed net label, port or power port: a form in the
//! Navigator and Properties panels, and a window on a double click.

use super::*;
use trace_altium::{restyle_tag, tag_look, TagLook, POWER_STYLES};
use trace_core::sch_tidy::port_length;

const ARROWS: [&str; 4] = ["None", "Left", "Right", "Both"];
const ARROWS_UP: [&str; 4] = ["None", "Bottom", "Top", "Both"];

impl Schematics {
    /// The selected label, port or power port, when it is all that is
    /// selected.
    pub fn tag_selected(&self) -> Option<usize> {
        let t = self.sel_tag.filter(|_| self.sel.len() == 1)?;
        let d = &self.slots.get(self.current)?.sheet.as_ref()?.drawing;
        let kind = d.tags.get(t)?.kind;
        matches!(kind, TagKind::Label | TagKind::Port | TagKind::Power).then_some(t)
    }

    /// The form for the selected tag; `at` tells its copies apart.
    pub fn tag_form(&mut self, ui: &mut egui::Ui, at: &str) {
        let Some(t) = self.tag_selected() else {
            return;
        };
        let cur = self.current;
        let Some(sheet) = self.slots[cur].sheet.as_ref() else {
            return;
        };
        let d = &sheet.drawing;
        let tag = &d.tags[t];
        let (text, kind) = (tag.text.clone(), tag.kind);
        let look = tag_look(d, t);
        let size = tag
            .graphic
            .and_then(|i| d.texts.get(i as usize))
            .map_or(100.0, |x| x.size);
        // With both ends in use a port's length can't change.
        let fixed = tag.at.iter().all(|&p| d.end_used(t, p));
        let vertical = tag.at.len() == 2 && (tag.at[0][0] - tag.at[1][0]).abs() < 0.5;
        if self.edit_for != Some((cur, usize::MAX - t)) {
            self.edit_for = Some((cur, usize::MAX - t));
            self.edit_tag = text.clone();
        }
        let mut name = text.clone();
        let mut new = look;
        ui.push_id(at, |ui| {
            let title = match kind {
                TagKind::Power => "Power port",
                TagKind::Port => "Port",
                _ => "Net label",
            };
            ui.label(RichText::new(title).strong());
            egui::Grid::new("tag").num_columns(2).show(ui, |ui| {
                ui.label("Net");
                let r = ui.add(egui::TextEdit::singleline(&mut self.edit_tag).desired_width(150.0));
                if r.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    && !self.edit_tag.trim().is_empty()
                {
                    name = self.edit_tag.trim().to_string();
                }
                ui.end_row();
                match &mut new {
                    Some(TagLook::Power { style, show, .. }) => {
                        ui.label("Symbol");
                        let shown = POWER_STYLES
                            .iter()
                            .find(|s| Some(s.0) == *style)
                            .map_or("Its own", |s| s.1);
                        egui::ComboBox::from_id_salt("style")
                            .selected_text(shown)
                            .show_ui(ui, |ui| {
                                for (k, n) in POWER_STYLES {
                                    ui.selectable_value(style, Some(k), n);
                                }
                            });
                        ui.end_row();
                        ui.label("");
                        ui.add_enabled(style.is_some(), egui::Checkbox::new(show, "Show its name"));
                        ui.end_row();
                    }
                    Some(TagLook::Port { arrows, length, .. }) => {
                        let names = if vertical { ARROWS_UP } else { ARROWS };
                        ui.label("Arrow");
                        egui::ComboBox::from_id_salt("arrow")
                            .selected_text(names[(*arrows).clamp(0, 3) as usize])
                            .show_ui(ui, |ui| {
                                for (k, n) in names.iter().enumerate() {
                                    ui.selectable_value(arrows, k as i64, *n);
                                }
                            });
                        ui.end_row();
                        ui.label("Length");
                        ui.horizontal(|ui| {
                            ui.add_enabled_ui(!fixed, |ui| {
                                if ui.small_button("−").clicked() {
                                    *length = (*length - 100.0).max(100.0);
                                }
                                ui.label(format!("{length:.0} mil"));
                                if ui.small_button("+").clicked() {
                                    *length += 100.0;
                                }
                            })
                            .response
                            .on_disabled_hover_text("Both of its ends are connected.");
                        });
                        ui.end_row();
                    }
                    None => {}
                }
            });
            ui.label(
                RichText::new("Enter renames it. Delete removes it.")
                    .weak()
                    .small(),
            );
        });
        if name == text && new == look {
            return;
        }
        // A port grows with its name, where it can.
        if let Some(TagLook::Port { length, .. }) = &mut new {
            if name != text && !fixed {
                let need = (port_length(&name, size) / 100.0).ceil() * 100.0;
                *length = length.max(need);
            }
        }
        self.edit(|s| {
            let d = &mut s.drawing;
            if !new.is_some_and(|l| restyle_tag(d, t, &name, l)) {
                d.rename_tag(t, &name);
            }
        });
        self.edit_for = None;
    }

    /// The form in a window of its own, from a double click.
    pub fn tag_window(&mut self, ctx: &egui::Context) {
        if !self.tag_open {
            return;
        }
        if self.tag_selected().is_none() {
            self.tag_open = false;
            return;
        }
        let mut open = true;
        egui::Window::new("Net name properties")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(260.0)
            .show(ctx, |ui| self.tag_form(ui, "window"));
        self.tag_open = open;
    }
}
