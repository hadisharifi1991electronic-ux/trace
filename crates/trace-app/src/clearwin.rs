//! The 3D clearance window: part bodies that run into each other or come
//! too close, parts taller than the board's Height rules or a limit, and
//! bodies over the board edge.

use crate::view3d::View3d;
use eframe::egui::{self, RichText};
use trace_core::clear3d::{check, meets, solids, Goal, Issue, ModelMesh, Report, Solid};
use trace_core::Board;

pub struct ClearWindow {
    pub open: bool,
    goal: Goal,
    top: (bool, f64),
    bottom: (bool, f64),
    /// Waiting for the part models to be read.
    pending: bool,
    last: Option<Report>,
    /// The scene it was made for.
    stamp: u64,
    /// The finding shown last.
    pub shown: Option<usize>,
    /// Bodies as they were when a part was picked up in 3D.
    solids: Vec<Solid>,
}

impl Default for ClearWindow {
    fn default() -> Self {
        ClearWindow {
            open: false,
            // Only what the file brings, as the 3D view shows.
            goal: Goal {
                estimate: false,
                ..Goal::default()
            },
            top: (false, 10.0),
            bottom: (false, 3.0),
            pending: false,
            last: None,
            stamp: 0,
            shown: None,
            solids: Vec::new(),
        }
    }
}

/// Parts to show, and where (mm).
pub struct ShowParts(pub Vec<usize>, pub [f64; 2], pub String);

fn limit(ui: &mut egui::Ui, label: &str, v: &mut (bool, f64)) {
    ui.horizontal(|ui| {
        ui.checkbox(&mut v.0, label);
        ui.add_enabled(
            v.0,
            egui::DragValue::new(&mut v.1)
                .speed(0.05)
                .range(0.0..=100.0)
                .suffix(" mm"),
        );
    });
}

fn serious(i: &Issue) -> bool {
    matches!(i, Issue::Collision { .. } | Issue::TooTall { .. })
}

fn mesh_refs(meshes: &crate::view3d::Meshes) -> Vec<Option<ModelMesh<'_>>> {
    (meshes.iter())
        .map(|m| {
            m.as_ref().map(|m| ModelMesh {
                positions: &m.positions,
                indices: &m.indices,
            })
        })
        .collect()
}

impl ClearWindow {
    /// What the 3D view marks: the parts at fault, and each spot.
    pub fn mark(&self, board: &Board, lit: &mut crate::view3d::Lit) {
        let Some(r) = self.last.as_ref().filter(|_| self.open) else {
            return;
        };
        for (i, issue) in r.issues.iter().enumerate() {
            let bad = serious(issue);
            for p in issue.parts() {
                *lit.fault.entry(p).or_insert(bad) |= bad;
            }
            lit.spots.push(crate::view3d::Spot {
                at: issue.at(board).map(|v| (v / 0.0254) as f32),
                parts: issue.parts(),
                bad,
                shown: self.shown == Some(i),
            });
        }
    }

    /// Opens the window and looks at once.
    pub fn run(&mut self) {
        (self.open, self.pending) = (true, true);
    }

    /// Takes stock of the bodies as a part is picked up in 3D.
    pub fn pick_up(&mut self, board: &Board, v3: &mut View3d) {
        self.solids = match v3.meshes(&board.geometry.models) {
            Ok(m) => solids(board, &mesh_refs(&m), false),
            Err(_) => Vec::new(),
        };
    }

    /// The parts the one being moved would meet where it is.
    /// A group goes along with it.
    pub fn meets(
        &self,
        m: &crate::placing::Moving,
        with: &std::collections::BTreeSet<usize>,
    ) -> Vec<usize> {
        let to = |p: [f64; 2]| {
            (m.to.to_board(m.from.to_local(p.map(|v| v / 0.0254)))).map(|v| v * 0.0254)
        };
        let reach = if self.open { self.goal.clearance } else { 0.0 };
        let bottom = m.to.side == trace_core::Side::Bottom;
        let mut out = meets(&self.solids, m.index, bottom, to, reach);
        for &p in with.iter().filter(|p| **p != m.index) {
            let of = self.solids.iter().find(|s| s.component == p);
            let bottom = of.is_some_and(|s| s.bottom);
            out.extend(meets(&self.solids, p, bottom, to, reach));
        }
        out.retain(|p| !with.contains(p));
        out.sort_unstable();
        out.dedup();
        out
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        board: &Board,
        v3: &mut View3d,
        stamp: u64,
    ) -> Option<ShowParts> {
        if !self.open {
            return None;
        }
        // The board has changed: what was found is looked for again.
        if self.last.is_some() && self.stamp != stamp {
            self.pending = true;
        }
        let mut out = None;
        let mut open = self.open;
        egui::Window::new("3D clearance")
            .open(&mut open)
            .default_width(320.0)
            .default_pos(ctx.screen_rect().right_top() + egui::vec2(-640.0, 235.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Room between bodies");
                    ui.add(
                        egui::DragValue::new(&mut self.goal.clearance)
                            .speed(0.01)
                            .range(0.0..=10.0)
                            .suffix(" mm"),
                    )
                    .on_hover_text("0 checks only that bodies do not touch");
                });
                limit(ui, "Tallest on top", &mut self.top);
                limit(ui, "Tallest on bottom", &mut self.bottom);
                ui.label(
                    RichText::new("The board's Height rules apply as well.")
                        .small()
                        .weak(),
                );
                ui.checkbox(&mut self.goal.edge, "Bodies over the board edge");
                ui.checkbox(
                    &mut self.goal.estimate,
                    "Boxes for parts without a 3D model",
                )
                .on_hover_text("Sized from the pads, as the 3D view draws them");
                if ui
                    .add_enabled(!self.pending, egui::Button::new("Check"))
                    .clicked()
                {
                    self.pending = true;
                }
                if self.pending {
                    match v3.meshes(&board.geometry.models) {
                        Err((done, of)) => {
                            ui.label(format!("Reading the part models: {done} of {of}…"));
                            ctx.request_repaint_after(std::time::Duration::from_millis(200));
                        }
                        Ok(meshes) => {
                            let refs = mesh_refs(&meshes);
                            let goal = Goal {
                                max_top: self.top.0.then_some(self.top.1),
                                max_bottom: self.bottom.0.then_some(self.bottom.1),
                                ..self.goal.clone()
                            };
                            self.last = Some(check(board, &refs, &goal));
                            self.pending = false;
                            self.stamp = stamp;
                            self.shown = None;
                        }
                    }
                }
                if let Some(r) = &self.last {
                    ui.separator();
                    ui.label(RichText::new(r.summary()).strong());
                    if r.models + r.estimated == 0 {
                        ui.label(
                            "No part here has a 3D model. Tick Boxes to go by the pads instead.",
                        );
                    } else if r.issues.is_empty() {
                        ui.label("Nothing found.");
                    } else {
                        ui.label("Click one to show it:");
                    }
                    egui::ScrollArea::vertical()
                        .max_height(260.0)
                        .show(ui, |ui| {
                            for (i, issue) in r.issues.iter().enumerate() {
                                let colour = match issue {
                                    _ if serious(issue) => egui::Color32::LIGHT_RED,
                                    _ => ui.visuals().text_color(),
                                };
                                let text = issue.describe(board);
                                let line = RichText::new(format!("{}. {text}", i + 1));
                                if ui.link(line.color(colour)).clicked() {
                                    self.shown = Some(i);
                                    out = Some(ShowParts(issue.parts(), issue.at(board), text));
                                }
                            }
                        });
                }
            });
        self.open = open;
        out
    }
}
