//! File > New: a board, a schematic, and one more sheet.

use crate::keep::Leave;
use crate::scene::Scene;
use crate::App;
use eframe::egui;
use std::path::{Path, PathBuf};
use trace_core::newdoc::{self, NewBoard};
use trace_core::sheet_template::{paper_size, PAPERS};

#[derive(Clone, Debug, PartialEq)]
pub enum New {
    Board(NewBoard),
    Schematic { paper: String, title: String },
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Win {
    #[default]
    None,
    Board,
    Schematic,
    /// One more sheet for the open schematic.
    Sheet,
}

pub struct NewWin {
    win: Win,
    board: NewBoard,
    /// Then carry the open schematic to it.
    parts: bool,
    paper: String,
    name: String,
    title: String,
}

impl Default for NewWin {
    fn default() -> Self {
        NewWin {
            win: Win::None,
            board: NewBoard::default(),
            parts: true,
            paper: "A4".into(),
            name: String::new(),
            title: String::new(),
        }
    }
}

/// A length box in the units on show; `v` is in mil.
fn len(ui: &mut egui::Ui, mm: bool, v: &mut f64, max: f64) {
    let k = if mm { 0.0254 } else { 1.0 };
    let mut shown = *v * k;
    let d = egui::DragValue::new(&mut shown)
        .speed(if mm { 0.1 } else { 5.0 })
        .range(0.0..=max * k)
        .max_decimals(if mm { 3 } else { 2 })
        .suffix(if mm { " mm" } else { " mil" });
    if ui.add(d).changed() {
        *v = shown / k;
    }
}

impl App {
    /// The entries of File > New, also on the home page.
    pub(crate) fn new_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("PCB…").clicked() {
            ui.close_menu();
            self.new_board_window();
        }
        if ui.button("Schematic…").clicked() {
            ui.close_menu();
            self.new_schematic_window();
        }
        let on = !self.schem.is_empty() && self.schem.loading().is_none();
        let b = egui::Button::new("Sheet in this schematic…");
        if ui.add_enabled(on, b).clicked() {
            ui.close_menu();
            self.new_docs.win = Win::Sheet;
            self.new_docs.name = self.schem.free_name();
            self.new_docs.title.clear();
        }
    }

    pub(crate) fn new_board_window(&mut self) {
        self.new_docs.win = Win::Board;
    }

    pub(crate) fn new_schematic_window(&mut self) {
        self.new_docs.win = Win::Schematic;
        self.new_docs.title.clear();
    }

    pub(crate) fn new_window(&mut self, ctx: &egui::Context) {
        let win = self.new_docs.win;
        if win == Win::None {
            return;
        }
        let mm = self.studio.mm;
        let sheets = !self.schem.is_empty() && self.schem.loading().is_none();
        let (mut open, mut go) = (true, false);
        let w = &mut self.new_docs;
        let title = match win {
            Win::Board => "New PCB",
            Win::Schematic => "New schematic",
            _ => "New sheet",
        };
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos([480.0, 220.0])
            .show(ctx, |ui| {
                egui::Grid::new("new_g").num_columns(2).show(ui, |ui| {
                    if win == Win::Board {
                        let b = &mut w.board;
                        ui.label("Size");
                        ui.horizontal(|ui| {
                            len(ui, mm, &mut b.size[0], 100_000.0);
                            ui.label("×");
                            len(ui, mm, &mut b.size[1], 100_000.0);
                        });
                        ui.end_row();
                        ui.label("Corner radius");
                        len(ui, mm, &mut b.corner, 5000.0);
                        ui.end_row();
                        ui.label("Copper layers");
                        egui::ComboBox::from_id_salt("new_n")
                            .selected_text(b.copper.to_string())
                            .show_ui(ui, |ui| {
                                for n in [2, 4, 6, 8, 10, 12, 14, 16] {
                                    ui.selectable_value(&mut b.copper, n, n.to_string());
                                }
                            });
                        ui.end_row();
                        ui.label("Thickness");
                        len(ui, mm, &mut b.thickness, 400.0);
                        ui.end_row();
                        let made = newdoc::stackup(b.copper, b.thickness);
                        let t = made.total_thickness().mil();
                        if (t - b.thickness).abs() > 1.0 {
                            ui.label("");
                            ui.weak(format!("{} layers make {:.2} mm", b.copper, t * 0.0254));
                            ui.end_row();
                        }
                        if sheets {
                            ui.label("");
                            ui.checkbox(&mut w.parts, "Put the open schematic on it");
                            ui.end_row();
                        }
                        return;
                    }
                    if win == Win::Sheet {
                        ui.label("Name");
                        ui.text_edit_singleline(&mut w.name);
                        ui.end_row();
                    }
                    ui.label("Title");
                    ui.text_edit_singleline(&mut w.title);
                    ui.end_row();
                    ui.label("Paper");
                    egui::ComboBox::from_id_salt("new_p")
                        .selected_text(&w.paper)
                        .show_ui(ui, |ui| {
                            for (p, _) in PAPERS {
                                ui.selectable_value(&mut w.paper, p.to_string(), p);
                            }
                        });
                    ui.end_row();
                });
                let ready = match win {
                    Win::Board => w.board.size.iter().all(|&s| s >= 50.0),
                    Win::Sheet => !w.name.trim().is_empty(),
                    _ => true,
                };
                go = ui.add_enabled(ready, egui::Button::new("Create")).clicked();
            });
        if !open {
            self.new_docs.win = Win::None;
        }
        if !go {
            return;
        }
        self.new_docs.win = Win::None;
        let w = &self.new_docs;
        let (paper, title) = (w.paper.clone(), w.title.trim().to_string());
        match win {
            Win::Board => {
                let b = w.board.clone();
                self.new_doc(New::Board(b));
            }
            Win::Schematic => self.new_doc(New::Schematic { paper, title }),
            Win::Sheet => {
                let name = w.name.trim().to_string();
                match self.schem.add_sheet(&name, &paper, &title) {
                    Ok(()) => self.go_schematic(),
                    Err(e) => self.message = Some((e, true)),
                }
            }
            Win::None => {}
        }
    }

    /// Makes a new document in the place of the open one of its kind,
    /// after asking when that has unsaved edits.
    pub(crate) fn new_doc(&mut self, what: New) {
        let lost = match &what {
            New::Board(_) => self.dirty,
            New::Schematic { .. } => self.schem.dirty,
        };
        if lost && !std::mem::take(&mut self.let_open) {
            self.leaving = Some(Leave::New(what));
            return;
        }
        match what {
            New::Board(spec) => {
                let board = newdoc::board(&spec);
                let path = self.new_path("PCB1", trace_core::file::EXTENSION);
                self.take_scene(Scene::from_board(path, board));
                self.board_file = None;
                self.dirty = true;
                self.title_dirty = true;
                self.go_board();
                let mut said = "New board. Ctrl+S saves it.";
                if self.new_docs.parts && !self.schem.is_empty() {
                    if let Some(s) = &self.scene {
                        self.schem.update_board(s, &self.fped.lib.footprints);
                        self.go_schematic();
                        said = "New board. The changes that put the schematic on it are listed.";
                    }
                }
                self.message = Some((said.into(), false));
            }
            New::Schematic { paper, title } => {
                let size = paper_size(&paper).unwrap_or([11693.0, 8268.0]);
                let path = self.new_path("Schematic1", "tracesch");
                self.schem
                    .take_new(newdoc::schematic("Sheet1", size, &title), &path);
                self.go_schematic();
                let said = "New schematic. Place > Part… puts parts on it; Ctrl+S saves it.";
                self.message = Some((said.into(), false));
            }
        }
    }

    /// `stem.ext` beside the open documents, with a number no file has.
    fn new_path(&self, stem: &str, ext: &str) -> PathBuf {
        let open = (self.scene.as_ref().map(|s| s.path.clone())).or_else(|| self.schem.save_path());
        let dir = open
            .as_deref()
            .and_then(Path::parent)
            .unwrap_or(Path::new(""));
        let base = stem.trim_end_matches(|c: char| c.is_ascii_digit());
        (1..)
            .map(|n| dir.join(format!("{base}{n}.{ext}")))
            .find(|p| !p.exists())
            .unwrap_or_default()
    }
}
