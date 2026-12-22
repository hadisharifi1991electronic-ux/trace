//! The Line tool: lines, rectangles, circles and arcs on the overlay,
//! mechanical, mask and keep-out layers.

use crate::scene::Slot;
use eframe::egui::{self, RichText};
use trace_core::dxf::{self, Item};
use trace_core::edit::Edit;
use trace_core::{Board, LayerRef};

type P = [f64; 2];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Line,
    Rectangle,
    Circle,
    Arc,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Line, Kind::Rectangle, Kind::Circle, Kind::Arc];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Line => "Line",
            Kind::Rectangle => "Rectangle",
            Kind::Circle => "Circle",
            Kind::Arc => "Arc",
        }
    }

    fn hint(self, begun: usize) -> &'static str {
        match (self, begun) {
            (Kind::Line, 0) => "Click where the line starts.",
            (Kind::Line, _) => "Click each corner; click the last one again, or Esc, to end.",
            (Kind::Rectangle, 0) => "Click one corner.",
            (Kind::Rectangle, _) => "Click the opposite corner.",
            (_, 0) => "Click the centre.",
            (Kind::Arc, 1) => "Click where the arc starts.",
            (Kind::Arc, _) => "Click where it ends (counter-clockwise).",
            (Kind::Circle, _) => "Click a point on the circle.",
        }
    }
}

pub struct LineTool {
    pub kind: Kind,
    pub layer: LayerRef,
    pub width: f64,
    /// Keep lines to 45° steps.
    pub snap45: bool,
    /// Points clicked so far.
    pub pts: Vec<P>,
}

impl Default for LineTool {
    fn default() -> Self {
        LineTool {
            kind: Kind::Line,
            layer: LayerRef::TopSilk,
            width: 6.0,
            snap45: true,
            pts: Vec::new(),
        }
    }
}

/// The layers a drawn line can go on.
pub fn layers() -> Vec<LayerRef> {
    let mut v = vec![
        LayerRef::TopSilk,
        LayerRef::BottomSilk,
        LayerRef::Other(37),
        LayerRef::Other(38),
        LayerRef::Keepout,
    ];
    v.extend((1..=16).map(LayerRef::Mechanical));
    v
}

pub fn layer_label(l: &LayerRef) -> String {
    match l {
        LayerRef::TopSilk => "Top Overlay".into(),
        LayerRef::BottomSilk => "Bottom Overlay".into(),
        LayerRef::Other(37) => "Top Solder Mask".into(),
        LayerRef::Other(38) => "Bottom Solder Mask".into(),
        LayerRef::Keepout => "Keep-Out Layer".into(),
        LayerRef::Mechanical(n) => format!("Mechanical {n}"),
        l => format!("{l:?}"),
    }
}

/// The layer-list entry `l` is shown under.
pub fn slot_of(l: &LayerRef) -> Slot {
    match l {
        LayerRef::TopSilk => Slot::TopSilk,
        LayerRef::BottomSilk => Slot::BottomSilk,
        LayerRef::Other(37) => Slot::TopMask,
        LayerRef::Other(38) => Slot::BottomMask,
        LayerRef::Mechanical(_) => Slot::Mechanical,
        l if l.keepout().is_some() => Slot::Keepout,
        _ => Slot::Other,
    }
}

pub fn layer_box(ui: &mut egui::Ui, id: &str, layer: &mut LayerRef) {
    egui::ComboBox::from_id_salt(id)
        .width(130.0)
        .selected_text(layer_label(layer))
        .show_ui(ui, |ui| {
            for l in layers() {
                let name = layer_label(&l);
                ui.selectable_value(layer, l, name);
            }
        });
}

fn far(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn turn(c: P, p: P) -> f64 {
    let d = (p[1] - c[1]).atan2(p[0] - c[0]).to_degrees();
    d.rem_euclid(360.0)
}

impl LineTool {
    /// Where a line from `a` toward `p` ends, on a 45° step if asked.
    fn aim(&self, a: P, p: P) -> P {
        if !self.snap45 {
            return p;
        }
        let (dx, dy) = (p[0] - a[0], p[1] - a[1]);
        if dx.abs() > 2.414 * dy.abs() {
            [p[0], a[1]]
        } else if dy.abs() > 2.414 * dx.abs() {
            [a[0], p[1]]
        } else {
            // On the grid still when the longer way is.
            let d = dx.abs().max(dy.abs());
            [a[0] + d * dx.signum(), a[1] + d * dy.signum()]
        }
    }

    /// What there would be with the next click at `p`.
    pub fn shown(&self, p: P) -> Vec<Item> {
        let q = &self.pts;
        let out = match (self.kind, q.as_slice()) {
            (_, []) => Vec::new(),
            (Kind::Line, [.., a]) => vec![Item::Line(*a, self.aim(*a, p))],
            (Kind::Rectangle, [a, ..]) => {
                let c = [*a, [p[0], a[1]], p, [a[0], p[1]]];
                (0..4).map(|i| Item::Line(c[i], c[(i + 1) % 4])).collect()
            }
            (Kind::Circle, [c, ..]) => vec![Item::Arc(*c, far(*c, p), 0.0, 360.0)],
            (Kind::Arc, [c]) => vec![Item::Line(*c, p)],
            (Kind::Arc, [c, s, ..]) => {
                let (from, mut to) = (turn(*c, *s), turn(*c, p));
                if to <= from {
                    to += 360.0;
                }
                vec![Item::Arc(*c, far(*c, *s), from, to)]
            }
        };
        (out.into_iter())
            .filter(|i| match i {
                Item::Line(a, b) => far(*a, *b) > 1e-6,
                Item::Arc(_, r, ..) => *r > 1e-6,
            })
            .collect()
    }

    /// A click at `p`: the edits it makes, once there is something to draw.
    pub fn click(&mut self, board: &Board, p: P) -> Option<(String, Vec<Edit>)> {
        let items = self.shown(p);
        let last = match (self.kind, self.pts.len()) {
            (_, 0) | (Kind::Arc, 1) => {
                if self.pts.first() != Some(&p) {
                    self.pts.push(p);
                }
                return None;
            }
            _ if items.is_empty() => {
                self.pts.clear();
                return None;
            }
            (Kind::Line, _) => match items[0] {
                Item::Line(_, b) => Some(b),
                _ => None,
            },
            _ => None,
        };
        self.pts.clear();
        self.pts.extend(last);
        let what = format!(
            "Drew a {} on {}",
            self.kind.label().to_lowercase(),
            layer_label(&self.layer)
        );
        Some((what, dxf::drawn(board, &items, &self.layer, self.width)))
    }

    /// The tool's options.
    pub fn bar(&mut self, ui: &mut egui::Ui, narrow: bool) {
        for k in Kind::ALL {
            if ui.selectable_label(self.kind == k, k.label()).clicked() {
                self.kind = k;
                self.pts.clear();
            }
        }
        if narrow {
            ui.end_row();
        }
        ui.label("Layer");
        layer_box(ui, "line_layer", &mut self.layer);
        if narrow {
            ui.end_row();
        }
        ui.label("Width");
        ui.add(
            egui::DragValue::new(&mut self.width)
                .speed(0.1)
                .range(0.1..=1000.0)
                .suffix(" mil"),
        );
        if self.kind == Kind::Line {
            ui.checkbox(&mut self.snap45, "45°");
        }
        if narrow {
            ui.end_row();
        }
        ui.label(RichText::new(self.kind.hint(self.pts.len())).weak());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_draw_lines_boxes_circles_and_arcs() {
        let b = Board::default();
        let mut t = LineTool::default();
        assert!(t.click(&b, [0.0, 0.0]).is_none());
        // Nearly level comes out level, and the chain goes on from there.
        let (_, e) = t.click(&b, [100.0, 3.0]).unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(t.pts, [[100.0, 0.0]]);
        // The same spot again ends it.
        assert!(t.click(&b, [100.0, 0.0]).is_none());
        assert!(t.pts.is_empty());
        t.kind = Kind::Rectangle;
        t.click(&b, [0.0, 0.0]);
        assert_eq!(t.click(&b, [50.0, 20.0]).unwrap().1.len(), 4);
        t.kind = Kind::Arc;
        for p in [[0.0, 0.0], [10.0, 0.0]] {
            assert!(t.click(&b, p).is_none());
        }
        assert_eq!(
            t.shown([0.0, -5.0]),
            [Item::Arc([0.0, 0.0], 10.0, 0.0, 270.0)]
        );
        t.pts.clear();
        t.kind = Kind::Circle;
        t.click(&b, [1.0, 1.0]);
        assert_eq!(
            t.shown([4.0, 5.0]),
            [Item::Arc([1.0, 1.0], 5.0, 0.0, 360.0)]
        );
    }
}
