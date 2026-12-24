//! Finding one's way on the board: a small map of all of it in the corner
//! while zoomed in, and views that glide to a new place instead of jumping.

use crate::canvas::View;
use crate::scene::{Geom, Scene, Slot};
use eframe::egui::{self, pos2, vec2, Color32, Pos2, Rect, Shape, Stroke};

/// A view on its way to another place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glide {
    from: Spot,
    to: Spot,
    start: f64,
    time: f64,
}

/// The middle of the view, in board mil, and its scale.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    at: [f32; 2],
    scale: f32,
}

fn spot(v: &View) -> Spot {
    Spot {
        at: v.to_board(v.rect.center()),
        scale: v.scale,
    }
}

impl Glide {
    /// From one view to another; `None` when they are the same.
    pub fn new(from: &View, to: &View, now: f64) -> Option<Glide> {
        let (from, w) = (spot(from), from.rect.width());
        let to = spot(to);
        let ok = from.scale > 0.0 && to.scale > 0.0 && w > 0.0;
        let far = (to.at[0] - from.at[0]).hypot(to.at[1] - from.at[1]);
        let zoom = (to.scale / from.scale).ln().abs();
        if !ok || (far * to.scale < 1.0 && zoom < 1e-3) {
            return None;
        }
        // Longer for a longer way, within reason.
        let ways = (far * from.scale.min(to.scale) / w) + zoom * 0.5;
        Some(Glide {
            from,
            to,
            start: now,
            time: (0.16 + 0.12 * ways as f64).min(0.42),
        })
    }

    /// Moves `view` to where it is at `now`; true once it has arrived.
    pub fn step(&self, view: &mut View, now: f64) -> bool {
        let t = ((now - self.start) / self.time).clamp(0.0, 1.0) as f32;
        let e = t * t * (3.0 - 2.0 * t);
        let (a, b) = (self.from, self.to);
        let scale = a.scale * (b.scale / a.scale).powf(e);
        // Zooming about one point: the middle moves with 1/scale. With
        // little zoom it moves evenly.
        let k = if (b.scale / a.scale).ln().abs() > 0.05 {
            (1.0 / a.scale - 1.0 / scale) / (1.0 / a.scale - 1.0 / b.scale)
        } else {
            e
        };
        let at = [0, 1].map(|i| a.at[i] + (b.at[i] - a.at[i]) * k);
        let done = t >= 1.0;
        if done {
            view.center_on(b.at, b.scale);
        } else {
            view.center_on(at, scale);
        }
        done
    }
}

/// The parts' boxes on the map, for one state of the board.
#[derive(Default)]
pub struct MapView {
    stamp: u64,
    parts: Vec<([f32; 4], bool)>,
}

impl MapView {
    fn keep(&mut self, scene: &Scene) {
        if self.stamp == scene.stamp {
            return;
        }
        self.stamp = scene.stamp;
        let n = scene.board.components.len();
        let mut boxes: Vec<Option<[f32; 4]>> = vec![None; n];
        for p in &scene.prims {
            let Some(b) = (p.component).and_then(|c| boxes.get_mut(c as usize)) else {
                continue;
            };
            if !matches!(p.slot, Slot::Copper(_) | Slot::Vias) {
                continue;
            }
            let q = p.geom.bbox();
            let b = b.get_or_insert(q);
            *b = [
                b[0].min(q[0]),
                b[1].min(q[1]),
                b[2].max(q[2]),
                b[3].max(q[3]),
            ];
        }
        self.parts = (boxes.into_iter().zip(&scene.board.components))
            .filter_map(|(b, c)| Some((b?, c.side == trace_core::Side::Bottom)))
            .collect();
        // Large ones first: what lies within them stays in sight.
        let size = |b: &[f32; 4]| (b[2] - b[0]) * (b[3] - b[1]);
        self.parts.sort_by(|a, b| size(&b.0).total_cmp(&size(&a.0)));
    }

    /// The map in the corner of `area`, while a good part of the board is
    /// out of sight. A click or a drag on it gives the place to look at.
    pub fn show(
        &mut self,
        ui: &egui::Ui,
        shapes: &mut Vec<Shape>,
        area: Rect,
        view: &View,
        scene: &Scene,
        net: Option<u32>,
    ) -> Option<[f32; 2]> {
        let b = scene.bounds;
        let (w, h) = (b[2] - b[0], b[3] - b[1]);
        let v = view.visible();
        let seen = |i: usize| (v[i + 2].min(b[i + 2]) - v[i].max(b[i])).max(0.0);
        if w <= 0.0 || h <= 0.0 || area.width() < 420.0 || area.height() < 320.0 {
            return None;
        }
        if seen(0) * seen(1) > 0.45 * w * h {
            return None;
        }
        self.keep(scene);
        let k = (170.0 / w).min(130.0 / h);
        let size = vec2(w * k, h * k);
        let frame = Rect::from_min_size(
            area.right_bottom() - size - vec2(22.0, 22.0),
            size + vec2(12.0, 12.0),
        );
        let inner = frame.shrink(6.0);
        let x = |x: f32| {
            let x = (x - b[0]) * k;
            inner.left() + if view.flip { size.x - x } else { x }
        };
        let at = |p: [f32; 2]| pos2(x(p[0]), inner.bottom() - (p[1] - b[1]) * k);
        let rect = |b: [f32; 4]| Rect::from_two_pos(at([b[0], b[1]]), at([b[2], b[3]]));

        let resp = ui.interact(
            frame,
            egui::Id::new("board_map"),
            egui::Sense::click_and_drag(),
        );
        shapes.extend([
            Shape::rect_filled(frame, 6.0, Color32::from_rgba_unmultiplied(20, 23, 28, 235)),
            Shape::rect_stroke(frame, 6.0, Stroke::new(1.0_f32, Color32::from_gray(80))),
        ]);
        let mut body = egui::Mesh::default();
        for v in &scene.body_verts {
            body.colored_vertex(at(*v), Color32::from_rgb(46, 52, 60));
        }
        body.indices.extend_from_slice(&scene.body_tris);
        shapes.push(Shape::mesh(body));
        for (b, bottom) in &self.parts {
            // The side looked at stands out.
            let c = if *bottom == view.flip { 165 } else { 90 };
            let (r, c) = (rect(*b), Color32::from_gray(c));
            let large = r.area() > 0.04 * inner.area();
            let fill = c.gamma_multiply(if large { 0.15 } else { 0.8 });
            shapes.push(Shape::rect_filled(r, 0.0, fill));
            if large {
                let edge = Stroke::new(1.0_f32, c.gamma_multiply(0.6));
                shapes.push(Shape::rect_stroke(r, 0.0, edge));
            }
        }
        if let Some(net) = net {
            let c = Color32::from_rgb(255, 224, 90);
            for &i in scene.by_net.get(&net).into_iter().flatten() {
                let p = &scene.prims[i];
                match &p.geom {
                    Geom::Seg { x1, y1, x2, y2, .. } => {
                        let ends = [at([*x1, *y1]), at([*x2, *y2])];
                        shapes.push(Shape::line_segment(ends, Stroke::new(1.5_f32, c)))
                    }
                    g => {
                        let r = rect(g.bbox());
                        // Not the pours: they would hide the board.
                        if r.width().max(r.height()) < 12.0 {
                            shapes.push(Shape::rect_filled(r.expand(0.5), 0.0, c));
                        }
                    }
                }
            }
        }
        // Where the view is, never too small to see.
        let mut here = rect(v).intersect(frame);
        here = Rect::from_center_size(here.center(), here.size().max(vec2(7.0, 7.0)));
        let on = resp.hovered() || resp.dragged();
        let c = if on {
            Color32::WHITE
        } else {
            crate::studio::ACCENT
        };
        shapes.push(Shape::rect_filled(here, 1.0, c.gamma_multiply(0.18)));
        shapes.push(Shape::rect_stroke(here, 1.0, Stroke::new(1.5_f32, c)));

        let go = resp.clicked() || resp.dragged();
        let p: Pos2 = (resp.interact_pointer_pos()).filter(|_| go)?;
        let x = (p.x - inner.left()) / k;
        let x = b[0] + if view.flip { w - x } else { x };
        let y = b[1] + (inner.bottom() - p.y) / k;
        Some([x.clamp(b[0], b[2]), y.clamp(b[1], b[3])])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glide_ends_where_it_should_and_zooms_about_one_point() {
        let mut a = View::default();
        a.center_on([100.0, 200.0], 0.2);
        let mut b = a;
        b.center_on([900.0, -300.0], 4.0);
        let g = Glide::new(&a, &b, 10.0).unwrap();
        let mut v = a;
        assert!(!g.step(&mut v, 10.0));
        assert_eq!(v.to_board(v.rect.center()), a.to_board(a.rect.center()));
        // One place on the screen shows the same board point all the way.
        let k = 0.2 / 4.0;
        let still = [0, 1].map(|i| {
            let (p, q) = ([100.0, 200.0][i], [900.0, -300.0][i]);
            (q - p * k) / (1.0 - k)
        });
        let first = a.to_screen(still[0], still[1]);
        for t in [0.05, 0.1, 0.2] {
            g.step(&mut v, 10.0 + t);
            let now = v.to_screen(still[0], still[1]);
            assert!((now - first).length() < 0.5, "{now:?} {first:?}");
        }
        assert!(g.step(&mut v, 11.0));
        assert!((v.tx - b.tx).abs() < 0.01 && v.scale == b.scale);
        assert!(Glide::new(&b, &b, 0.0).is_none());
    }
}
