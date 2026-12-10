//! The Sheet Template window: paper, border zones and title block fields,
//! put on this sheet or every open sheet (one undo step), saved to and
//! read from a .tracetpl file.

use super::Schematics;
use eframe::egui;
use trace_core::sheet_template::{self, SheetTemplate, PAPERS};

#[derive(Default)]
pub struct TplState {
    pub open: bool,
    tpl: SheetTemplate,
    note: Option<(String, bool)>,
}

impl Schematics {
    pub fn open_template(&mut self) {
        self.tpl.open = true;
    }

    /// Puts the template on the open sheets (`all`) or the current one.
    fn apply_template(&mut self, all: bool) -> usize {
        let t = self.tpl.tpl.clone();
        let pages = self.slots.iter().filter(|s| s.sheet.is_some()).count();
        let mut group = Vec::new();
        let mut page = 0;
        for (i, slot) in self.slots.iter_mut().enumerate() {
            let Some(sh) = slot.sheet.as_mut() else {
                continue;
            };
            page += 1;
            if !all && i != self.current {
                continue;
            }
            let before = sh.clone();
            let file = slot
                .path
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_else(|| slot.name.clone());
            sheet_template::apply(&mut sh.drawing, &t, &file, page, pages);
            group.push((i, before));
        }
        let n = group.len();
        if n > 0 {
            let touched: Vec<usize> = group.iter().map(|g| g.0).collect();
            self.undo.push(group);
            self.redo.clear();
            for i in touched {
                self.after_edit(i);
            }
            self.dirty = true;
            self.needs_fit = true;
        }
        n
    }

    pub(super) fn template_window(&mut self, ctx: &egui::Context) {
        if !self.tpl.open {
            return;
        }
        let mut open = true;
        let mut act: Option<bool> = None;
        let st = &mut self.tpl;
        egui::Window::new("Sheet Template")
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut st.tpl.name);
                });
                ui.horizontal(|ui| {
                    ui.label("Paper");
                    let shown = if st.tpl.paper.is_empty() {
                        "each sheet's own"
                    } else {
                        st.tpl.paper.as_str()
                    };
                    egui::ComboBox::from_id_salt("tpl_paper")
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut st.tpl.paper, String::new(), "each sheet's own");
                            for (p, s) in PAPERS {
                                ui.selectable_value(
                                    &mut st.tpl.paper,
                                    p.to_string(),
                                    format!("{p} ({:.0} x {:.0} mm)", s[0] * 0.0254, s[1] * 0.0254),
                                );
                            }
                        });
                    ui.checkbox(&mut st.tpl.zones, "zones (1, 2, 3… / A, B, C…)")
                        .on_hover_text("Grid references round the border, for finding things on a printed sheet");
                });
                ui.separator();
                egui::Grid::new("tpl_fields").num_columns(2).show(ui, |ui| {
                    for f in sheet_template::FIELDS {
                        if !st.tpl.fields.iter().any(|(k, _)| k == f) {
                            st.tpl.fields.push((f.to_string(), String::new()));
                        }
                        let label = match f {
                            "Drawn" => "Drawn by",
                            other => other,
                        };
                        ui.label(label);
                        if let Some((_, v)) = st.tpl.fields.iter_mut().find(|(k, _)| k == f) {
                            ui.add(egui::TextEdit::singleline(v).desired_width(260.0));
                        }
                        ui.end_row();
                    }
                });
                ui.label(
                    egui::RichText::new("The sheet title, file name, size and \"Sheet n of N\" are filled in for each sheet.")
                        .small(),
                );
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Apply to this sheet").clicked() {
                        act = Some(false);
                    }
                    if ui
                        .button("Apply to all open sheets")
                        .on_hover_text("One step: Ctrl+Z undoes it on every sheet")
                        .clicked()
                    {
                        act = Some(true);
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button("Load…").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Trace sheet template", &["tracetpl"])
                            .pick_file()
                        {
                            st.note = Some(match SheetTemplate::load(&p) {
                                Ok(t) => {
                                    st.tpl = t;
                                    (format!("Read {}", p.display()), false)
                                }
                                Err(e) => (format!("{}: {e}", p.display()), true),
                            });
                        }
                    }
                    if ui.button("Save as…").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Trace sheet template", &["tracetpl"])
                            .set_file_name(format!("{}.tracetpl", st.tpl.name))
                            .save_file()
                        {
                            st.note = Some(match st.tpl.save(&p) {
                                Ok(()) => (format!("Saved {}", p.display()), false),
                                Err(e) => (format!("{}: {e}", p.display()), true),
                            });
                        }
                    }
                });
                if let Some((t, err)) = &st.note {
                    let c = if *err {
                        egui::Color32::from_rgb(230, 90, 80)
                    } else {
                        ui.visuals().text_color()
                    };
                    ui.colored_label(c, t);
                }
            });
        if let Some(all) = act {
            let n = self.apply_template(all);
            self.tpl.note = Some((
                format!(
                    "Template put on {n} sheet{} (Ctrl+Z undoes it)",
                    if n == 1 { "" } else { "s" }
                ),
                false,
            ));
        }
        self.tpl.open = open;
    }
}
