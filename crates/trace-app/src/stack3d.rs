//! The stack-up in the 3D view: each layer's colour at the board's edge,
//! layers drawn too thick or apart, and the list beside the board that
//! names every one with its material and thickness.

use super::{Stack, View3d, COPPER, CORE, EDGE, POLYIMIDE, PREPREG};
use crate::scene::Scene;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke};
use trace_core::{LayerKind, StackLayer};

/// The board's outline and (bottom, top), mm, where it is of one thickness.
pub type Rim = (Vec<[f32; 2]>, [f32; 2]);

/// A bond film between laminates.
const FILM: [u8; 3] = [140, 104, 56];

/// A layer's colour by what it is made of. Two alike in a row differ a
/// little, so the joint shows.
pub fn tints(rows: &[&StackLayer]) -> Vec<[u8; 3]> {
    let mut last = None;
    let mut other = 0;
    (rows.iter())
        .map(|l| {
            if l.kind == LayerKind::Copper {
                return COPPER;
            }
            let name = format!("{} {}", l.name, l.material.as_deref().unwrap_or(""));
            let name = name.to_ascii_lowercase();
            let has = |w: &[&str]| w.iter().any(|w| name.contains(w));
            let c = if has(&["polyimide", "coverlay", "kapton"]) {
                POLYIMIDE
            } else if has(&["bond", "film", "adhes", "ro4450", "2929"]) {
                FILM
            } else if has(&["core", "ro4350", "ro4003", "ro3003", "duroid"]) {
                CORE
            } else if has(&["prepreg", "pp"]) {
                PREPREG
            } else {
                other += 1;
                [PREPREG, CORE][other % 2]
            };
            if l.thickness.mm() <= 0.0 {
                return c;
            }
            let out = if last == Some(c) {
                super::shade(c, 0.86)
            } else {
                c
            };
            last = Some(out);
            out
        })
        .collect()
}

impl Stack {
    /// Draws the layers `tall` times too thick and `gap` mm apart. Copper
    /// stays on the laminate under it, the lowest on the one over it.
    pub(super) fn spread(&mut self, tall: f32, gap: f32) {
        if self.rows.is_empty() || (tall <= 1.0 && gap <= 0.0) {
            return;
        }
        let lowest = self.rows.iter().rposition(|r| r.1);
        let (mut z, mut held) = (0.0f32, true);
        for (i, (q, cu)) in self.rows.iter_mut().enumerate() {
            let t = (q[1] - q[0]) * tall.max(1.0);
            if t > 0.0 {
                if !held && lowest != Some(i) {
                    z -= gap;
                }
                held = *cu;
            }
            *q = [z - t, z];
            z -= t;
        }
        self.half = -z / 2.0;
        for (q, _) in &mut self.rows {
            *q = q.map(|v| v + self.half);
        }
        let cu = self.rows.iter().filter(|r| r.1).map(|r| r.0);
        for (to, q) in self.cu.iter_mut().zip(cu) {
            *to = q;
        }
        self.diel = (self.rows.iter().zip(&self.tint))
            .filter(|(r, _)| !r.1 && r.0[1] > r.0[0])
            .map(|(r, c)| (r.0, *c))
            .collect();
        let n = self.cu.len();
        self.lam = [
            if n > 1 { self.cu[n - 1][1] } else { -self.half },
            self.cu[0][0],
        ];
    }

    /// The true height of one drawn, mm.
    pub(super) fn real(&self, z: f32) -> f32 {
        let (Some(top), Some(low)) = (self.flat.first(), self.flat.last()) else {
            return z;
        };
        if z >= self.half {
            return top[1] + z - self.half;
        }
        if z <= -self.half {
            return low[0] + z + self.half;
        }
        for ((q, _), f) in self.rows.iter().zip(&self.flat) {
            if z >= q[0] {
                // (Between two layers drawn apart: the lower one's face.)
                let k = (z - q[0]) / (q[1] - q[0]).max(1e-9);
                return f[0] + (f[1] - f[0]) * k.min(1.0);
            }
        }
        low[0]
    }

    /// The edge of the board between two heights, layer by layer: (bottom,
    /// top) and colour. Resin fills the inner copper layers, unless the
    /// copper is to be told.
    pub(super) fn bands(&self, z: [f32; 2], copper: bool) -> Vec<([f32; 2], [u8; 3])> {
        let mut out: Vec<([f32; 2], [u8; 3])> = Vec::new();
        let mut top = z[1];
        for ((q, cu), c) in self.rows.iter().zip(&self.tint) {
            let lo = q[0].max(z[0]);
            if q[1].min(top) - lo < 1e-6 {
                continue;
            }
            let c = if *cu && !copper { PREPREG } else { *c };
            out.push(([lo, top], c));
            top = lo;
        }
        if top - z[0] > 1e-6 {
            out.push(([z[0], top], EDGE));
        }
        out
    }
}

/// A thickness as fabs write it: copper in um, the rest in mm, or mil.
fn thick(l: &StackLayer, mm: bool) -> String {
    let t = l.thickness.mm();
    if t <= 0.0 {
        "thickness not set".into()
    } else if !mm {
        format!("{:.2} mil", l.thickness.mil())
    } else if t < 0.1 {
        format!("{:.0} \u{b5}m", t * 1000.0)
    } else {
        format!("{t:.3} mm")
    }
}

/// Heights for labels `step` apart in order, each as near its own as can
/// be, between two limits.
fn part(want: &[f32], step: f32, lo: f32, hi: f32) -> Vec<f32> {
    let n = want.len() as f32;
    let mean = want.iter().sum::<f32>() / n.max(1.0);
    let mut y = Vec::with_capacity(want.len());
    let mut next = mean - step * (n - 1.0) / 2.0;
    // A block about the middle: the leaders fan out evenly.
    next = next.min(hi - step * (n - 1.0)).max(lo);
    for _ in want {
        y.push(next);
        next += step;
    }
    y
}

impl View3d {
    /// Where the layers show best: the rightmost point in sight of the
    /// board's edge, where it is thickest.
    fn rim_point(&self, rect: Rect, right: f32) -> Option<[f32; 2]> {
        let eye = self.camera.eye();
        let mut rims: Vec<&Rim> = self.rims.iter().collect();
        rims.sort_by(|a, b| (b.1[1] - b.1[0]).total_cmp(&(a.1[1] - a.1[0])));
        for (ring, z) in rims {
            let n = ring.len();
            let edges = || (0..n).map(|i| (ring[i], ring[(i + 1) % n]));
            let area: f32 = edges().map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum();
            let round: f32 = edges().map(|(a, b)| (b[0] - a[0]).hypot(b[1] - a[1])).sum();
            let mut best: Option<(f32, [f32; 2])> = None;
            let mut see = |p: [f32; 2]| {
                let on = |z: f32| self.camera.project(rect, [p[0], p[1], z]);
                if let (Some(lo), Some(hi)) = (on(z[0]), on(z[1])) {
                    let mid = lo + (hi - lo) / 2.0;
                    if mid.x < right && rect.contains(mid) && best.is_none_or(|b| mid.x > b.0) {
                        best = Some((mid.x, p));
                    }
                }
            };
            // Along the cut face, when it looks at the eye.
            if self.options.section && self.cut_away(eye) {
                let (k, pos) = (self.section.axis, self.section.pos);
                let mut at: Vec<f32> = edges()
                    .filter(|(a, b)| (a[k] < pos) != (b[k] < pos))
                    .map(|(a, b)| a[1 - k] + (b[1 - k] - a[1 - k]) * (pos - a[k]) / (b[k] - a[k]))
                    .collect();
                at.sort_by(f32::total_cmp);
                for q in at.chunks_exact(2) {
                    for m in 0..=100 {
                        let o = q[0] + (q[1] - q[0]) * m as f32 / 100.0;
                        see(if k == 0 { [pos, o] } else { [o, pos] });
                    }
                }
            }
            for (a, b) in edges() {
                let d = [b[0] - a[0], b[1] - a[1]];
                let l = d[0].hypot(d[1]);
                // The face that looks at the eye.
                let to = [eye[0] - a[0], eye[1] - a[1]];
                if (d[1] * to[0] - d[0] * to[1]) * area.signum() <= 0.0 {
                    continue;
                }
                let m = ((l / round * 400.0).ceil() as usize).max(1);
                for k in 0..=m {
                    let t = k as f32 / m as f32;
                    let p = [a[0] + d[0] * t, a[1] + d[1] * t];
                    if !self.cut_away([p[0], p[1], 0.0]) {
                        see(p);
                    }
                }
            }
            if let Some((_, p)) = best {
                return Some(p);
            }
        }
        None
    }

    /// The list of layers beside the board, each tied to its place.
    pub(super) fn name_layers(&self, scene: &Scene, painter: &egui::Painter, rect: Rect, mm: bool) {
        if !self.options.layers || self.options.fold > 0 {
            return;
        }
        let body = trace_core::flex::body_layers(&scene.board);
        let n = scene.copper_count.max(1) as usize;
        let st = super::stack(&scene.board, n, self.options);
        if body.is_empty() || st.rows.len() != body.len() {
            return;
        }
        let rows: Vec<usize> = (0..body.len())
            .filter(|&i| body[i].kind == LayerKind::Copper || body[i].thickness.mm() > 0.0)
            .collect();
        let step = ((rect.height() - 190.0) / rows.len() as f32).clamp(11.0, 21.0);
        let font = egui::FontId::proportional((step * 0.68).clamp(9.0, 14.0));
        let lay = |s: String, c| painter.layout_no_wrap(s, font.clone(), c);
        let quiet = Color32::from_gray(190);
        let text: Vec<_> = (rows.iter())
            .map(|&i| {
                let l = body[i];
                let what = match (&l.material, l.kind) {
                    (_, LayerKind::Copper) => String::new(),
                    (Some(m), _) if !m.is_empty() => match l.dielectric_constant {
                        Some(e) => format!("{m}, \u{3b5}r {e:.2}"),
                        None => m.clone(),
                    },
                    _ => (l.dielectric_constant)
                        .map_or(String::new(), |e| format!("\u{3b5}r {e:.2}")),
                };
                [
                    lay(l.name.clone(), Color32::WHITE),
                    lay(what, quiet),
                    lay(thick(l, mm), Color32::WHITE),
                ]
            })
            .collect();
        let wide = |k: usize| text.iter().map(|t| t[k].size().x).fold(0.0, f32::max);
        let (a, b, c) = (wide(0), wide(1), wide(2));
        let total: f64 = body.iter().map(|l| l.thickness.mm()).sum();
        let mut head = if mm {
            format!("Stackup: {n} copper layers, {total:.3} mm")
        } else {
            format!("Stackup: {n} copper layers, {:.1} mil", total / 0.0254)
        };
        if self.options.tall > 1 {
            head += &format!(", drawn x{}", self.options.tall);
        }
        let head = lay(head, Color32::WHITE);
        let width = (26.0 + a + 14.0 + b + 14.0 + c + 10.0).max(head.size().x + 20.0);
        let left = rect.right() - width - 12.0;
        let Some(p) = self.rim_point(rect, left - 40.0) else {
            return;
        };
        let at: Vec<Pos2> = (rows.iter())
            .filter_map(|&i| {
                let q = st.rows[i].0;
                (self.camera).project(rect, [p[0], p[1], (q[0] + q[1]) / 2.0])
            })
            .collect();
        if at.len() != rows.len() {
            return;
        }
        let want: Vec<f32> = at.iter().map(|p| p.y).collect();
        // (Under the cube that shows the way the board is turned.)
        let ys = part(&want, step, rect.top() + 160.0, rect.bottom() - 20.0);
        let (first, last) = (ys[0], ys[ys.len() - 1]);
        let panel = Rect::from_min_max(
            egui::pos2(left, first - step * 1.7),
            egui::pos2(left + width, last + step * 0.7),
        );
        painter.rect_filled(panel, 5.0, Color32::from_rgba_unmultiplied(28, 32, 40, 235));
        painter.galley(panel.min + egui::vec2(10.0, 4.0), head, Color32::WHITE);
        for (((&i, y), from), [name, what, t]) in rows.iter().zip(&ys).zip(&at).zip(text) {
            let k = st.tint[i];
            let c = Color32::from_rgb(k[0], k[1], k[2]);
            let to = egui::pos2(left + 8.0, *y);
            let bend = egui::pos2(left - 14.0, *y);
            for (w, c) in [(3.0_f32, Color32::from_black_alpha(130)), (1.4, c)] {
                painter.line_segment([*from, bend], Stroke::new(w, c));
                painter.line_segment([bend, to], Stroke::new(w, c));
            }
            painter.circle(*from, 2.5, c, Stroke::new(1.0_f32, Color32::BLACK));
            painter.rect_filled(
                Rect::from_center_size(to + egui::vec2(6.0, 0.0), egui::vec2(12.0, step * 0.6)),
                2.0,
                c,
            );
            let row = |x: f32, g: &egui::Galley| egui::pos2(left + x, *y - g.size().y / 2.0);
            painter.galley(row(26.0, &name), name, Color32::WHITE);
            painter.galley(row(40.0 + a, &what), what, quiet);
            let end = width - 10.0 - t.size().x;
            painter.galley(row(end, &t), t, Color32::WHITE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{build, stack, Options};
    use crate::scene::Scene;

    fn array() -> Scene {
        let a = trace_core::proxarray::ProxArray {
            cut: 8.0,
            ..Default::default()
        };
        Scene::from_board("a.tracepcb".into(), a.board().unwrap())
    }

    #[test]
    fn layers_drawn_apart_keep_their_order_and_true_heights() {
        let s = array();
        let flat = stack(&s.board, 3, Options::default());
        let opt = Options {
            tall: 4,
            gap: 20,
            ..Options::default()
        };
        let st = stack(&s.board, 3, opt);
        // Top down, none over another, each four times as thick.
        for w in st.rows.windows(2) {
            assert!(w[1].0[1] <= w[0].0[0] + 1e-5);
        }
        for (a, b) in st.rows.iter().zip(&flat.rows) {
            let t = |q: [f32; 2]| q[1] - q[0];
            assert!((t(a.0) - 4.0 * t(b.0)).abs() < 1e-4);
            // A height in a layer is told as it is.
            let mid = |q: [f32; 2]| (q[0] + q[1]) / 2.0;
            assert!((st.real(mid(a.0)) - mid(b.0)).abs() < 1e-4);
        }
        assert!((st.real(st.half + 1.0) - flat.half - 1.0).abs() < 1e-4);
        // Copper lies on its laminate, and the board is centred.
        assert!((st.rows[0].0[0] - st.rows[1].0[1]).abs() < 1e-5);
        assert_eq!(st.half, st.rows[0].0[1]);
        assert!((st.half + st.rows[st.rows.len() - 1].0[0]).abs() < 1e-4);
    }

    #[test]
    fn the_edge_shows_every_layer() {
        let s = array();
        let st = stack(&s.board, 3, Options::default());
        let b = st.bands(st.lam, true);
        // No gap and no overlap, from face to face.
        assert_eq!((b[0].0[1], b[b.len() - 1].0[0]), (st.lam[1], st.lam[0]));
        for w in b.windows(2) {
            assert_eq!(w[0].0[0], w[1].0[1]);
            assert_ne!(w[0].1, w[1].1, "two layers alike side by side");
        }
        let m = build(&s, Options::default(), &[]);
        // The board and its lower step.
        assert_eq!(m.rims.len(), 2);
    }
}
