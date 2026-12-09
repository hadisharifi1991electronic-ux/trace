//! The Polygon Manager (Altium's): every pour on the board with its layer,
//! net, order, style and copper; pour again, shelve or restore, move in
//! the pour order, hatch, add a plane over the whole board.

use eframe::egui::{self, RichText};
use trace_core::edit::Edit;
use trace_core::{shape, Board, Hatch, HatchStyle, LayerRef};

#[derive(Default)]
pub struct PolyWindow {
    pub open: bool,
    picked: Option<usize>,
    /// New plane: copper layer and net name.
    plane_layer: u8,
    plane_net: String,
}

/// What the window asks the app to do.
pub enum PolyAct {
    Edit(String, Vec<Edit>),
    /// Zoom to an area (mil).
    Show([f32; 4]),
}

fn ring_area(pts: &[trace_core::Point]) -> f64 {
    let n = pts.len();
    (0..n)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            a.x.mil() * b.y.mil() - b.x.mil() * a.y.mil()
        })
        .sum::<f64>()
        .abs()
        / 2.0
}

impl PolyWindow {
    pub fn show(&mut self, ctx: &egui::Context, board: &Board) -> Option<PolyAct> {
        if !self.open {
            return None;
        }
        let mut out = None;
        let mut open = self.open;
        let g = &board.geometry;
        let layer_name = |l: &LayerRef| match l {
            LayerRef::Copper(i) => board
                .stackup
                .copper_layers()
                .nth(*i as usize)
                .map_or(format!("L{}", i + 1), |s| s.name.clone()),
            other => format!("{other:?}"),
        };
        let net_name = |n: Option<u32>| {
            n.and_then(|n| board.nets.get(n as usize))
                .map_or("(no net)".to_string(), |n| n.name.clone())
        };
        egui::Window::new("Polygon Manager")
            .open(&mut open)
            .default_width(620.0)
            .show(ctx, |ui| {
                let mut by: Vec<usize> = (0..g.pours.len()).collect();
                by.sort_by_key(|&k| (g.pours[k].order, k));
                ui.label(format!(
                    "{} pours, poured in this order (later ones keep clear of earlier ones on their layer).",
                    by.len()
                ));
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!by.is_empty(), egui::Button::new("Pour all again"))
                        .clicked()
                    {
                        out = Some(PolyAct::Edit(
                            "Poured every pour again".into(),
                            shape::pour_all_again(board),
                        ));
                    }
                    let shelved = g.pours.iter().filter(|p| p.shelved).count();
                    if ui
                        .add_enabled(shelved > 0, egui::Button::new("Restore all"))
                        .clicked()
                    {
                        let mut e = Vec::new();
                        let mut b = board.clone();
                        for i in 0..g.pours.len() {
                            if b.geometry.pours[i].shelved {
                                let one = shape::shelve(&b, i, false);
                                for x in &one {
                                    x.apply(&mut b);
                                }
                                e.extend(one);
                            }
                        }
                        out = Some(PolyAct::Edit(format!("Restored {shelved} pours"), e));
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .show(ui, |ui| {
                        egui::Grid::new("pours")
                            .num_columns(7)
                            .striped(true)
                            .show(ui, |ui| {
                                for h in ["#", "Layer", "Net", "Style", "Copper", "Pieces", ""] {
                                    ui.label(RichText::new(h).strong());
                                }
                                ui.end_row();
                                for (n, &i) in by.iter().enumerate() {
                                    let p = &g.pours[i];
                                    let pieces: Vec<_> =
                                        g.polygons.iter().filter(|q| q.pour == Some(i as u32)).collect();
                                    let cu: f64 = pieces
                                        .iter()
                                        .map(|q| {
                                            ring_area(&q.outline)
                                                - q.holes.iter().map(|h| ring_area(h)).sum::<f64>()
                                        })
                                        .sum();
                                    let sel = self.picked == Some(i);
                                    if ui.selectable_label(sel, format!("{}", n + 1)).clicked() {
                                        self.picked = Some(i);
                                        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
                                        for q in &p.outline {
                                            let (x, y) = (q.x.mil() as f32, q.y.mil() as f32);
                                            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
                                        }
                                        if b[0] <= b[2] {
                                            out = Some(PolyAct::Show(b));
                                        }
                                    }
                                    ui.label(layer_name(&p.layer));
                                    ui.label(net_name(p.net));
                                    ui.label(match (&p.hatch, p.shelved) {
                                        (_, true) => "shelved".to_string(),
                                        (None, _) => "solid".to_string(),
                                        (Some(h), _) => format!("hatched {}", h.style.label()),
                                    });
                                    // mil² to mm².
                                    ui.label(format!("{:.1} mm²", cu * 0.0254 * 0.0254));
                                    ui.label(if p.outline.len() < 3 {
                                        "no outline".to_string()
                                    } else {
                                        pieces.len().to_string()
                                    });
                                    ui.horizontal(|ui| {
                                        if ui.small_button("Earlier").on_hover_text("Pour before the one above").clicked() {
                                            out = Some(PolyAct::Edit(
                                                "Moved a pour earlier".into(),
                                                shape::reorder(board, i, true),
                                            ));
                                        }
                                        if ui.small_button("Later").on_hover_text("Pour after the one below").clicked() {
                                            out = Some(PolyAct::Edit(
                                                "Moved a pour later".into(),
                                                shape::reorder(board, i, false),
                                            ));
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                    });
                if let Some(i) = self.picked.filter(|&i| i < g.pours.len()) {
                    ui.separator();
                    let p = &g.pours[i];
                    ui.strong(format!("{} on {}", net_name(p.net), layer_name(&p.layer)));
                    let mut np = p.clone();
                    ui.horizontal(|ui| {
                        let mut hatched = np.hatch.is_some();
                        ui.radio_value(&mut hatched, false, "Solid");
                        ui.radio_value(&mut hatched, true, "Hatched");
                        if hatched && np.hatch.is_none() {
                            np.hatch = Some(Hatch::USUAL);
                        }
                        if !hatched {
                            np.hatch = None;
                        }
                    });
                    if let Some(h) = &mut np.hatch {
                        ui.horizontal(|ui| {
                            egui::ComboBox::from_id_salt("hatch_style")
                                .selected_text(h.style.label())
                                .show_ui(ui, |ui| {
                                    for s in HatchStyle::ALL {
                                        ui.selectable_value(&mut h.style, s, s.label());
                                    }
                                });
                            ui.label("Line");
                            ui.add(egui::DragValue::new(&mut h.width).range(1.0..=200.0).suffix(" mil"));
                            ui.label("Grid");
                            ui.add(egui::DragValue::new(&mut h.grid).range(2.0..=1000.0).suffix(" mil"));
                        });
                    }
                    ui.checkbox(&mut np.remove_dead, "Remove dead copper");
                    let changed = format!("{np:?}") != format!("{p:?}");
                    ui.horizontal(|ui| {
                        if ui.button("Pour again").clicked() {
                            out = Some(PolyAct::Edit("Poured again".into(), shape::pour_again(board, i)));
                        }
                        let (label, to) = if p.shelved {
                            ("Restore", false)
                        } else {
                            ("Shelve", true)
                        };
                        if ui
                            .button(label)
                            .on_hover_text("Shelved pours keep their outline and have no copper")
                            .clicked()
                        {
                            out = Some(PolyAct::Edit(
                                format!("{label}d a pour"),
                                shape::shelve(board, i, to),
                            ));
                        }
                        if ui.button("Delete").clicked() {
                            out = Some(PolyAct::Edit(
                                "Deleted a pour".into(),
                                shape::delete(board, shape::ShapeRef::Pour(i)),
                            ));
                            self.picked = None;
                        }
                    });
                    if changed {
                        out = Some(PolyAct::Edit(
                            "Changed a pour".into(),
                            shape::set_pour(board, i, |q| *q = np),
                        ));
                    }
                }
                ui.separator();
                ui.strong("New plane");
                ui.label("A pour over the whole board, poured last: the pours already on its layer split it.");
                ui.horizontal(|ui| {
                    let layers: Vec<String> =
                        board.stackup.copper_layers().map(|l| l.name.clone()).collect();
                    let cur = layers
                        .get(self.plane_layer as usize)
                        .cloned()
                        .unwrap_or_default();
                    egui::ComboBox::from_id_salt("plane_layer")
                        .selected_text(cur)
                        .show_ui(ui, |ui| {
                            for (k, name) in layers.iter().enumerate() {
                                ui.selectable_value(&mut self.plane_layer, k as u8, name);
                            }
                        });
                    ui.label("Net");
                    ui.text_edit_singleline(&mut self.plane_net);
                    let net = board
                        .nets
                        .iter()
                        .position(|n| n.name.eq_ignore_ascii_case(self.plane_net.trim()));
                    if ui
                        .add_enabled(
                            net.is_some() && g.outline.len() >= 3,
                            egui::Button::new("Add plane"),
                        )
                        .on_hover_text("Needs a board outline and a net on the board")
                        .clicked()
                    {
                        out = Some(PolyAct::Edit(
                            format!("Added a {} plane", self.plane_net.trim()),
                            shape::new_plane(board, self.plane_layer, net.map(|n| n as u32)),
                        ));
                    }
                });
            });
        self.open = open;
        out
    }
}
