//! The Edge plating, coins and enclosure window: plated runs of the
//! board's outline, copper coins through the board, and the metal box the
//! board sits in (used by the 3D field solvers and the fab outputs).

use eframe::egui::{self, RichText};
use trace_core::edit::{Edit, Mechanical};
use trace_core::{flex, Board, Coin, EdgePlating, Enclosure, Point};

pub struct MechWindow {
    pub open: bool,
    draft: Mechanical,
    /// What the draft was taken from.
    taken: Option<Mechanical>,
    /// Box for a new coin, mil.
    new_box: [f64; 4],
    /// Net for new plating and coins.
    net: Option<u32>,
    /// Bare gold band of plated runs on the top and bottom faces, mm.
    band_mm: f64,
}

impl Default for MechWindow {
    fn default() -> Self {
        MechWindow {
            open: false,
            draft: Mechanical::default(),
            taken: None,
            new_box: [0.0; 4],
            net: None,
            band_mm: 1.0,
        }
    }
}

/// What the window asks the app to do.
pub enum MechAct {
    Edit(String, Vec<Edit>),
    Show([f64; 2], String),
}

fn same_run(e: &EdgePlating, a: Point, b: Point) -> bool {
    (e.from == a && e.to == b) || (e.from == b && e.to == a)
}

fn mil_value(ui: &mut egui::Ui, v: &mut f64) -> bool {
    ui.add(egui::DragValue::new(v).speed(1.0).suffix(" mil"))
        .changed()
}

fn mm_value(ui: &mut egui::Ui, v: &mut f64) -> bool {
    ui.add(
        egui::DragValue::new(v)
            .speed(0.1)
            .range(0.0..=1000.0)
            .suffix(" mm"),
    )
    .changed()
}

fn net_combo(ui: &mut egui::Ui, id: impl std::hash::Hash, board: &Board, net: &mut Option<u32>) {
    let name = |n: Option<u32>| {
        n.and_then(|n| board.nets.get(n as usize))
            .map(|x| x.name.clone())
            .unwrap_or_else(|| "(no net)".into())
    };
    egui::ComboBox::from_id_salt(id)
        .selected_text(name(*net))
        .width(110.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(net, None, "(no net)");
            for (i, n) in board.nets.iter().enumerate() {
                ui.selectable_value(net, Some(i as u32), &n.name);
            }
        });
}

impl MechWindow {
    pub fn show(&mut self, ctx: &egui::Context, board: &Board) -> Option<MechAct> {
        if !self.open {
            return None;
        }
        // Take the board's afresh when it changed under us (undo, another
        // file) and nothing is being edited here.
        let now = Mechanical::of(board);
        if self.taken.as_ref() != Some(&now) {
            let edited = self.taken.as_ref().is_some_and(|t| *t != self.draft);
            if !edited {
                self.draft = now.clone();
                if let Some(e) = self.draft.edge_plating.first() {
                    self.band_mm = e.band.mm();
                }
            }
            if self.taken.is_none() {
                self.net = board
                    .nets
                    .iter()
                    .position(|n| n.name.to_ascii_uppercase().contains("GND"))
                    .map(|n| n as u32);
                let b = bbox(&board.geometry.outline);
                if b[0] <= b[2] {
                    let (cx, cy) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
                    self.new_box = [cx - 100.0, cy - 100.0, cx + 100.0, cy + 100.0];
                }
            }
            self.taken = Some(now);
        }
        let copper = board
            .stackup
            .layers
            .iter()
            .filter(|l| l.kind == trace_core::LayerKind::Copper)
            .count()
            .max(1) as u8;
        let mut out = None;
        let mut open = self.open;
        egui::Window::new("Edge plating, coins and enclosure")
            .open(&mut open)
            .default_width(560.0)
            .default_height(520.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "Plated edges and coins go to the fab outputs (.GEP, .GCC) and, with the \
                         enclosure, into the 3D field solver's model of the board.",
                    )
                    .small()
                    .weak(),
                );
                ui.horizontal(|ui| {
                    ui.label("Net for new plating and coins");
                    net_combo(ui, "mech_net", board, &mut self.net);
                });
                ui.separator();

                // Edge plating: one checkbox per run of the outline.
                let o = &board.geometry.outline;
                let runs: Vec<(Point, Point)> = if o.len() >= 3 {
                    (0..o.len()).map(|i| (o[i], o[(i + 1) % o.len()])).collect()
                } else {
                    Vec::new()
                };
                let plated = runs
                    .iter()
                    .filter(|(a, b)| self.draft.edge_plating.iter().any(|e| same_run(e, *a, *b)))
                    .count();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Edge plating ({plated} of {} runs)", runs.len())).strong());
                    if ui.add_enabled(!runs.is_empty(), egui::Button::new("Plate all")).clicked() {
                        self.draft.edge_plating = runs
                            .iter()
                            .map(|&(from, to)| EdgePlating {
                                from,
                                to,
                                net: self.net,
                                band: trace_core::Length::from_mm(self.band_mm),
                            })
                            .collect();
                    }
                    if ui.add_enabled(plated > 0, egui::Button::new("None")).clicked() {
                        self.draft.edge_plating.clear();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Bare band on the faces");
                    let r = ui.add(
                        egui::DragValue::new(&mut self.band_mm)
                            .range(0.0..=10.0)
                            .speed(0.05)
                            .suffix(" mm"),
                    );
                    if r.changed() {
                        let band = trace_core::Length::from_mm(self.band_mm);
                        for e in &mut self.draft.edge_plating {
                            e.band = band;
                        }
                    }
                    r.on_hover_text(
                        "How far the plating's copper runs in from the edge on the top and \
                         bottom, with no solder mask over it (gold, as the fab finishes it)",
                    );
                });
                if runs.is_empty() {
                    ui.label(RichText::new("The board has no outline.").weak());
                }
                egui::ScrollArea::vertical()
                    .max_height(150.0)
                    .id_salt("mech_runs")
                    .show(ui, |ui| {
                        for (i, &(a, b)) in runs.iter().enumerate() {
                            let at = self.draft.edge_plating.iter().position(|e| same_run(e, a, b));
                            let mut on = at.is_some();
                            ui.horizontal(|ui| {
                                let len = ((b.x.mil() - a.x.mil()).powi(2) + (b.y.mil() - a.y.mil()).powi(2)).sqrt();
                                if ui
                                    .checkbox(
                                        &mut on,
                                        format!(
                                            "Run {}: ({:.0}, {:.0}) to ({:.0}, {:.0}) mil, {len:.0} mil",
                                            i + 1,
                                            a.x.mil(),
                                            a.y.mil(),
                                            b.x.mil(),
                                            b.y.mil()
                                        ),
                                    )
                                    .changed()
                                {
                                    match at {
                                        Some(k) if !on => {
                                            self.draft.edge_plating.remove(k);
                                        }
                                        None if on => self.draft.edge_plating.push(EdgePlating {
                                            from: a,
                                            to: b,
                                            net: self.net,
                                            band: trace_core::Length::from_mm(self.band_mm),
                                        }),
                                        _ => {}
                                    }
                                }
                                if let Some(k) = at {
                                    net_combo(ui, ("mech_run", i), board, &mut self.draft.edge_plating[k].net);
                                }
                                if ui.small_button("Show").clicked() {
                                    out = Some(MechAct::Show(
                                        [(a.x.mil() + b.x.mil()) / 2.0, (a.y.mil() + b.y.mil()) / 2.0],
                                        format!("Outline run {}", i + 1),
                                    ));
                                }
                            });
                        }
                    });
                ui.separator();

                // Copper coins.
                ui.label(RichText::new(format!("Copper coins ({})", self.draft.coins.len())).strong());
                let mut drop = None;
                for (i, c) in self.draft.coins.iter_mut().enumerate() {
                    let b = bbox(&c.outline);
                    ui.horizontal(|ui| {
                        ui.label(format!(
                            "C{}: {:.0} x {:.0} mil at ({:.0}, {:.0})",
                            i + 1,
                            b[2] - b[0],
                            b[3] - b[1],
                            (b[0] + b[2]) / 2.0,
                            (b[1] + b[3]) / 2.0
                        ));
                        ui.label("copper");
                        ui.add(egui::DragValue::new(&mut c.top).range(0..=copper - 1));
                        ui.label("to");
                        ui.add(egui::DragValue::new(&mut c.bottom).range(0..=copper - 1));
                        if c.bottom < c.top {
                            std::mem::swap(&mut c.top, &mut c.bottom);
                        }
                        net_combo(ui, ("mech_coin", i), board, &mut c.net);
                        if ui.small_button("Show").clicked() {
                            out = Some(MechAct::Show(
                                [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0],
                                format!("Coin C{}", i + 1),
                            ));
                        }
                        if ui.small_button("Delete").clicked() {
                            drop = Some(i);
                        }
                    });
                }
                if let Some(i) = drop {
                    self.draft.coins.remove(i);
                }
                ui.horizontal(|ui| {
                    ui.label("Box");
                    for v in self.new_box.iter_mut() {
                        mil_value(ui, v);
                    }
                    let [x0, y0, x1, y1] = self.new_box;
                    if ui
                        .add_enabled(x1 > x0 && y1 > y0, egui::Button::new("Add coin"))
                        .on_hover_text("Through the board, top copper (0) to bottom; change the layers after")
                        .clicked()
                    {
                        self.draft.coins.push(Coin {
                            outline: flex::rect(x0, y0, x1, y1),
                            top: 0,
                            bottom: copper - 1,
                            net: self.net,
                        });
                    }
                })
                .response
                .on_hover_text("Left, bottom, right, top of a new coin, mil");
                ui.separator();

                // Bond wires (placed with Place > Bond wire).
                ui.label(RichText::new(format!("Bond wires ({})", self.draft.bonds.len())).strong())
                    .on_hover_text("Place them with Place > Bond wire: click the die's pad, then the board's");
                let mut drop = None;
                egui::ScrollArea::vertical()
                    .max_height(160.0)
                    .id_salt("mech_bonds")
                    .show(ui, |ui| {
                        for (i, w) in self.draft.bonds.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(format!("W{}", i + 1));
                                egui::ComboBox::from_id_salt(("mech_bond_metal", i))
                                    .width(80.0)
                                    .selected_text(w.metal.name())
                                    .show_ui(ui, |ui| {
                                        for m in trace_core::BondMetal::ALL {
                                            ui.selectable_value(&mut w.metal, m, m.name());
                                        }
                                    });
                                let mut um = w.diameter.mm() * 1000.0;
                                if ui
                                    .add(egui::DragValue::new(&mut um).range(10.0..=500.0).speed(0.5).suffix(" um"))
                                    .on_hover_text("Wire diameter")
                                    .changed()
                                {
                                    w.diameter = trace_core::Length::from_mm(um / 1000.0);
                                }
                                ui.label("loop");
                                ui.add(egui::DragValue::new(&mut w.loop_mm).range(0.0..=5.0).speed(0.01).suffix(" mm"))
                                    .on_hover_text("How far the wire rises above its higher end");
                                ui.label("die");
                                ui.add(egui::DragValue::new(&mut w.die_mm).range(0.0..=5.0).speed(0.01).suffix(" mm"))
                                    .on_hover_text("Height of the die's pad above the board's copper");
                                net_combo(ui, ("mech_bond", i), board, &mut w.net);
                                ui.label(
                                    RichText::new(format!(
                                        "{:.2} mm · {:.2} nH · {:.0} mΩ",
                                        w.length_mm(),
                                        w.inductance_nh(),
                                        w.resistance_mohm()
                                    ))
                                    .weak(),
                                );
                                if ui.small_button("Show").clicked() {
                                    out = Some(MechAct::Show(
                                        [(w.from.x.mil() + w.to.x.mil()) / 2.0, (w.from.y.mil() + w.to.y.mil()) / 2.0],
                                        format!("Bond wire W{}", i + 1),
                                    ));
                                }
                                if ui.small_button("Delete").clicked() {
                                    drop = Some(i);
                                }
                            });
                        }
                    });
                if let Some(i) = drop {
                    self.draft.bonds.remove(i);
                }
                ui.separator();

                // Enclosure.
                let mut boxed = self.draft.enclosure.is_some();
                if ui
                    .checkbox(&mut boxed, RichText::new("Metal enclosure").strong())
                    .on_hover_text("A metal box round the board, for the 3D field solvers")
                    .changed()
                {
                    self.draft.enclosure = boxed.then_some(Enclosure {
                        lid_mm: 5.0,
                        floor_mm: 2.0,
                        gap_mm: 1.0,
                    });
                }
                if let Some(e) = self.draft.enclosure.as_mut() {
                    ui.horizontal(|ui| {
                        ui.label("lid over the top copper");
                        mm_value(ui, &mut e.lid_mm);
                        ui.label("floor under the bottom");
                        mm_value(ui, &mut e.floor_mm);
                        ui.label("walls clear of the edge");
                        mm_value(ui, &mut e.gap_mm);
                    });
                }
                ui.separator();
                let taken = self.taken.clone().unwrap_or_default();
                let edited = taken != self.draft;
                ui.horizontal(|ui| {
                    if ui.add_enabled(edited, egui::Button::new("Apply to the board")).clicked() {
                        out = Some(MechAct::Edit(
                            "Changed the edge plating, coins and enclosure".into(),
                            vec![Edit::Mechanical {
                                before: Box::new(taken.clone()),
                                after: Box::new(self.draft.clone()),
                            }],
                        ));
                    }
                    if ui.add_enabled(edited, egui::Button::new("Revert")).clicked() {
                        self.draft = taken.clone();
                    }
                });
            });
        self.open = open;
        out
    }
}

fn bbox(r: &[Point]) -> [f64; 4] {
    r.iter()
        .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
            let (x, y) = (p.x.mil(), p.y.mil());
            [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)]
        })
}
