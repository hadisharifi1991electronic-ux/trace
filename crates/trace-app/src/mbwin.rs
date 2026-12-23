//! The Multi-board window (Altium's multi-board project): the boards that
//! make one product, where each sits, the connectors that mate; check the
//! nets across them and list the system nets.

use eframe::egui::{self, RichText};
use std::path::{Path, PathBuf};
use trace_core::multiboard::{guess_links, Issue, Link, Module, MultiBoard, PinMap, EXT};
use trace_core::Board;

#[derive(Default)]
pub struct MbWindow {
    pub open: bool,
    file: Option<PathBuf>,
    mb: MultiBoard,
    boards: Vec<Option<Board>>,
    issues: Option<Vec<Issue>>,
    nets: Vec<Vec<(String, String)>>,
    note: Option<(String, bool)>,
    /// New link: module and connector each side.
    add: (usize, String, usize, String),
}

/// What the window asks the app to do.
pub enum MbAct {
    /// Open one of the boards.
    Open(PathBuf),
}

fn load(path: &Path) -> Option<Board> {
    std::panic::catch_unwind(|| crate::scene::Scene::load(path.to_path_buf()))
        .ok()?
        .ok()
        .map(|s| s.board)
}

impl MbWindow {
    fn dir(&self) -> PathBuf {
        self.file
            .as_ref()
            .and_then(|f| f.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn path_of(&self, m: &Module) -> PathBuf {
        let p = PathBuf::from(&m.path);
        if p.is_absolute() {
            p
        } else {
            self.dir().join(p)
        }
    }

    fn reload(&mut self) {
        self.boards = self
            .mb
            .modules
            .iter()
            .map(|m| load(&self.path_of(m)))
            .collect();
        self.issues = None;
        self.nets.clear();
    }

    fn refs(&self) -> Vec<Option<&Board>> {
        self.boards.iter().map(|b| b.as_ref()).collect()
    }

    /// The assembly as STEP: each board read, its models meshed.
    fn write_step(&self, out: &Path) -> Result<String, String> {
        let meshed: Vec<Vec<Option<trace_step::Mesh>>> = self
            .boards
            .iter()
            .map(|b| match b {
                Some(b) if !b.geometry.models.is_empty() => {
                    trace_step::mesh_all(b.geometry.models.iter().map(|m| m.step.clone()).collect())
                }
                _ => Vec::new(),
            })
            .collect();
        let refs: Vec<Vec<Option<trace_export::PartModel>>> = meshed
            .iter()
            .map(|v| {
                v.iter()
                    .map(|m| {
                        m.as_ref().map(|m| trace_export::PartModel {
                            positions: &m.positions,
                            indices: &m.indices,
                            colors: &m.colors,
                        })
                    })
                    .collect()
            })
            .collect();
        let placed: Vec<trace_export::Placed> = self
            .mb
            .modules
            .iter()
            .zip(&self.boards)
            .zip(&refs)
            .filter_map(|((m, b), r)| {
                b.as_ref().map(|b| trace_export::Placed {
                    board: b,
                    name: &m.name,
                    at: m.at,
                    rotation_deg: m.rotation_deg,
                    flipped: m.flipped,
                    models: r,
                })
            })
            .collect();
        let (text, reps) =
            trace_export::to_step_assembly(&self.mb.name, &placed, &Default::default())?;
        std::fs::write(out, &text).map_err(|e| e.to_string())?;
        let ok = reps.iter().filter(|r| r.is_ok()).count();
        Ok(format!(
            "Wrote {} ({ok} boards, {} KB)",
            out.display(),
            text.len().div_ceil(1024)
        ))
    }

    /// Opens the window on the board in hand, as a project of its own
    /// until boards are added.
    pub fn open_with(&mut self, current: Option<&Path>) {
        self.open = true;
        if self.mb.modules.is_empty() {
            if let Some(p) = current {
                self.mb.name = "System".into();
                self.mb.modules.push(module(p));
                self.reload();
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<MbAct> {
        if !self.open {
            return None;
        }
        let mut out = None;
        let mut open = self.open;
        egui::Window::new("Multi-board project")
            .open(&mut open)
            .default_width(640.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut self.mb.name);
                    if ui.button("Open…").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Multi-board", &[EXT])
                            .pick_file()
                        {
                            match std::fs::read_to_string(&p)
                                .map_err(|e| e.to_string())
                                .and_then(|t| MultiBoard::from_json(&t))
                            {
                                Ok(mb) => {
                                    self.mb = mb;
                                    self.file = Some(p);
                                    self.reload();
                                }
                                Err(e) => self.note = Some((e, true)),
                            }
                        }
                    }
                    if ui.button("Save…").clicked() {
                        let picked = self.file.clone().or_else(|| {
                            rfd::FileDialog::new()
                                .add_filter("Multi-board", &[EXT])
                                .set_file_name(format!("{}.{EXT}", self.mb.name))
                                .save_file()
                        });
                        if let Some(p) = picked {
                            // Board paths relative to the project's folder.
                            let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
                            let old = self.dir();
                            for m in &mut self.mb.modules {
                                let abs = if Path::new(&m.path).is_absolute() {
                                    PathBuf::from(&m.path)
                                } else {
                                    old.join(&m.path)
                                };
                                if let Ok(r) = abs.strip_prefix(&dir) {
                                    m.path = r.to_string_lossy().replace('\\', "/");
                                } else {
                                    m.path = abs.to_string_lossy().into_owned();
                                }
                            }
                            self.note = Some(match std::fs::write(&p, self.mb.to_json()) {
                                Ok(()) => (format!("Saved {}", p.display()), false),
                                Err(e) => (e.to_string(), true),
                            });
                            self.file = Some(p);
                        }
                    }
                });
                ui.separator();
                ui.strong("Boards");
                let mut remove = None;
                egui::Grid::new("mb_modules")
                    .striped(true)
                    .num_columns(6)
                    .show(ui, |ui| {
                        ui.label("Name");
                        ui.label("File");
                        ui.label("x, y, z mm");
                        ui.label("turn");
                        ui.label("");
                        ui.label("");
                        ui.end_row();
                        for (i, m) in self.mb.modules.iter_mut().enumerate() {
                            ui.add(egui::TextEdit::singleline(&mut m.name).desired_width(90.0));
                            let ok = self.boards.get(i).is_some_and(|b| b.is_some());
                            let t = RichText::new(&m.path);
                            ui.label(if ok {
                                t
                            } else {
                                t.color(egui::Color32::from_rgb(220, 90, 80))
                            })
                            .on_hover_text(if ok {
                                "read"
                            } else {
                                "could not be read"
                            });
                            ui.horizontal(|ui| {
                                for v in &mut m.at {
                                    ui.add(egui::DragValue::new(v).speed(0.5).max_decimals(2));
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::DragValue::new(&mut m.rotation_deg)
                                        .speed(1.0)
                                        .suffix("°"),
                                );
                                ui.checkbox(&mut m.flipped, "flip");
                            });
                            if ui.small_button("Open").clicked() {
                                out = Some(MbAct::Open(PathBuf::from(&m.path)));
                            }
                            if ui.small_button("Remove").clicked() {
                                remove = Some(i);
                            }
                            ui.end_row();
                        }
                    });
                if let Some(Some(MbAct::Open(p))) = Some(out.take()) {
                    let abs = if p.is_absolute() {
                        p
                    } else {
                        self.dir().join(p)
                    };
                    out = Some(MbAct::Open(abs));
                }
                if let Some(i) = remove {
                    self.mb.modules.remove(i);
                    self.mb.links.retain(|l| l.a.0 != i && l.b.0 != i);
                    for l in &mut self.mb.links {
                        for s in [&mut l.a, &mut l.b] {
                            if s.0 > i {
                                s.0 -= 1;
                            }
                        }
                    }
                    self.reload();
                }
                if ui.button("Add boards…").clicked() {
                    if let Some(ps) = rfd::FileDialog::new()
                        .add_filter("Boards", &["tracepcb", "PcbDoc", "brd", "kicad_pcb"])
                        .pick_files()
                    {
                        for p in ps {
                            let mut m = module(&p);
                            while self.mb.modules.iter().any(|x| x.name == m.name) {
                                m.name.push('_');
                            }
                            self.mb.modules.push(m);
                        }
                        self.reload();
                    }
                }
                ui.separator();
                ui.strong("Mated connectors");
                let names: Vec<String> = self.mb.modules.iter().map(|m| m.name.clone()).collect();
                let mut drop = None;
                egui::Grid::new("mb_links")
                    .striped(true)
                    .num_columns(5)
                    .show(ui, |ui| {
                        for (i, l) in self.mb.links.iter_mut().enumerate() {
                            let side = |s: &(usize, String)| {
                                format!("{}:{}", names.get(s.0).map_or("?", |n| n.as_str()), s.1)
                            };
                            ui.label(side(&l.a));
                            ui.label(side(&l.b));
                            egui::ComboBox::from_id_salt(("mb_map", i))
                                .selected_text(l.pins.label())
                                .show_ui(ui, |ui| {
                                    for m in PinMap::ALL {
                                        ui.selectable_value(&mut l.pins, m, m.label());
                                    }
                                });
                            ui.checkbox(&mut l.cable, "cable");
                            if ui.small_button("Remove").clicked() {
                                drop = Some(i);
                            }
                            ui.end_row();
                        }
                    });
                if let Some(i) = drop {
                    self.mb.links.remove(i);
                    self.issues = None;
                }
                ui.horizontal(|ui| {
                    let n = self.mb.modules.len();
                    if n >= 2 {
                        let (ma, da, mb, db) = &mut self.add;
                        for (id, m, d) in
                            [("mb_a", &mut *ma, &mut *da), ("mb_b", &mut *mb, &mut *db)]
                        {
                            *m = (*m).min(n - 1);
                            egui::ComboBox::from_id_salt(id)
                                .selected_text(names[*m].clone())
                                .show_ui(ui, |ui| {
                                    for (k, name) in names.iter().enumerate() {
                                        ui.selectable_value(m, k, name);
                                    }
                                });
                            ui.add(
                                egui::TextEdit::singleline(d)
                                    .hint_text("J1")
                                    .desired_width(60.0),
                            );
                        }
                        if ui.button("Add link").clicked()
                            && !da.trim().is_empty()
                            && !db.trim().is_empty()
                        {
                            self.mb.links.push(Link {
                                a: (*ma, da.trim().to_string()),
                                b: (*mb, db.trim().to_string()),
                                pins: PinMap::Direct,
                                cable: false,
                            });
                            self.issues = None;
                        }
                    }
                    if ui
                        .button("Guess links")
                        .on_hover_text(
                            "Connectors with the same pin count whose nets match by name",
                        )
                        .clicked()
                    {
                        let g = guess_links(&self.refs());
                        let k = g.len();
                        for l in g {
                            if !self
                                .mb
                                .links
                                .iter()
                                .any(|x| x.a == l.a || x.b == l.b || x.a == l.b || x.b == l.a)
                            {
                                self.mb.links.push(l);
                            }
                        }
                        self.note = Some((format!("{k} links found by their nets"), false));
                    }
                });
                ui.separator();
                if ui.button(RichText::new("Check").strong()).clicked() {
                    let refs: Vec<Option<&Board>> =
                        self.boards.iter().map(|b| b.as_ref()).collect();
                    let issues = self.mb.check(&refs);
                    let nets = self.mb.system_nets(&refs);
                    self.issues = Some(issues);
                    self.nets = nets;
                }
                if ui
                    .button("STEP assembly…")
                    .on_hover_text(
                        "Every board where it sits, with the parts' 3D models, as one STEP file",
                    )
                    .clicked()
                {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("STEP", &["step", "stp"])
                        .set_file_name(format!("{}.step", self.mb.name))
                        .save_file()
                    {
                        self.note = Some(match self.write_step(&p) {
                            Ok(m) => (m, false),
                            Err(e) => (e, true),
                        });
                    }
                }
                if let Some(issues) = &self.issues {
                    let errors = issues.iter().filter(|i| i.error).count();
                    ui.label(format!(
                        "{errors} errors, {} warnings, {} system nets across boards",
                        issues.len() - errors,
                        self.nets.len()
                    ));
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for i in issues {
                                let t = RichText::new(&i.text);
                                ui.label(if i.error {
                                    t.color(egui::Color32::from_rgb(220, 90, 80))
                                } else {
                                    t.color(egui::Color32::from_rgb(220, 170, 60))
                                });
                            }
                            ui.collapsing("System nets", |ui| {
                                for n in &self.nets {
                                    let v: Vec<String> =
                                        n.iter().map(|(m, x)| format!("{m}:{x}")).collect();
                                    ui.label(v.join(" = "));
                                }
                            });
                        });
                }
                if let Some((m, bad)) = &self.note {
                    let t = RichText::new(m);
                    ui.label(if *bad {
                        t.color(egui::Color32::from_rgb(220, 90, 80))
                    } else {
                        t
                    });
                }
            });
        self.open = open;
        out
    }
}

fn module(p: &Path) -> Module {
    Module {
        name: p
            .file_stem()
            .map_or("board".into(), |s| s.to_string_lossy().into_owned()),
        path: p.to_string_lossy().into_owned(),
        at: [0.0; 3],
        rotation_deg: 0.0,
        flipped: false,
    }
}
