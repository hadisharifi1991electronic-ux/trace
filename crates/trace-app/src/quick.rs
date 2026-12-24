//! The quick bar: what is done most with the selection, beside it on the
//! board. For tracks their width and layer (a via goes in where the net
//! needs one), for a part its turn and side, for a via its 3D model.

use crate::selact::SelAct;
use crate::studio::ACCENT;
use crate::App;
use eframe::egui::{self, Color32, RichText};
use trace_core::edit::Edit;
use trace_core::select::Sel;
use trace_core::{LayerRef, Length};

enum Do {
    Act(SelAct),
    Width(f64),
    Layer(u8),
    Run,
    Net(u32),
    Align(trace_core::select::Align),
    Schematic(String),
    Part3d(usize),
    Via3d(usize),
}

/// The widths offered for tracks on a layer: those of the net, then the
/// board's commonest, each once.
fn widths(board: &trace_core::Board, net: Option<u32>) -> Vec<f64> {
    let mut n: std::collections::HashMap<i64, (bool, usize)> = Default::default();
    for t in board.geometry.tracks.iter() {
        if t.component.is_none() && !t.text && matches!(t.layer, LayerRef::Copper(_)) {
            let e = n.entry(t.width.0).or_default();
            e.0 |= net.is_some() && t.net == net;
            e.1 += 1;
        }
    }
    let mut v: Vec<(i64, (bool, usize))> = n.into_iter().collect();
    v.sort_by_key(|&(w, (mine, count))| (!mine, std::cmp::Reverse(count), w));
    v.truncate(6);
    let mut v: Vec<f64> = v.into_iter().map(|w| Length(w.0).mil()).collect();
    v.sort_by(f64::total_cmp);
    v
}

fn button(ui: &mut egui::Ui, text: &str, tip: &str) -> bool {
    let b = egui::Button::new(RichText::new(text).size(12.5))
        .fill(Color32::TRANSPARENT)
        .stroke(egui::Stroke::NONE)
        .rounding(5.0);
    ui.add(b).on_hover_text(tip).clicked()
}

impl App {
    /// Shown while something is selected and nothing is being done to it.
    pub(crate) fn quick_bar(&mut self, ctx: &egui::Context) {
        let sel = self.edit.sel.clone();
        let busy = self.tool != crate::Tool::Select
            || self.moving.is_some()
            || self.edit.dragging.is_some()
            || self.edit.boxing.is_some()
            || self.finder.open;
        // Its menus are new with each selection: one left open would come
        // back with the next.
        if self.quick_for.0 != sel {
            self.quick_for = (sel.clone(), self.quick_for.1 + 1);
        }
        if !self.studio.quick || sel.is_empty() || busy {
            return;
        }
        let Some(scene) = &self.scene else { return };
        let b = &scene.board;
        let Some([x0, y0, x1, y1]) = sel.bounds(b) else {
            return;
        };
        let v = &self.view;
        let (p, q) = (
            v.to_screen(x0 as f32, y0 as f32),
            v.to_screen(x1 as f32, y1 as f32),
        );
        let on = egui::Rect::from_two_pos(p, q);
        let area = v.rect;
        if !area.intersects(on) {
            return;
        }
        let id = egui::Id::new("quick_bar");
        let size = (ctx.memory(|m| m.area_rect(id))).map_or(egui::vec2(300.0, 36.0), |r| r.size());
        // Above it; under it where the tool bar is in the way.
        let top = area.top() + 56.0;
        let y = if on.top() - size.y - 14.0 >= top {
            on.top() - size.y - 14.0
        } else {
            on.bottom() + 14.0
        };
        let last = (area.bottom() - size.y - 8.0).max(top);
        let left = area.left() + 8.0;
        let at = egui::pos2(
            (on.center().x - size.x / 2.0).clamp(left, (area.right() - size.x - 8.0).max(left)),
            y.clamp(top, last),
        );
        let mut run = None;
        egui::Area::new(id)
            .order(egui::Order::Middle)
            .fixed_pos(at)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(Color32::from_rgb(28, 31, 37))
                    .stroke(egui::Stroke::new(1.0_f32, ACCENT))
                    .rounding(8.0)
                    .inner_margin(egui::Margin::symmetric(6.0, 5.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let id = self.quick_for.1;
                            run = ui.push_id(id, |ui| self.quick_items(ui, &sel)).inner;
                        });
                    });
            });
        if let Some(d) = run {
            self.quick_do(d, &sel);
        }
    }

    fn quick_items(&self, ui: &mut egui::Ui, sel: &Sel) -> Option<Do> {
        let s = self.scene.as_ref()?;
        let b = &s.board;
        let g = &b.geometry;
        let mut out = None;
        let lines: Vec<(&LayerRef, Option<u32>, Length)> = (sel.tracks.iter())
            .filter_map(|&i| g.tracks.get(i))
            .filter(|t| t.component.is_none() && !t.text)
            .map(|t| (&t.layer, t.net, t.width))
            .chain(
                (sel.arcs.iter())
                    .filter_map(|&i| g.arcs.get(i))
                    .map(|a| (&a.layer, a.net, a.width)),
            )
            .collect();
        let copper = lines.iter().any(|l| matches!(l.0, LayerRef::Copper(_)));
        let only_lines = sel.parts.is_empty() && sel.pads.is_empty();
        if let (true, true, Some(first)) = (only_lines, copper, lines.first()) {
            let one = lines.iter().all(|l| l.2 == first.2);
            let now = if one {
                self.studio.len(first.2.mil())
            } else {
                "Several widths".into()
            };
            ui.menu_button(RichText::new(now).size(12.5), |ui| {
                ui.weak("Width");
                let layer = match first.0 {
                    LayerRef::Copper(l) => Some(*l),
                    _ => None,
                };
                let geo = trace_core::impedance::layer_geometry(self.imp.stackup());
                if let Some(w) =
                    (geo.iter().find(|l| Some(l.copper) == layer)).and_then(|l| l.width_for(50.0))
                {
                    let t = format!("{}  for 50 ohm", self.studio.len(w));
                    if ui.button(t).on_hover_text("From the stackup").clicked() {
                        out = Some(Do::Width(w));
                        ui.close_menu();
                    }
                }
                for w in widths(b, first.1) {
                    let mine = one && (w - first.2.mil()).abs() < 0.01;
                    if ui.selectable_label(mine, self.studio.len(w)).clicked() {
                        out = Some(Do::Width(w));
                        ui.close_menu();
                    }
                }
            })
            .response
            .on_hover_text("Change the width");
            let same = lines.iter().all(|l| l.0 == first.0);
            let now = if same {
                self.layer_name(first.0)
            } else {
                "Several layers".into()
            };
            ui.menu_button(RichText::new(now).size(12.5), |ui| {
                ui.weak("Move to layer");
                for l in 0..s.copper_count {
                    let r = LayerRef::Copper(l);
                    let mine = same && *first.0 == r;
                    if ui.selectable_label(mine, self.layer_name(&r)).clicked() {
                        if !mine {
                            out = Some(Do::Layer(l));
                        }
                        ui.close_menu();
                    }
                }
            })
            .response
            .on_hover_text("Move to another layer; vias go in where the net needs them");
            ui.separator();
            if button(ui, "Whole run", "Select up to the pads and vias it meets") {
                out = Some(Do::Run);
            }
            if let Some(n) = first.1.filter(|_| lines.iter().all(|l| l.1 == first.1)) {
                if button(ui, "Whole net", "Select all tracks and vias of the net") {
                    out = Some(Do::Net(n));
                }
            }
        }
        if !sel.parts.is_empty() {
            if button(ui, "Turn", "90° counter-clockwise (Ctrl+R)") {
                out = Some(Do::Act(SelAct::Rotate));
            }
            if button(ui, "Flip", "To the other side of the board") {
                out = Some(Do::Act(SelAct::Flip));
            }
            let locked = (sel.parts.iter()).all(|&i| crate::selact::is_locked(b, i));
            let (t, tip) = if locked {
                ("Unlock", "Let it be moved again")
            } else {
                ("Lock", "Keep it where it is")
            };
            if button(ui, t, tip) {
                out = Some(Do::Act(SelAct::Lock(!locked)));
            }
            if sel.parts.len() > 1 {
                ui.menu_button(RichText::new("Line up").size(12.5), |ui| {
                    for a in trace_core::select::Align::ALL {
                        if ui.button(a.label()).clicked() {
                            out = Some(Do::Align(a));
                            ui.close_menu();
                        }
                    }
                });
            } else if let Some(&i) = sel.parts.first() {
                ui.separator();
                if !self.schem.is_empty() && button(ui, "Schematic", "Show it on its sheet") {
                    out = (b.components.get(i)).map(|c| Do::Schematic(c.designator.clone()));
                }
                if button(ui, "3D", "The part and its surroundings as a 3D model") {
                    out = Some(Do::Part3d(i));
                }
            }
        } else if let (1, 1, Some(&v)) = (sel.len(), sel.vias.len(), sel.vias.first()) {
            if button(ui, "3D", "The via through every layer, to look at or solve") {
                out = Some(Do::Via3d(v));
            }
            if let Some(n) = g.vias.get(v).and_then(|v| v.net) {
                if button(ui, "Whole net", "Select all tracks and vias of the net") {
                    out = Some(Do::Net(n));
                }
            }
        }
        if button(ui, "Copy", "Ctrl+C") {
            out = Some(Do::Act(SelAct::Copy));
        }
        if button(ui, "Delete", "Del") {
            out = Some(Do::Act(SelAct::Delete));
        }
        out
    }

    fn quick_do(&mut self, d: Do, sel: &Sel) {
        let Some(s) = &self.scene else { return };
        let b = &s.board;
        match d {
            Do::Act(a) => self.sel_todo = Some(a),
            Do::Align(a) => self.align_sel(a),
            Do::Width(w) => {
                let edits = set_width(b, sel, Length::from_mil(w));
                if !edits.is_empty() {
                    let label = format!("Made the tracks {} wide", self.studio.len(w));
                    self.sel_edit(label, edits);
                }
            }
            Do::Layer(l) => {
                let net = (sel.tracks.iter().next())
                    .and_then(|&i| b.geometry.tracks.get(i)?.net)
                    .or_else(|| {
                        (sel.arcs.iter().next()).and_then(|&i| b.geometry.arcs.get(i)?.net)
                    });
                let rule = net.and_then(|n| trace_core::rules::Resolver::new(b).sizes(n, l).via);
                let (d, h) = rule.map_or_else(|| trace_core::route::common_via(b), |v| v.0);
                match trace_core::relayer::to_layer(b, sel, l, [d, h]) {
                    Ok((edits, put, gone)) => {
                        let vias = |n: usize| format!("{n} via{}", if n == 1 { "" } else { "s" });
                        let mut label =
                            format!("Moved to {}", self.layer_name(&LayerRef::Copper(l)));
                        if put > 0 {
                            label += &format!(", {} added", vias(put));
                        }
                        if gone > 0 {
                            label += &format!(", {} no longer needed removed", vias(gone));
                        }
                        // Vias are renumbered; the tracks keep their places.
                        let mut keep = sel.clone();
                        keep.vias.clear();
                        self.edit.sel = keep;
                        self.sel_edit(label, edits);
                        self.active = crate::scene::Slot::Copper(l);
                        self.scroll_tab = true;
                    }
                    Err(e) => self.message = Some((e, true)),
                }
            }
            Do::Run => {
                self.edit.sel = trace_core::relayer::run(b, sel);
                self.picked = None;
                self.message = Some((trace_core::note::describe(b, &self.edit.sel), false));
            }
            Do::Net(n) => {
                let g = &b.geometry;
                let all = Sel {
                    tracks: (0..g.tracks.len())
                        .filter(|&i| g.tracks[i].net == Some(n) && g.tracks[i].component.is_none())
                        .collect(),
                    arcs: (0..g.arcs.len())
                        .filter(|&i| g.arcs[i].net == Some(n) && g.arcs[i].component.is_none())
                        .collect(),
                    vias: (0..g.vias.len())
                        .filter(|&i| g.vias[i].net == Some(n))
                        .collect(),
                    ..Sel::default()
                };
                self.message = Some((trace_core::note::describe(b, &all), false));
                self.edit.sel = all;
                self.picked = None;
            }
            Do::Schematic(d) => {
                self.search = d;
                self.go_schematic();
                self.find_in_schematic();
            }
            Do::Part3d(i) => {
                if let Some([x0, y0, x1, y1]) = trace_core::select::part_bounds(b, i) {
                    let m = 40.0;
                    let win = [x0 - m, y0 - m, x1 + m, y1 + m];
                    let name = b.components[i].designator.clone();
                    self.message = Some(self.model3d.open_cutout(b, win, Some(&name)));
                    self.model3d.uncut();
                }
            }
            Do::Via3d(v) => self.message = Some(self.model3d.open_via(b, v)),
        }
    }
}

fn set_width(b: &trace_core::Board, sel: &Sel, w: Length) -> Vec<Edit> {
    let g = &b.geometry;
    let mut out = Vec::new();
    for &i in &sel.tracks {
        if let Some(t) = g.tracks.get(i).filter(|t| t.width != w && !t.text) {
            let mut n = t.clone();
            n.width = w;
            out.push(Edit::RemoveTrack {
                index: i,
                track: t.clone(),
            });
            out.push(Edit::InsertTrack { index: i, track: n });
        }
    }
    for &i in &sel.arcs {
        if let Some(a) = g.arcs.get(i).filter(|a| a.width != w) {
            let mut n = a.clone();
            n.width = w;
            out.push(Edit::RemoveArc {
                index: i,
                arc: a.clone(),
            });
            out.push(Edit::InsertArc { index: i, arc: n });
        }
    }
    out
}
