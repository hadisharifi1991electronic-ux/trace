//! Selecting many things on the board, and placing text and dimensions:
//! the state behind box selection, Ctrl+click, dragging a selection,
//! copy and paste, and the Text and Dimension tools.

use crate::canvas::{draw, grow, View};
use crate::scene::{Geom, Prim, Scene, Slot, Source};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Shape, Stroke};
use trace_core::gauge::Gauge;
use trace_core::note::Note;
use trace_core::select::{Clip, Sel, TextStyle, Units};
use trace_core::{LayerRef, Track};

/// Where placed text and dimensions go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    TopSilk,
    BottomSilk,
    /// The current copper layer.
    Copper,
    Mechanical,
}

impl Place {
    const ALL: [Place; 4] = [
        Place::TopSilk,
        Place::BottomSilk,
        Place::Copper,
        Place::Mechanical,
    ];

    fn label(self) -> &'static str {
        match self {
            Place::TopSilk => "Top silk",
            Place::BottomSilk => "Bottom silk",
            Place::Copper => "Current copper layer",
            Place::Mechanical => "Mechanical",
        }
    }
}

/// The kinds of dimension, as the Dimension tool lists them.
pub const DIM_KINDS: [Option<Gauge>; 6] = [
    None,
    Some(Gauge::Along(0.0)),
    Some(Gauge::Along(90.0)),
    Some(Gauge::Radius),
    Some(Gauge::Diameter),
    Some(Gauge::Angle),
];

pub struct Editing {
    pub sel: Sel,
    pub clip: Option<Clip>,
    /// A box being dragged out (board mil): where it started.
    pub boxing: Option<[f32; 2]>,
    /// The selection being dragged: where the drag started.
    pub dragging: Option<[f32; 2]>,
    /// How far it was turned meanwhile, degrees.
    pub turned: f64,
    pub text: String,
    pub text_on: Place,
    pub dim_on: Place,
    /// Which mechanical layer.
    pub mech: u8,
    pub height: f64,
    pub width: f64,
    pub rotation: f64,
    /// Points of the dimension being placed: two ends, then the offset.
    pub dim: Vec<[f64; 2]>,
    /// Its kind; `None` is point to point.
    pub dim_kind: Option<Gauge>,
    pub units: Units,
    /// Arrow keys move the selection this far (mil); ten times with Shift.
    pub nudge: f64,
}

impl Default for Editing {
    fn default() -> Self {
        Editing {
            sel: Sel::default(),
            clip: None,
            boxing: None,
            dragging: None,
            turned: 0.0,
            text: "TEXT".into(),
            text_on: Place::TopSilk,
            dim_on: Place::Mechanical,
            mech: 1,
            height: 60.0,
            width: 6.0,
            rotation: 0.0,
            dim: Vec::new(),
            dim_kind: None,
            units: Units::Mil,
            nudge: 5.0,
        }
    }
}

const SEL: Color32 = Color32::from_rgb(90, 220, 255);

/// What a primitive stands for in a selection: its part, or itself.
pub fn item_of(p: &Prim) -> Sel {
    let mut s = Sel::default();
    match (p.component, p.source) {
        (Some(c), _) => {
            s.parts.insert(c as usize);
        }
        (None, Source::Track(i)) => {
            s.tracks.insert(i);
        }
        (None, Source::Arc(i)) => {
            s.arcs.insert(i);
        }
        (None, Source::Via(i)) => {
            s.vias.insert(i);
        }
        (None, Source::Pad(i)) => {
            s.pads.insert(i);
        }
    }
    s
}

/// What a click at `at` on primitive `i` picks: `item_of` it, and all of a
/// text or dimension it is a stroke of. A part's label is picked by itself,
/// but over a part's body only once it is in `sel`: there the part is meant.
pub fn pick_of(scene: &Scene, sel: &Sel, i: usize, at: [f32; 2]) -> Sel {
    let b = &scene.board;
    let p = &scene.prims[i];
    let text = |k: usize| b.geometry.tracks.get(k).is_some_and(|t| t.text);
    if let (Some(_), Source::Track(k)) = (p.component, p.source) {
        let over = |r: [f64; 4]| {
            let (x, y) = (at[0] as f64, at[1] as f64);
            x >= r[0] && x <= r[2] && y >= r[1] && y <= r[3]
        };
        let body = || {
            let all = trace_core::select::all_part_bounds(b);
            all.into_iter().flatten().any(over)
        };
        if text(k) && (sel.tracks.contains(&k) || !body()) {
            if let Some(l) = trace_core::part_text::label_at(b, k) {
                return Sel {
                    tracks: l.into_iter().collect(),
                    ..Sel::default()
                };
            }
        }
    }
    let mut s = item_of(p);
    trace_core::note::whole(b, &mut s, false);
    s
}

pub fn holds(sel: &Sel, p: &Prim) -> bool {
    match (p.component, p.source) {
        (Some(c), Source::Track(i)) => sel.parts.contains(&(c as usize)) || sel.tracks.contains(&i),
        (Some(c), _) => sel.parts.contains(&(c as usize)),
        (None, Source::Track(i)) => sel.tracks.contains(&i),
        (None, Source::Arc(i)) => sel.arcs.contains(&i),
        (None, Source::Via(i)) => sel.vias.contains(&i),
        (None, Source::Pad(i)) => sel.pads.contains(&i),
    }
}

/// A shape where `c` takes it.
pub fn carried(g: &Geom, c: &trace_core::select::Carry) -> Geom {
    let at = |x: f32, y: f32| c.xy([x as f64, y as f64]).map(|v| v as f32);
    match *g {
        Geom::Seg { x1, y1, x2, y2, w } => {
            let ([x1, y1], [x2, y2]) = (at(x1, y1), at(x2, y2));
            Geom::Seg { x1, y1, x2, y2, w }
        }
        Geom::Circle { x, y, r } => {
            let [x, y] = at(x, y);
            Geom::Circle { x, y, r }
        }
        Geom::Rect { x, y, sx, sy, rot } => {
            let ([x, y], rot) = (at(x, y), rot + c.deg as f32);
            Geom::Rect { x, y, sx, sy, rot }
        }
    }
}

pub fn seg(t: &Track) -> Geom {
    Geom::Seg {
        x1: t.start.x.mil() as f32,
        y1: t.start.y.mil() as f32,
        x2: t.end.x.mil() as f32,
        y2: t.end.y.mil() as f32,
        w: t.width.mil() as f32,
    }
}

impl Editing {
    /// The layer text or a dimension goes on; `active` is the current layer.
    fn layer(&self, on: Place, active: Slot) -> LayerRef {
        match on {
            Place::TopSilk => LayerRef::TopSilk,
            Place::BottomSilk => LayerRef::BottomSilk,
            Place::Copper => match active {
                Slot::Copper(l) => LayerRef::Copper(l),
                _ => LayerRef::Copper(0),
            },
            Place::Mechanical => LayerRef::Mechanical(self.mech),
        }
    }

    /// How text sits there: mirrored on the bottom layers.
    fn style(&self, on: Place, active: Slot, copper: u8) -> TextStyle {
        let layer = self.layer(on, active);
        let mirror = match layer {
            LayerRef::BottomSilk => true,
            LayerRef::Copper(l) => copper > 1 && l + 1 == copper,
            _ => false,
        };
        TextStyle {
            layer,
            height: self.height,
            width: self.width,
            rotation_deg: self.rotation,
            mirror,
        }
    }

    pub fn text_note(&self, at: [f64; 2], active: Slot, copper: u8) -> Option<Note> {
        if self.text.trim().is_empty() {
            return None;
        }
        let style = self.style(self.text_on, active, copper);
        Some(Note::text(self.text.trim_end(), at, &style))
    }

    /// The dimension so far, with the cursor standing in for the next point.
    pub fn dim_note(&self, cursor: Option<[f64; 2]>, active: Slot, copper: u8) -> Option<Note> {
        let mut pts = self.dim.clone();
        pts.extend(cursor);
        if pts.len() < 2 || pts[0] == pts[1] {
            return None;
        }
        if let Some(k) = self.dim_kind {
            // Shown before the last point is there: as if it were here.
            let last = pts[pts.len() - 1];
            if k == Gauge::Angle && pts.len() < 3 {
                return None;
            }
            pts.resize(k.points(), last);
            let style = self.style(self.dim_on, active, copper);
            let n = Note::gauge(k, &pts, &style, self.units);
            return (!n.strokes().is_empty()).then_some(n);
        }
        let (a, b) = (pts[0], pts[1]);
        let offset = match pts.get(2) {
            Some(c) => {
                let d = [b[0] - a[0], b[1] - a[1]];
                let len = d[0].hypot(d[1]).max(1e-9);
                // Signed distance to the left of a→b.
                (-(d[1]) * (c[0] - a[0]) + d[0] * (c[1] - a[1])) / len
            }
            None => 0.0,
        };
        let style = self.style(self.dim_on, active, copper);
        Some(Note::dimension(a, b, offset, &style, self.units))
    }

    /// A click of the Dimension tool: the dimension once it has three
    /// points.
    pub fn dim_click(&mut self, p: [f64; 2], active: Slot, copper: u8) -> Option<Note> {
        if self.dim.len() == 1 && (self.dim[0][0] - p[0]).hypot(self.dim[0][1] - p[1]) < 1e-3 {
            return None;
        }
        if self.dim.len() + 1 < self.dim_kind.map_or(3, Gauge::points) {
            self.dim.push(p);
            return None;
        }
        let n = self.dim_note(Some(p), active, copper);
        self.dim.clear();
        n
    }

    /// Where a dragged selection is held and how far it goes: with parts in
    /// it, by whole steps of the snap grid.
    pub fn pull(&self, a: [f32; 2], b: [f32; 2], step: f32) -> ([f32; 2], [f32; 2]) {
        let step = if self.sel.parts.is_empty() { 0.0 } else { step };
        let on = |p: [f32; 2]| crate::placing::on_grid(p.map(f64::from), step as f64);
        let (a, b) = (on(a), on(b));
        let by = [b[0] - a[0], b[1] - a[1]];
        (a.map(|v| v as f32), by.map(|v| v as f32))
    }

    /// How a selection taken at `from` goes along, turned about there.
    pub fn carry(&self, from: [f32; 2], by: [f32; 2]) -> trace_core::select::Carry {
        trace_core::select::Carry {
            about: from.map(f64::from),
            deg: self.turned,
            by: by.map(f64::from),
        }
    }

    /// The selection, highlighted, and taken along while dragged (from where, how far).
    pub fn draw(
        &self,
        shapes: &mut Vec<Shape>,
        scene: &Scene,
        view: &View,
        drag: Option<([f32; 2], [f32; 2])>,
        picked: bool,
    ) {
        let offset = drag.map(|d| d.1);
        // One clicked track, arc or via shows as picked (in yellow) alone.
        let lone = self.sel.parts.is_empty() && self.sel.len() == 1 && picked;
        if self.sel.is_empty() || (lone && offset.is_none()) {
            return;
        }
        let c = {
            let (from, by) = drag.unwrap_or_default();
            self.carry(from, by)
        };
        // Tracks alone drag as Altium's: joined tracks stretch along.
        if let Some(o) = offset {
            let nm = trace_core::Length::NM_PER_MIL;
            if let Some((moved, added)) = trace_core::track_drag::dragged(
                &scene.board,
                &self.sel,
                [o[0] as f64 * nm, o[1] as f64 * nm],
            ) {
                let seg = |t: &Track| Geom::Seg {
                    x1: t.start.x.mil() as f32,
                    y1: t.start.y.mil() as f32,
                    x2: t.end.x.mil() as f32,
                    y2: t.end.y.mil() as f32,
                    w: t.width.mil() as f32,
                };
                for t in moved.iter().map(|(_, t)| t).chain(&added) {
                    draw(shapes, view, &seg(t), SEL.gamma_multiply(0.7));
                }
                return;
            }
        }
        let vis = view.visible();
        let pad = 40.0 / view.scale;
        // Every dark edge first, so none covers a neighbour.
        let mut top = Vec::new();
        for p in scene.prims.iter().filter(|p| holds(&self.sel, p)) {
            // What is hidden stays hidden; dragged, the outline helps.
            if !scene.shows(p) && (offset.is_none() || p.slot != Slot::Mechanical) {
                continue;
            }
            let g = carried(&p.geom, &c);
            let b = g.bbox();
            if b[2] < vis[0] - pad
                || b[0] > vis[2] + pad
                || b[3] < vis[1] - pad
                || b[1] > vis[3] + pad
            {
                continue;
            }
            if offset.is_none() {
                draw(
                    shapes,
                    view,
                    &grow(&g, 1.5 / view.scale),
                    Color32::from_rgb(20, 20, 28),
                );
                draw(&mut top, view, &g, SEL);
            } else {
                draw(shapes, view, &g, SEL.gamma_multiply(0.7));
            }
        }
        shapes.append(&mut top);
        // A dashed frame round each selected part.
        if offset.is_none() && !self.sel.parts.is_empty() {
            let all = trace_core::select::all_part_bounds(&scene.board);
            for &i in &self.sel.parts {
                if let Some(b) = all.get(i).copied().flatten() {
                    let r = Rect::from_two_pos(
                        view.to_screen(b[0] as f32, b[1] as f32),
                        view.to_screen(b[2] as f32, b[3] as f32),
                    )
                    .expand(3.0);
                    let c = [
                        r.left_top(),
                        r.right_top(),
                        r.right_bottom(),
                        r.left_bottom(),
                        r.left_top(),
                    ];
                    shapes.extend(Shape::dashed_line(&c, Stroke::new(1.0f32, SEL), 4.0, 3.0));
                }
            }
        }
    }

    /// The box being dragged out: blue picks what is wholly inside (dragged
    /// to the right), green what it touches (dragged to the left).
    pub fn draw_box(&self, shapes: &mut Vec<Shape>, view: &View, to: [f32; 2]) {
        let Some(a) = self.boxing else { return };
        let touching = to[0] < a[0];
        let c = if touching {
            Color32::from_rgb(110, 220, 120)
        } else {
            Color32::from_rgb(90, 160, 255)
        };
        let r = Rect::from_two_pos(view.to_screen(a[0], a[1]), view.to_screen(to[0], to[1]));
        shapes.push(Shape::rect_filled(r, 0.0, c.gamma_multiply(0.12)));
        let pts = [
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
            r.left_top(),
        ];
        shapes.extend(Shape::dashed_line(&pts, Stroke::new(1.0f32, c), 5.0, 3.0));
    }

    /// Text or a dimension not yet placed, drawn where it would go.
    pub fn draw_preview(shapes: &mut Vec<Shape>, view: &View, tracks: &[Track]) {
        let c = Color32::from_rgb(255, 220, 120);
        for t in tracks {
            draw(shapes, view, &seg(t), c);
        }
    }

    /// Mark for a dimension point placed so far.
    pub fn draw_dim_points(&self, shapes: &mut Vec<Shape>, view: &View) {
        for p in &self.dim {
            let c: Pos2 = view.to_screen(p[0] as f32, p[1] as f32);
            shapes.push(Shape::circle_stroke(
                c,
                5.0,
                Stroke::new(1.5f32, Color32::from_rgb(255, 220, 120)),
            ));
        }
    }

    fn layer_picker(&mut self, ui: &mut egui::Ui, dim: bool) {
        let id = if dim { "dim_layer" } else { "text_layer" };
        let on = if dim {
            &mut self.dim_on
        } else {
            &mut self.text_on
        };
        egui::ComboBox::from_id_salt(id)
            .selected_text(on.label())
            .show_ui(ui, |ui| {
                for p in Place::ALL {
                    ui.selectable_value(on, p, p.label());
                }
            });
        if *on == Place::Mechanical {
            ui.add(
                egui::DragValue::new(&mut self.mech)
                    .range(1..=32)
                    .prefix("Mech "),
            );
        }
    }

    fn sizes(&mut self, ui: &mut egui::Ui) {
        ui.label("Height");
        ui.add(
            egui::DragValue::new(&mut self.height)
                .speed(1.0)
                .range(5.0..=2000.0)
                .suffix(" mil"),
        );
        ui.label("Stroke");
        ui.add(
            egui::DragValue::new(&mut self.width)
                .speed(0.2)
                .range(1.0..=200.0)
                .suffix(" mil"),
        );
    }

    /// Options of the Text tool, in the tool bar or, `narrow`, in a panel.
    pub fn text_bar(&mut self, ui: &mut egui::Ui, narrow: bool) {
        ui.label("Text");
        ui.add(
            egui::TextEdit::multiline(&mut self.text)
                .desired_rows(1)
                .desired_width(160.0),
        );
        if narrow {
            ui.end_row();
        }
        self.layer_picker(ui, false);
        if narrow {
            ui.end_row();
        }
        self.sizes(ui);
        if narrow {
            ui.end_row();
        }
        ui.label("Angle");
        egui::ComboBox::from_id_salt("text_rot")
            .selected_text(format!("{}°", self.rotation))
            .width(60.0)
            .show_ui(ui, |ui| {
                for a in [0.0, 90.0, 180.0, 270.0] {
                    ui.selectable_value(&mut self.rotation, a, format!("{a}°"));
                }
            });
        ui.label(RichText::new("Click to place, Space turns it. Esc ends.").weak());
    }

    /// Options of the Dimension tool, in the tool bar.
    pub fn dim_bar(&mut self, ui: &mut egui::Ui, narrow: bool) {
        let name = |k: Option<Gauge>| k.map_or("Point to point", Gauge::label);
        let was = self.dim_kind;
        egui::ComboBox::from_id_salt("dim_kind")
            .selected_text(name(was))
            .width(130.0)
            .show_ui(ui, |ui| {
                for k in DIM_KINDS {
                    ui.selectable_value(&mut self.dim_kind, k, name(k));
                }
            });
        if self.dim_kind != was {
            self.dim.clear();
        }
        if narrow {
            ui.end_row();
        }
        self.layer_picker(ui, true);
        if narrow {
            ui.end_row();
        }
        self.sizes(ui);
        if narrow {
            ui.end_row();
        }
        egui::ComboBox::from_id_salt("dim_units")
            .selected_text(self.units.label())
            .width(50.0)
            .show_ui(ui, |ui| {
                for u in Units::ALL {
                    ui.selectable_value(&mut self.units, u, u.label());
                }
            });
        let hint = match (self.dim_kind, self.dim.len()) {
            (Some(Gauge::Radius | Gauge::Diameter), 0) => {
                "Click a circle, an arc, a round pad or a via; or a centre."
            }
            (Some(Gauge::Radius | Gauge::Diameter), 1) => "Click a point on the circle.",
            (Some(Gauge::Radius | Gauge::Diameter), _) => "Click where the words go.",
            (Some(Gauge::Angle), 0) => "Click the corner.",
            (Some(Gauge::Angle), 1) => "Click a point on one arm.",
            (Some(Gauge::Angle), 2) => "Click a point on the other arm.",
            (Some(Gauge::Angle), _) => "Move to set the arc, on the side to measure, then click.",
            (_, 0) => "Click the first point (snaps to pads, vias and track ends).",
            (_, 1) => "Click the second point.",
            _ => "Move to set where the line sits, then click.",
        };
        ui.label(RichText::new(hint).weak());
    }
}
