//! The properties of placed net labels, ports and power ports: a form in
//! the Navigator and Properties panels, and a window on a double click.

use super::*;
use trace_altium::{restyle_tag, tag_look, TagLook, POWER_STYLES};
use trace_core::sch_tidy::port_length;

const ARROWS: [&str; 4] = ["None", "Left", "Right", "Both"];
const ARROWS_UP: [&str; 4] = ["None", "Bottom", "Top", "Both"];

/// The names `typed` gives to `n` tags: a bus name of as many members
/// (D[0..7] on eight) one each, else the same for all.
fn names_for(typed: &str, n: usize) -> Vec<String> {
    match trace_core::bus_members(typed) {
        Some(m) if n > 1 && m.len() == n => m,
        _ => vec![typed.to_string(); n],
    }
}

impl Schematics {
    /// The selected labels, ports or power ports, when all that is
    /// selected is of one of these kinds; down the sheet, then across.
    pub fn tags_selected(&self) -> Vec<usize> {
        let d = (self.slots.get(self.current))
            .and_then(|s| s.sheet.as_ref())
            .map(|s| &s.drawing);
        let Some(d) = d.filter(|_| self.sel.len() == self.sel.tags.len()) else {
            return Vec::new();
        };
        let mut all = self.sel.tags.clone();
        let kind = all.first().and_then(|&t| d.tags.get(t)).map(|t| t.kind);
        let same = |&t: &usize| d.tags.get(t).is_some_and(|g| Some(g.kind) == kind);
        if !matches!(kind, Some(TagKind::Label | TagKind::Port | TagKind::Power))
            || !all.iter().all(same)
        {
            return Vec::new();
        }
        let at = |t: usize| d.tags[t].at.first().copied().unwrap_or_default();
        all.sort_by(|&a, &b| {
            let (a, b) = (at(a), at(b));
            b[1].total_cmp(&a[1]).then(a[0].total_cmp(&b[0]))
        });
        all
    }

    /// The form for the selected tags; `at` tells its copies apart.
    pub fn tag_form(&mut self, ui: &mut egui::Ui, at: &str) {
        let tags = self.tags_selected();
        let Some(&t) = tags.first() else {
            return;
        };
        let many = tags.len() > 1;
        let cur = self.current;
        let Some(sheet) = self.slots[cur].sheet.as_ref() else {
            return;
        };
        let d = &sheet.drawing;
        let tag = &d.tags[t];
        let kind = tag.kind;
        let one_name = tags.iter().all(|&k| d.tags[k].text == tag.text);
        let text = if one_name {
            tag.text.clone()
        } else {
            String::new()
        };
        let look = tag_look(d, t);
        let shown = tag.graphic.and_then(|i| d.texts.get(i as usize));
        let font = shown.map(|x| (x.size, x.color));
        // With both ends in use a port's length can't change.
        let fixed = |d: &Drawing, t: usize| d.tags[t].at.iter().all(|&p| d.end_used(t, p));
        let all_fixed = tags.iter().all(|&t| fixed(d, t));
        let vertical = tag.at.len() == 2 && (tag.at[0][0] - tag.at[1][0]).abs() < 0.5;
        if self.tags_for != (cur, tags.clone()) || self.tags_were != text {
            self.tags_for = (cur, tags.clone());
            self.tags_were = text.clone();
            self.edit_tag = text.clone();
        }
        let mut name = None;
        let mut new = look;
        let mut new_font = font;
        ui.push_id(("tag", at), |ui| {
            let title = match (kind, many) {
                (TagKind::Power, false) => "Power port".into(),
                (TagKind::Port, false) => "Port".into(),
                (_, false) => "Net label".into(),
                (TagKind::Power, _) => format!("{} power ports", tags.len()),
                (TagKind::Port, _) => format!("{} ports", tags.len()),
                _ => format!("{} net labels", tags.len()),
            };
            ui.label(RichText::new(title).strong());
            egui::Grid::new("tag").num_columns(2).show(ui, |ui| {
                ui.label("Net");
                let hint = if one_name { "" } else { "several names" };
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.edit_tag)
                        .hint_text(hint)
                        .desired_width(150.0),
                );
                let typed = self.edit_tag.trim();
                if r.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    && !typed.is_empty()
                    && typed != text
                {
                    name = Some(typed.to_string());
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
                            ui.add_enabled_ui(!all_fixed, |ui| {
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
                if let Some((size, color)) = &mut new_font {
                    ui.label("Text");
                    ui.horizontal(|ui| {
                        // Altium's fonts come in whole points, 10 mil each.
                        let drag = egui::DragValue::new(size)
                            .range(10.0..=2000.0)
                            .speed(2.0)
                            .suffix(" mil");
                        if ui.add(drag).changed() {
                            *size = (*size / 10.0).round() * 10.0;
                        }
                        ui.color_edit_button_srgb(color);
                    });
                    ui.end_row();
                }
            });
            let help = if many {
                format!(
                    "Enter names them all; D[0..{}] gives each its own, from the top down.",
                    tags.len() - 1
                )
            } else {
                "Enter renames it. Delete removes it.".into()
            };
            ui.label(RichText::new(help).weak().small());
        });
        if let (Some(a), Some(b)) = (font, new_font) {
            if a != b {
                let (size, color) = ((a.0 != b.0).then_some(b.0), (a.1 != b.1).then_some(b.1));
                let field = 20 + u8::from(color.is_some());
                let now = ui.input(|i| i.time);
                self.edit_run(field, now, |s| {
                    for &t in &tags {
                        s.drawing.style_tag(t, size, color);
                    }
                });
                return;
            }
        }
        if name.is_none() && new == look {
            return;
        }
        let names = name.map(|n| names_for(&n, tags.len()));
        let (old, new) = (look, new);
        self.edit(|s| {
            let d = &mut s.drawing;
            for (k, &t) in tags.iter().enumerate() {
                let was = d.tags[t].text.clone();
                let name = names.as_ref().map_or(&was, |n| &n[k]).clone();
                let size = (d.tags[t].graphic)
                    .and_then(|i| d.texts.get(i as usize))
                    .map_or(100.0, |x| x.size);
                // Each keeps its own look but for what was changed.
                let mut look = tag_look(d, t);
                match (&mut look, old, new) {
                    (
                        Some(TagLook::Power { style, show, .. }),
                        Some(TagLook::Power {
                            style: s0,
                            show: w0,
                            ..
                        }),
                        Some(TagLook::Power {
                            style: s1,
                            show: w1,
                            ..
                        }),
                    ) => {
                        if s0 != s1 {
                            *style = s1;
                        }
                        if w0 != w1 {
                            *show = w1;
                        }
                    }
                    (
                        Some(TagLook::Port { arrows, length, .. }),
                        Some(TagLook::Port {
                            arrows: a0,
                            length: l0,
                            ..
                        }),
                        Some(TagLook::Port {
                            arrows: a1,
                            length: l1,
                            ..
                        }),
                    ) => {
                        if a0 != a1 {
                            *arrows = a1;
                        }
                        if !fixed(d, t) {
                            if l0 != l1 {
                                *length = l1;
                            }
                            // A port grows with its name, where it can.
                            if name != was {
                                let need = (port_length(&name, size) / 100.0).ceil() * 100.0;
                                *length = length.max(need);
                            }
                        }
                    }
                    _ => {}
                }
                if !look.is_some_and(|l| restyle_tag(d, t, &name, l)) {
                    d.rename_tag(t, &name);
                }
            }
        });
    }

    /// The form in a window of its own, from a double click.
    pub fn tag_window(&mut self, ctx: &egui::Context) {
        if !self.tag_open {
            return;
        }
        if self.tags_selected().is_empty() {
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

#[cfg(test)]
mod tests {
    use super::names_for;

    #[test]
    fn a_range_names_each() {
        assert_eq!(names_for("D[0..2]", 3), ["D0", "D1", "D2"]);
        assert_eq!(names_for("D[2..0]", 3), ["D2", "D1", "D0"]);
        assert_eq!(names_for("D[0..7]", 1), ["D[0..7]"]);
        assert_eq!(names_for("GND", 2), ["GND", "GND"]);
    }
}
