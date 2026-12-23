//! The Properties panel's fields for tracks, arcs, vias, text and
//! dimensions on the board: one of them, or many at once.

use crate::dropping::{shape_name, SHAPES};
use crate::panes::row;
use crate::studio::Pane;
use crate::App;
use eframe::egui::{self, RichText};
use trace_core::edit::Edit;
use trace_core::note::{self, Note, What};
use trace_core::part_text;
use trace_core::select::{Sel, Units};
use trace_core::{Arc, LayerRef, Length, Pad, Track, Via};

/// The value all of `v` share.
fn shared<T: PartialEq>(mut v: impl Iterator<Item = T>) -> Option<T> {
    let first = v.next()?;
    v.all(|x| x == first).then_some(first)
}

/// A field's name, marked when the things it is for differ.
fn name(ui: &mut egui::Ui, text: &str, same: bool) {
    let r = ui.label(RichText::new(text).weak());
    if !same {
        r.on_hover_text("They differ: the first one's is shown; a new value goes to all.");
    }
}

impl App {
    /// A net by name: the new net once typed and Enter is pressed; empty is
    /// no net.
    fn net_field(
        &mut self,
        ui: &mut egui::Ui,
        key: &'static str,
        net: Option<Option<u32>>,
    ) -> Option<Option<u32>> {
        let b = &self.scene.as_ref()?.board;
        let label = |n: Option<u32>| {
            n.and_then(|n| b.nets.get(n as usize))
                .map(|n| n.name.clone())
                .unwrap_or_default()
        };
        let shown = net.map(label).unwrap_or_default();
        let hint = match net {
            None => "several nets",
            _ => "no net",
        };
        let buf = (self.panes.fields)
            .entry(key)
            .or_insert_with(|| shown.clone());
        let r = ui.add(
            egui::TextEdit::singleline(buf)
                .hint_text(hint)
                .desired_width(140.0),
        );
        if !r.lost_focus() {
            if !r.has_focus() {
                *buf = shown;
            }
            return None;
        }
        let typed = buf.trim().to_string();
        self.panes.fields.remove(key);
        if !ui.input(|i| i.key_pressed(egui::Key::Enter)) || typed == shown {
            return None;
        }
        if typed.is_empty() {
            return Some(None);
        }
        let found = trace_core::stitch::net_named(b, &typed);
        if found.is_none() {
            self.message = Some((format!("No net called \u{201c}{typed}\u{201d}."), true));
        }
        found.map(Some)
    }

    /// The layers a line can go on. `None` for things on several.
    fn layer_field(
        &self,
        ui: &mut egui::Ui,
        id: &str,
        on: Option<&LayerRef>,
        copper: bool,
    ) -> Option<LayerRef> {
        let n = self.scene.as_ref()?.copper_count;
        let mut all: Vec<LayerRef> = (0..n).map(LayerRef::Copper).collect();
        if !copper {
            all.extend([LayerRef::TopSilk, LayerRef::BottomSilk, LayerRef::Keepout]);
            all.extend([LayerRef::Other(37), LayerRef::Other(38)]);
            all.extend((1..=16).map(LayerRef::Mechanical));
        }
        let shown = on.map_or("several".into(), |l| self.layer_name(l));
        let mut out = None;
        egui::ComboBox::from_id_salt(id)
            .selected_text(shown)
            .show_ui(ui, |ui| {
                for l in all {
                    let mine = on == Some(&l);
                    if ui.selectable_label(mine, self.layer_name(&l)).clicked() && !mine {
                        out = Some(l);
                    }
                }
            });
        out
    }

    /// Two length fields for a place on the board.
    fn place_fields(
        &mut self,
        ui: &mut egui::Ui,
        keys: [&'static str; 2],
        label: &str,
        p: &mut trace_core::Point,
    ) -> bool {
        let mut changed = false;
        for (key, axis, v) in [(keys[0], "X", &mut p.x), (keys[1], "Y", &mut p.y)] {
            name(ui, format!("{label} {axis}").trim(), true);
            ui.horizontal(|ui| {
                if let Some(n) = self.len_field(ui, key, v.mil()) {
                    *v = Length::from_mil(n);
                    changed = true;
                }
            });
            ui.end_row();
        }
        changed
    }

    /// A length field for many things; `f` puts the new value on each.
    fn size_field(
        &mut self,
        ui: &mut egui::Ui,
        key: &'static str,
        label: &str,
        v: &[Length],
    ) -> Option<Length> {
        name(ui, label, shared(v.iter()).is_some());
        let mut out = None;
        ui.horizontal(|ui| {
            out = self.len_field(ui, key, v.first().map_or(0.0, |l| l.mil()));
            if shared(v.iter()).is_none() {
                ui.label(RichText::new("mixed").weak());
            }
        });
        ui.end_row();
        out.filter(|v| *v > 0.0).map(Length::from_mil)
    }

    /// The fields for the selection's tracks, arcs and vias, or for the one
    /// text or dimension it is.
    pub(crate) fn item_fields(&mut self, ui: &mut egui::Ui, sel: &Sel) {
        let Some(scene) = &self.scene else { return };
        let g = &scene.board.geometry;
        if let Some(k) = note::only(&scene.board, sel) {
            let n = g.notes[k].clone();
            self.note_fields(ui, Whose::Board(k), n);
            return;
        }
        if let Some((part, label)) = part_text::only(&scene.board, sel) {
            match label {
                Some(l) => self.note_fields(ui, Whose::Part(part, l.tracks), l.note),
                None => {
                    ui.label(RichText::new("Part text").strong());
                    ui.label(
                        RichText::new("Drag it, turn it with Ctrl+R, or delete it.")
                            .weak()
                            .small(),
                    );
                }
            }
            return;
        }
        let tracks: Vec<(usize, Track)> = (sel.tracks.iter())
            .filter_map(|&i| Some((i, g.tracks.get(i)?.clone())))
            .collect();
        let arcs: Vec<(usize, Arc)> = (sel.arcs.iter())
            .filter_map(|&i| Some((i, g.arcs.get(i)?.clone())))
            .collect();
        let vias: Vec<(usize, Via)> = (sel.vias.iter())
            .filter_map(|&i| Some((i, g.vias.get(i)?.clone())))
            .collect();
        let pads: Vec<(usize, Pad)> = (sel.pads.iter())
            .filter_map(|&i| Some((i, g.pads.get(i)?.clone())))
            .collect();
        if !tracks.is_empty() {
            self.track_fields(ui, &tracks);
        }
        if !arcs.is_empty() {
            self.arc_fields(ui, &arcs);
        }
        if !vias.is_empty() {
            self.via_fields(ui, &vias);
        }
        if !pads.is_empty() {
            self.pad_fields(ui, &pads);
        }
    }

    fn track_fields(&mut self, ui: &mut egui::Ui, all: &[(usize, Track)]) {
        let mut new: Vec<(usize, Track)> = all.to_vec();
        let (mut what, mut changed) = ("", false);
        let one = all.len() == 1;
        ui.label(RichText::new(count(all.len(), "Track", "tracks")).strong());
        grid("prop_track", ui, |ui| {
            name(ui, "Net", true);
            let net = shared(all.iter().map(|t| t.1.net));
            if let Some(n) = self.net_field(ui, "track_net", net) {
                new.iter_mut().for_each(|t| t.1.net = n);
                (what, changed) = ("net", true);
            }
            ui.end_row();
            name(ui, "Layer", true);
            let on = shared(all.iter().map(|t| &t.1.layer));
            if let Some(l) = self.layer_field(ui, "track_layer", on, false) {
                new.iter_mut().for_each(|t| t.1.layer = l.clone());
                (what, changed) = ("layer", true);
            }
            ui.end_row();
            let w: Vec<Length> = all.iter().map(|t| t.1.width).collect();
            if let Some(w) = self.size_field(ui, "track_w", "Width", &w) {
                new.iter_mut().for_each(|t| t.1.width = w);
                (what, changed) = ("width", true);
            }
            let len = |t: &Track| {
                (t.end.x.mil() - t.start.x.mil()).hypot(t.end.y.mil() - t.start.y.mil())
            };
            if one {
                let t = &mut new[0].1;
                if self.place_fields(ui, ["track_x1", "track_y1"], "Start", &mut t.start)
                    | self.place_fields(ui, ["track_x2", "track_y2"], "End", &mut t.end)
                {
                    (what, changed) = ("place", true);
                }
            }
            let total: f64 = all.iter().map(|t| len(&t.1)).sum();
            row(ui, "Length", self.studio.len(total));
        });
        if changed && new.iter().all(|t| t.1.start != t.1.end) {
            let edits = (all.iter().zip(&new))
                .flat_map(|((i, a), (_, b))| {
                    [
                        Edit::RemoveTrack {
                            index: *i,
                            track: a.clone(),
                        },
                        Edit::InsertTrack {
                            index: *i,
                            track: b.clone(),
                        },
                    ]
                })
                .collect();
            self.sel_edit(changed_what(all.len(), "a track", "tracks", what), edits);
        }
    }

    fn arc_fields(&mut self, ui: &mut egui::Ui, all: &[(usize, Arc)]) {
        let mut new: Vec<(usize, Arc)> = all.to_vec();
        let (mut what, mut changed) = ("", false);
        ui.label(RichText::new(count(all.len(), "Arc", "arcs")).strong());
        grid("prop_arc", ui, |ui| {
            name(ui, "Net", true);
            let net = shared(all.iter().map(|t| t.1.net));
            if let Some(n) = self.net_field(ui, "arc_net", net) {
                new.iter_mut().for_each(|t| t.1.net = n);
                (what, changed) = ("net", true);
            }
            ui.end_row();
            name(ui, "Layer", true);
            let on = shared(all.iter().map(|t| &t.1.layer));
            if let Some(l) = self.layer_field(ui, "arc_layer", on, false) {
                new.iter_mut().for_each(|t| t.1.layer = l.clone());
                (what, changed) = ("layer", true);
            }
            ui.end_row();
            let w: Vec<Length> = all.iter().map(|t| t.1.width).collect();
            if let Some(w) = self.size_field(ui, "arc_w", "Width", &w) {
                new.iter_mut().for_each(|t| t.1.width = w);
                (what, changed) = ("width", true);
            }
            if let [(_, a)] = &mut new[..] {
                if let Some(r) = self.size_field(ui, "arc_r", "Radius", &[a.radius]) {
                    a.radius = r;
                    (what, changed) = ("radius", true);
                }
                if self.place_fields(ui, ["arc_x", "arc_y"], "Centre", &mut a.center) {
                    (what, changed) = ("place", true);
                }
                for (key, label, v) in [
                    ("arc_a", "Start angle", &mut a.start_deg),
                    ("arc_b", "End angle", &mut a.end_deg),
                ] {
                    name(ui, label, true);
                    ui.horizontal(|ui| {
                        if let Some(d) = self.num_field(ui, key, *v, "°") {
                            *v = d;
                            (what, changed) = ("angles", true);
                        }
                    });
                    ui.end_row();
                }
            }
        });
        if changed {
            let edits = (all.iter().zip(&new))
                .flat_map(|((i, a), (_, b))| {
                    [
                        Edit::RemoveArc {
                            index: *i,
                            arc: a.clone(),
                        },
                        Edit::InsertArc {
                            index: *i,
                            arc: b.clone(),
                        },
                    ]
                })
                .collect();
            self.sel_edit(changed_what(all.len(), "an arc", "arcs", what), edits);
        }
    }

    fn via_fields(&mut self, ui: &mut egui::Ui, all: &[(usize, Via)]) {
        let mut new: Vec<(usize, Via)> = all.to_vec();
        let (mut what, mut changed) = ("", false);
        ui.label(RichText::new(count(all.len(), "Via", "vias")).strong());
        grid("prop_via", ui, |ui| {
            name(ui, "Net", true);
            let net = shared(all.iter().map(|t| t.1.net));
            if let Some(n) = self.net_field(ui, "via_net", net) {
                new.iter_mut().for_each(|t| t.1.net = n);
                (what, changed) = ("net", true);
            }
            ui.end_row();
            let d: Vec<Length> = all.iter().map(|t| t.1.diameter).collect();
            if let Some(d) = self.size_field(ui, "via_d", "Diameter", &d) {
                for (_, v) in &mut new {
                    v.diameter = d;
                    v.rings.clear();
                }
                (what, changed) = ("diameter", true);
            }
            let h: Vec<Length> = all.iter().map(|t| t.1.hole).collect();
            if let Some(h) = self.size_field(ui, "via_h", "Hole", &h) {
                new.iter_mut().for_each(|t| t.1.hole = h);
                (what, changed) = ("hole", true);
            }
            for (id, label, top) in [("via_from", "From", true), ("via_to", "To", false)] {
                name(ui, label, true);
                let on =
                    shared(all.iter().map(|t| {
                        LayerRef::Copper(if top { t.1.from_layer } else { t.1.to_layer })
                    }));
                if let Some(LayerRef::Copper(l)) = self.layer_field(ui, id, on.as_ref(), true) {
                    for (_, v) in &mut new {
                        if top {
                            v.from_layer = l;
                        } else {
                            v.to_layer = l;
                        }
                        v.rings.clear();
                    }
                    (what, changed) = ("layers", true);
                }
                ui.end_row();
            }
            if let [(_, v)] = &mut new[..] {
                if self.place_fields(ui, ["via_x", "via_y"], "", &mut v.at) {
                    (what, changed) = ("place", true);
                }
            }
        });
        if !changed {
            return;
        }
        if new.iter().any(|(_, v)| v.hole >= v.diameter) {
            self.message = Some(("A via's hole must be smaller than its pad.".into(), true));
            return;
        }
        if new.iter().any(|(_, v)| v.from_layer >= v.to_layer) {
            self.message = Some((
                "A via goes from an upper layer to a lower one.".into(),
                true,
            ));
            return;
        }
        let edits = (all.iter().zip(&new))
            .flat_map(|((i, a), (_, b))| {
                [
                    Edit::RemoveVia {
                        index: *i,
                        via: a.clone(),
                    },
                    Edit::InsertVia {
                        index: *i,
                        via: b.clone(),
                    },
                ]
            })
            .collect();
        self.sel_edit(changed_what(all.len(), "a via", "vias", what), edits);
    }

    fn pad_fields(&mut self, ui: &mut egui::Ui, all: &[(usize, Pad)]) {
        let last = self.scene.as_ref().map_or(1, |s| s.copper_count).max(1) - 1;
        let mut new: Vec<(usize, Pad)> = all.to_vec();
        let (mut what, mut changed) = ("", false);
        // A new size or shape is the same on every layer.
        let plain = |p: &mut Pad| {
            p.outline.clear();
            p.stack.clear();
        };
        ui.label(RichText::new(count(all.len(), "Pad", "pads")).strong());
        grid("prop_pad", ui, |ui| {
            if let [(_, p)] = &mut new[..] {
                name(ui, "Name", true);
                let buf = (self.panes.fields)
                    .entry("pad_name")
                    .or_insert_with(|| p.name.clone());
                let r = ui.add(egui::TextEdit::singleline(buf).desired_width(80.0));
                if r.lost_focus() && *buf != p.name {
                    p.name = buf.trim().to_string();
                    (what, changed) = ("name", true);
                }
                ui.end_row();
            }
            name(ui, "Net", true);
            let net = shared(all.iter().map(|t| t.1.net));
            if let Some(n) = self.net_field(ui, "pad_net", net) {
                new.iter_mut().for_each(|t| t.1.net = n);
                (what, changed) = ("net", true);
            }
            ui.end_row();
            let hole: Vec<Length> = all.iter().map(|t| t.1.hole).collect();
            let through = shared(all.iter().map(|t| t.1.hole.0 > 0));
            name(ui, "Kind", through.is_some());
            let on = match (through, shared(all.iter().map(|t| &t.1.layer))) {
                (Some(true), _) => "Through-hole".to_string(),
                (Some(false), Some(l)) => self.layer_name(l),
                _ => "several".into(),
            };
            let mut to = None;
            egui::ComboBox::from_id_salt("pad_kind")
                .selected_text(on)
                .show_ui(ui, |ui| {
                    for (label, l) in [
                        ("Top surface", LayerRef::Copper(0)),
                        ("Bottom surface", LayerRef::Copper(last)),
                        ("Through-hole", LayerRef::AllCopper),
                    ] {
                        if ui.selectable_label(false, label).clicked() {
                            to = Some(l);
                        }
                    }
                });
            if let Some(l) = to {
                for (_, p) in &mut new {
                    if l != LayerRef::AllCopper {
                        p.hole = Length(0);
                        p.fab.unplated = false;
                    } else if p.hole.0 == 0 {
                        p.hole = Length(p.size_x.0.min(p.size_y.0) * 3 / 5);
                    }
                    p.stack.clear();
                    p.layer = l.clone();
                }
                (what, changed) = ("kind", true);
            }
            ui.end_row();
            for (key, label, x) in [("pad_sx", "X size", true), ("pad_sy", "Y size", false)] {
                let v: Vec<Length> = (all.iter())
                    .map(|t| if x { t.1.size_x } else { t.1.size_y })
                    .collect();
                if let Some(v) = self.size_field(ui, key, label, &v) {
                    for (_, p) in &mut new {
                        *(if x { &mut p.size_x } else { &mut p.size_y }) = v;
                        plain(p);
                    }
                    (what, changed) = ("size", true);
                }
            }
            if through != Some(false) {
                if let Some(h) = self.size_field(ui, "pad_h", "Hole", &hole) {
                    for (_, p) in new.iter_mut().filter(|t| t.1.hole.0 > 0) {
                        // A bare hole's size is its hole.
                        if p.fab.unplated && p.size_x == p.hole && p.size_y == p.hole {
                            (p.size_x, p.size_y) = (h, h);
                        }
                        p.hole = h;
                    }
                    (what, changed) = ("hole", true);
                }
                name(ui, "Plated", true);
                let mut plated = !all[0].1.fab.unplated;
                if ui.checkbox(&mut plated, "").changed() {
                    new.iter_mut().for_each(|t| t.1.fab.unplated = !plated);
                    (what, changed) = ("plating", true);
                }
                ui.end_row();
            }
            name(ui, "Shape", true);
            let shape = shared(all.iter().map(|t| t.1.shape));
            egui::ComboBox::from_id_salt("pad_shape")
                .selected_text(shape.map_or("several", shape_name))
                .show_ui(ui, |ui| {
                    for s in SHAPES {
                        if ui
                            .selectable_label(shape == Some(s), shape_name(s))
                            .clicked()
                        {
                            for (_, p) in &mut new {
                                p.shape = s;
                                plain(p);
                            }
                            (what, changed) = ("shape", true);
                        }
                    }
                });
            ui.end_row();
            if let [(_, p)] = &mut new[..] {
                name(ui, "Rotation", true);
                ui.horizontal(|ui| {
                    if let Some(d) = self.num_field(ui, "pad_r", p.rotation_deg, "°") {
                        p.rotation_deg = d.rem_euclid(360.0);
                        plain(p);
                        (what, changed) = ("rotation", true);
                    }
                });
                ui.end_row();
                let was = p.at;
                if self.place_fields(ui, ["pad_x", "pad_y"], "", &mut p.at) {
                    let (dx, dy) = (p.at.x.0 - was.x.0, p.at.y.0 - was.y.0);
                    let lands = p.stack.iter_mut().flat_map(|l| &mut l.outline);
                    for q in p.outline.iter_mut().chain(lands) {
                        q.x.0 += dx;
                        q.y.0 += dy;
                    }
                    (what, changed) = ("place", true);
                }
            }
        });
        if !changed {
            return;
        }
        let bad = |p: &Pad| {
            let small = p.size_x.0.min(p.size_y.0);
            p.hole.0 > small || (p.hole.0 == small && !p.fab.unplated)
        };
        if new.iter().any(|(_, p)| bad(p)) {
            self.message = Some(("A pad's hole must be smaller than the pad.".into(), true));
            return;
        }
        let edits = (all.iter().zip(&new))
            .flat_map(|((i, a), (_, b))| {
                [
                    Edit::RemovePad {
                        index: *i,
                        pad: a.clone(),
                    },
                    Edit::InsertPad {
                        index: *i,
                        pad: b.clone(),
                    },
                ]
            })
            .collect();
        self.sel_edit(changed_what(all.len(), "a pad", "pads", what), edits);
    }

    fn note_fields(&mut self, ui: &mut egui::Ui, whose: Whose, was: Note) {
        let mut n = was.clone();
        let dim = matches!(n.what, What::Dim { .. } | What::Gauge { .. });
        let title = match (&whose, &n.what) {
            (Whose::Part(..), What::Text { text, .. }) => format!("Part label {text}"),
            (_, What::Dim { .. }) => "Dimension".into(),
            (_, What::Gauge { kind, .. }) => kind.label().into(),
            _ => "Text".into(),
        };
        ui.label(RichText::new(title).strong());
        // A part's label says what the part is called.
        let own = matches!(whose, Whose::Board(_));
        if let (What::Text { text, .. }, true) = (&mut n.what, own) {
            let buf = (self.panes.fields)
                .entry("note_text")
                .or_insert_with(|| text.clone());
            // Read off the key's own event: Shift may be up again by now.
            let enter = ui.input(|i| {
                i.events.iter().any(|e| {
                    matches!(e, egui::Event::Key { key: egui::Key::Enter, pressed: true, modifiers, .. }
                        if !modifiers.shift)
                })
            });
            let r = ui.add(
                egui::TextEdit::multiline(buf)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .return_key(egui::KeyboardShortcut::new(
                        egui::Modifiers::SHIFT,
                        egui::Key::Enter,
                    )),
            );
            if std::mem::take(&mut self.panes.focus_text) {
                r.request_focus();
            }
            let done = r.has_focus() && enter;
            if done {
                r.surrender_focus();
            }
            if (done || r.lost_focus()) && !buf.trim().is_empty() {
                *text = buf.trim_end().to_string();
            } else if !r.has_focus() {
                *buf = text.clone();
            }
            ui.label(
                RichText::new("Enter applies it; Shift+Enter starts a new line.")
                    .weak()
                    .small(),
            );
        }
        grid("prop_note", ui, |ui| {
            name(ui, "Layer", true);
            let on = n.layer.clone();
            if let Some(l) = self.layer_field(ui, "note_layer", Some(&on), false) {
                // To the other side: it reads from there.
                let last = self.scene.as_ref().map_or(1, |s| s.copper_count) - 1;
                let below = |l: &LayerRef| match l {
                    LayerRef::BottomSilk => Some(true),
                    LayerRef::TopSilk => Some(false),
                    LayerRef::Copper(c) => Some(*c > 0 && *c == last),
                    _ => None,
                };
                if let Some(m) = below(&l) {
                    n.mirror = m;
                }
                n.layer = l;
            }
            ui.end_row();
            if let Some(h) = self.size_field(ui, "note_h", "Height", &[n.height]) {
                n.height = h;
            }
            if let Some(w) = self.size_field(ui, "note_w", "Stroke", &[n.width]) {
                n.width = w;
            }
            match &mut n.what {
                What::Text {
                    at, rotation_deg, ..
                } => {
                    self.place_fields(ui, ["note_x", "note_y"], "", at);
                    name(ui, "Rotation", true);
                    ui.horizontal(|ui| {
                        if let Some(d) = self.num_field(ui, "note_r", *rotation_deg, "°") {
                            *rotation_deg = d.rem_euclid(360.0);
                        }
                    });
                    ui.end_row();
                }
                What::Dim {
                    a,
                    b,
                    offset,
                    units,
                } => {
                    name(ui, "Units", true);
                    ui.horizontal(|ui| {
                        for u in Units::ALL {
                            ui.selectable_value(units, u, u.label());
                        }
                    });
                    ui.end_row();
                    name(ui, "Line at", true);
                    ui.horizontal(|ui| {
                        if let Some(o) = self.len_field(ui, "note_o", offset.mil()) {
                            *offset = Length::from_mil(o);
                        }
                    })
                    .response
                    .on_hover_text(
                        "How far the line sits from the points; negative is the other side",
                    );
                    ui.end_row();
                    self.place_fields(ui, ["note_x1", "note_y1"], "From", a);
                    self.place_fields(ui, ["note_x2", "note_y2"], "To", b);
                }
                What::Gauge {
                    kind,
                    points,
                    units,
                } => {
                    if *kind != trace_core::gauge::Gauge::Angle {
                        name(ui, "Units", true);
                        ui.horizontal(|ui| {
                            for u in Units::ALL {
                                ui.selectable_value(units, u, u.label());
                            }
                        });
                        ui.end_row();
                    }
                    const KEYS: [[&str; 2]; 4] = [
                        ["note_x1", "note_y1"],
                        ["note_x2", "note_y2"],
                        ["note_x3", "note_y3"],
                        ["note_x4", "note_y4"],
                    ];
                    for ((p, keys), label) in points.iter_mut().zip(KEYS).zip(kind.names()) {
                        self.place_fields(ui, keys, label, p);
                    }
                }
            }
            name(ui, "Mirrored", true);
            ui.checkbox(&mut n.mirror, "Reads from below");
            ui.end_row();
        });
        if n == was {
            return;
        }
        // Other words or another size take their own room.
        if let (
            What::Text { text: a, .. },
            What::Text {
                text: b, length, ..
            },
        ) = (&was.what, &mut n.what)
        {
            if a != b || was.height != n.height {
                *length = None;
            }
        }
        let Some(scene) = &self.scene else { return };
        let made = match &whose {
            Whose::Board(k) => note::change(&scene.board, *k, n),
            Whose::Part(p, old) => Some(part_text::put(&scene.board, *p, old, Some(&n))),
        };
        let Some((edits, sel)) = made else { return };
        let label = if dim {
            "Changed a dimension".into()
        } else {
            format!("Changed {}", was.describe().to_lowercase_first())
        };
        self.apply_edits(&label, edits);
        self.picked = None;
        self.edit.sel = sel;
    }

    /// Shows or hides a part's designator, and selects it to be moved.
    pub(crate) fn label_buttons(&mut self, ui: &mut egui::Ui, part: usize) {
        let Some(scene) = &self.scene else { return };
        let b = &scene.board;
        let name = b.components[part].designator.clone();
        match part_text::designator(b, part) {
            Some(l) => {
                if ui
                    .button("Select")
                    .on_hover_text("To move, turn or size it by itself")
                    .clicked()
                {
                    self.edit.sel = Sel {
                        tracks: l.tracks.into_iter().collect(),
                        ..Sel::default()
                    };
                    self.picked = None;
                } else if ui.button("Hide").clicked() {
                    let e = part_text::put(b, part, &l.tracks, None).0;
                    self.sel_edit(format!("Hid {name}'s label"), e);
                }
            }
            None => {
                if ui.button("Show").clicked() {
                    if let Some(n) = part_text::fresh(b, part) {
                        let e = part_text::put(b, part, &[], Some(&n)).0;
                        self.sel_edit(format!("Showed {name}'s label"), e);
                    }
                }
            }
        }
    }

    /// Shows the Properties panel, with the cursor in the text's words.
    pub(crate) fn edit_text(&mut self) {
        self.studio.show(Pane::Properties);
        self.panes.focus_text = true;
    }
}

/// What a text belongs to: the board's note, or a part's strokes.
enum Whose {
    Board(usize),
    Part(usize, Vec<usize>),
}

trait LowerFirst {
    fn to_lowercase_first(&self) -> String;
}

impl LowerFirst for String {
    fn to_lowercase_first(&self) -> String {
        let mut c = self.chars();
        c.next()
            .map(|f| f.to_lowercase().chain(c).collect())
            .unwrap_or_default()
    }
}

fn grid(id: &str, ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, add);
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        one.into()
    } else {
        format!("{n} {many}")
    }
}

fn changed_what(n: usize, one: &str, many: &str, what: &str) -> String {
    if n == 1 {
        format!("Changed {one}'s {what}")
    } else {
        format!("Changed the {what} of {n} {many}")
    }
}
