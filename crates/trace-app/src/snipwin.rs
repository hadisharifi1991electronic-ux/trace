//! The Snippets window (Altium's Snippets panel): saved selections in a
//! folder, each placed on the board like a paste, and the selection kept
//! as a new one.

use eframe::egui::{self, RichText};
use std::path::PathBuf;
use trace_core::select::{Clip, Sel};
use trace_core::snippet::{Snippet, EXT};
use trace_core::Board;

pub struct SnipWindow {
    pub open: bool,
    folder: PathBuf,
    name: String,
    list: Option<Vec<(PathBuf, Result<Snippet, String>)>>,
    note: Option<(String, bool)>,
}

impl Default for SnipWindow {
    fn default() -> Self {
        SnipWindow {
            open: false,
            folder: default_folder(),
            name: String::new(),
            list: None,
            note: None,
        }
    }
}

/// Trace's snippets folder: beside its other user data.
fn default_folder() -> PathBuf {
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    var("LOCALAPPDATA")
        .or_else(|| var("XDG_DATA_HOME"))
        .or_else(|| var("HOME").map(|h| h.join(".local").join("share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Trace")
        .join("snippets")
}

fn file_name(name: &str) -> String {
    let t: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_ .".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{}.{EXT}", t.trim())
}

impl SnipWindow {
    fn read(&mut self) {
        let mut v: Vec<(PathBuf, Result<Snippet, String>)> = std::fs::read_dir(&self.folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case(EXT)))
            .map(|p| {
                let s = std::fs::read_to_string(&p)
                    .map_err(|e| e.to_string())
                    .and_then(|t| Snippet::from_json(&t));
                (p, s)
            })
            .collect();
        v.sort_by_key(|(p, _)| p.file_name().map(|n| n.to_ascii_lowercase()));
        self.list = Some(v);
    }

    /// The window; returns a snippet's copy to place.
    pub fn show(&mut self, ctx: &egui::Context, board: &Board, sel: &Sel) -> Option<Clip> {
        if !self.open {
            return None;
        }
        if self.list.is_none() {
            self.read();
        }
        let mut out = None;
        let mut open = self.open;
        egui::Window::new("Snippets")
            .open(&mut open)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Folder");
                    ui.label(RichText::new(self.folder.display().to_string()).weak());
                    if ui.small_button("Change…").clicked() {
                        if let Some(d) = rfd::FileDialog::new().set_directory(&self.folder).pick_folder() {
                            self.folder = d;
                            self.list = None;
                        }
                    }
                    if ui.small_button("Refresh").clicked() {
                        self.list = None;
                    }
                });
                ui.separator();
                let mut delete = None;
                match &self.list {
                    Some(l) if !l.is_empty() => {
                        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                            egui::Grid::new("snips").striped(true).num_columns(3).show(ui, |ui| {
                                for (i, (p, s)) in l.iter().enumerate() {
                                    match s {
                                        Ok(s) => {
                                            ui.label(RichText::new(&s.name).strong())
                                                .on_hover_text(p.display().to_string());
                                            ui.label(s.describe());
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .button("Place")
                                                    .on_hover_text("Put it at the cursor, selected, as a paste: parts get new designators and no nets")
                                                    .clicked()
                                                {
                                                    out = Some(s.clip.clone());
                                                }
                                                if ui.small_button("Delete").clicked() {
                                                    delete = Some(i);
                                                }
                                            });
                                        }
                                        Err(e) => {
                                            ui.label(p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()));
                                            ui.colored_label(egui::Color32::from_rgb(220, 90, 80), e);
                                            ui.label("");
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                        });
                    }
                    _ => {
                        ui.weak("No snippets yet: select parts and copper, name it below and keep it.");
                    }
                }
                if let Some(i) = delete {
                    if let Some((p, _)) = self.list.as_ref().and_then(|l| l.get(i)) {
                        if let Err(e) = std::fs::remove_file(p) {
                            self.note = Some((e.to_string(), true));
                        }
                    }
                    self.list = None;
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(180.0));
                    let ok = !sel.is_empty() && !self.name.trim().is_empty();
                    if ui
                        .add_enabled(ok, egui::Button::new("Keep the selection"))
                        .on_hover_text("Save what is selected as a snippet in the folder")
                        .clicked()
                    {
                        let made = Snippet::of(board, sel, &self.name).and_then(|s| {
                            std::fs::create_dir_all(&self.folder).map_err(|e| e.to_string())?;
                            let p = self.folder.join(file_name(&s.name));
                            std::fs::write(&p, s.to_json()).map_err(|e| e.to_string())?;
                            Ok(format!("Kept {} ({})", s.name, s.describe()))
                        });
                        self.note = Some(match made {
                            Ok(m) => (m, false),
                            Err(e) => (e, true),
                        });
                        self.list = None;
                    }
                });
                if sel.is_empty() {
                    ui.weak("Select something on the board to keep it.");
                }
                if let Some((m, bad)) = &self.note {
                    let t = RichText::new(m);
                    ui.label(if *bad { t.color(egui::Color32::from_rgb(220, 90, 80)) } else { t });
                }
            });
        self.open = open;
        out
    }
}
