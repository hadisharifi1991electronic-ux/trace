//! A board part's designator, value and the nets of its pads, in
//! Properties.

use crate::App;
use eframe::egui::{self, RichText};
use trace_core::edit::Edit;
use trace_core::part_edit;

/// A row of the pad list: the pads of one name and the net they are on.
struct Row {
    name: String,
    pads: Vec<usize>,
    net: String,
}

impl App {
    /// A text box that gives its text when it is left after a change;
    /// Escape leaves it as it was.
    fn word_field(&mut self, ui: &mut egui::Ui, key: &'static str, now: &str) -> Option<String> {
        let buf = (self.panes.fields)
            .entry(key)
            .or_insert_with(|| now.to_string());
        let r = ui.add(egui::TextEdit::singleline(buf).desired_width(130.0));
        if r.lost_focus() {
            let text = buf.trim().to_string();
            self.panes.fields.remove(key);
            let left = ui.input(|i| i.key_pressed(egui::Key::Escape));
            return (!left && text != now).then_some(text);
        }
        if !r.has_focus() {
            *buf = now.to_string();
        }
        None
    }

    /// The designator and value rows of part `i`; what they change.
    pub(crate) fn part_words(
        &mut self,
        ui: &mut egui::Ui,
        i: usize,
    ) -> Option<(String, Vec<Edit>)> {
        let c = self.scene.as_ref()?.board.components.get(i)?.clone();
        let mut out = None;
        ui.label(RichText::new("Designator").weak());
        if let Some(to) = self.word_field(ui, "part_name", &c.designator) {
            match part_edit::rename(&self.scene.as_ref()?.board, i, &to) {
                Ok(e) => out = Some((format!("Renamed {} to {to}", c.designator), e)),
                Err(e) => self.message = Some((e, true)),
            }
        }
        ui.end_row();
        ui.label(RichText::new("Value").weak());
        let was = c.param(&["Value", "Comment"]).unwrap_or("").to_string();
        if let Some(to) = self.word_field(ui, "part_value", &was) {
            let e = part_edit::set_value(&self.scene.as_ref()?.board, i, &to);
            out = Some((format!("Changed the value of {}", c.designator), e));
        }
        ui.end_row();
        out
    }

    /// The pads of part `i` with their nets, which can be typed or picked.
    pub(crate) fn part_pads(&mut self, ui: &mut egui::Ui, i: usize) -> Option<(String, Vec<Edit>)> {
        let b = &self.scene.as_ref()?.board;
        let mut rows: Vec<Row> = Vec::new();
        for (k, p) in b.geometry.pads.iter().enumerate() {
            if p.component != Some(i as u32) {
                continue;
            }
            let net = p.net.and_then(|n| b.nets.get(n as usize));
            let net = net.map_or("", |n| &n.name);
            match rows.iter_mut().find(|r| r.name == p.name && r.net == net) {
                Some(r) => r.pads.push(k),
                None => rows.push(Row {
                    name: p.name.clone(),
                    pads: vec![k],
                    net: net.into(),
                }),
            }
        }
        if rows.is_empty() {
            return None;
        }
        rows.sort_by(|a, b| trace_core::variant::natural(&a.name, &b.name));
        let mut nets: Vec<String> = b.nets.iter().map(|n| n.name.clone()).collect();
        nets.sort();
        let mut to: Option<(usize, String)> = None;
        egui::CollapsingHeader::new(format!("Pads and nets ({})", rows.len()))
            .id_salt("prop_pads")
            .default_open(rows.len() <= 8)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("prop_pads_s")
                    .max_height(320.0)
                    .show(ui, |ui| {
                        egui::Grid::new("prop_pads_g")
                            .num_columns(3)
                            .show(ui, |ui| {
                                for (k, r) in rows.iter().enumerate() {
                                    ui.label(&r.name);
                                    let id = r.pads[0];
                                    let buf = (self.panes.pad_nets)
                                        .entry(id)
                                        .or_insert_with(|| r.net.clone());
                                    let e = ui
                                        .add_sized(
                                            [130.0, 20.0],
                                            egui::TextEdit::singleline(buf).hint_text("no net"),
                                        )
                                        .on_hover_text(
                                            "A name the board does not have makes a new net",
                                        );
                                    if e.lost_focus() {
                                        let left = ui.input(|i| i.key_pressed(egui::Key::Escape));
                                        if !left && buf.trim() != r.net {
                                            to = Some((k, buf.trim().to_string()));
                                        }
                                        self.panes.pad_nets.remove(&id);
                                    } else if !e.has_focus() {
                                        *buf = r.net.clone();
                                    }
                                    ui.menu_button("…", |ui| {
                                        egui::ScrollArea::vertical().max_height(260.0).show(
                                            ui,
                                            |ui| {
                                                for n in &nets {
                                                    if ui.selectable_label(*n == r.net, n).clicked()
                                                    {
                                                        to = Some((k, n.clone()));
                                                        ui.close_menu();
                                                    }
                                                }
                                                if nets.is_empty() {
                                                    ui.weak("No nets yet: type a name.");
                                                }
                                            },
                                        );
                                    });
                                    ui.end_row();
                                }
                            });
                    });
            });
        let (k, name) = to?;
        let r = &rows[k];
        let b = &self.scene.as_ref()?.board;
        let pads: Vec<(usize, &str)> = r.pads.iter().map(|&p| (p, name.as_str())).collect();
        let e = part_edit::connect(b, &pads)?;
        let part = &b.components.get(i)?.designator;
        let what = if name.is_empty() {
            format!("Took {part}-{} off its net", r.name)
        } else {
            format!("Put {part}-{} on net {name}", r.name)
        };
        // The copper on the pads goes with them.
        let mut to = b.clone();
        let mut edits = vec![e];
        trace_core::edit::apply_all(&mut to, &edits);
        let copper = trace_core::netfollow::follow(&to, Some(&r.pads));
        let what = match trace_core::netfollow::count(&copper) {
            0 => what,
            n => format!("{what}, with {}", trace_core::netfollow::told(n)),
        };
        edits.extend(copper);
        Some((what, edits))
    }
}
