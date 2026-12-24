//! The board cut open along a line: which copper of each layer the line
//! crosses and where, the barrels of vias and holes, and the dielectric
//! between, for drawing the true cross-section under a track or a pair.

use crate::{Board, LayerKind, LayerRef, PadShape, Point};

type P = [f64; 2];

/// What a piece of cut copper is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Track,
    Pad,
    Via,
    Area,
}

/// Copper of one layer where the line runs through it, in mil along it.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    /// Copper layer, 0 the top.
    pub layer: u8,
    pub net: Option<u32>,
    pub what: What,
    pub from: f64,
    pub to: f64,
}

/// A hole the line runs through.
#[derive(Clone, Debug, PartialEq)]
pub struct Barrel {
    pub net: Option<u32>,
    pub from: f64,
    pub to: f64,
    /// First and last copper layer it is plated between.
    pub layers: [u8; 2],
    pub plated: bool,
}

/// One layer of the stack, heights in mil below the top of the stack.
#[derive(Clone, Debug)]
pub struct Slab {
    pub name: String,
    pub kind: LayerKind,
    /// Which copper layer this is.
    pub copper: Option<u8>,
    pub top: f64,
    pub bottom: f64,
    pub er: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Section {
    /// Length of the line, mil.
    pub length: f64,
    pub slabs: Vec<Slab>,
    /// By layer, then along the line; pieces of one net that touch are one.
    pub pieces: Vec<Piece>,
    pub barrels: Vec<Barrel>,
    /// Where the line is over the board.
    pub board: Vec<[f64; 2]>,
}

/// The line from `a`, turned so that it runs along x.
struct Line {
    a: P,
    u: P,
    len: f64,
}

impl Line {
    fn local(&self, p: P) -> P {
        let d = [p[0] - self.a[0], p[1] - self.a[1]];
        [
            d[0] * self.u[0] + d[1] * self.u[1],
            d[1] * self.u[0] - d[0] * self.u[1],
        ]
    }

    /// Where the line is inside the rings (even-odd).
    fn rings<'a>(&self, rings: impl Iterator<Item = &'a [P]>) -> Vec<[f64; 2]> {
        let mut at = Vec::new();
        for r in rings {
            for i in 0..r.len() {
                let (p, q) = (self.local(r[i]), self.local(r[(i + 1) % r.len()]));
                if (p[1] > 0.0) != (q[1] > 0.0) {
                    at.push(p[0] + (q[0] - p[0]) * p[1] / (p[1] - q[1]));
                }
            }
        }
        at.sort_by(f64::total_cmp);
        at.chunks_exact(2)
            .filter_map(|c| self.within(c[0], c[1]))
            .collect()
    }

    fn within(&self, from: f64, to: f64) -> Option<[f64; 2]> {
        let (from, to) = (from.max(0.0), to.min(self.len));
        (to - from > 1e-6).then_some([from, to])
    }

    fn circle(&self, c: P, r: f64) -> Option<[f64; 2]> {
        let [x, y] = self.local(c);
        let h = r * r - y * y;
        (h > 0.0).then(|| [x - h.sqrt(), x + h.sqrt()])
    }

    /// Through a round-ended stroke, which is convex: one piece.
    fn stroke(&self, p: P, q: P, r: f64) -> Option<[f64; 2]> {
        let mut out: Option<[f64; 2]> = None;
        let mut add = |s: Option<[f64; 2]>| {
            if let Some([a, b]) = s {
                let o = out.get_or_insert([a, b]);
                *o = [o[0].min(a), o[1].max(b)];
            }
        };
        add(self.circle(p, r));
        add(self.circle(q, r));
        let (l, m) = (self.local(p), self.local(q));
        let d = [m[0] - l[0], m[1] - l[1]];
        let n = d[0].hypot(d[1]);
        if n > 1e-9 {
            let o = [-d[1] / n * r, d[0] / n * r];
            let ring = [
                [l[0] + o[0], l[1] + o[1]],
                [m[0] + o[0], m[1] + o[1]],
                [m[0] - o[0], m[1] - o[1]],
                [l[0] - o[0], l[1] - o[1]],
            ];
            for i in 0..4 {
                let (p, q) = (ring[i], ring[(i + 1) % 4]);
                if (p[1] > 0.0) != (q[1] > 0.0) {
                    let x = p[0] + (q[0] - p[0]) * p[1] / (p[1] - q[1]);
                    add(Some([x, x]));
                }
            }
        }
        out.and_then(|[a, b]| self.within(a, b))
    }

    /// Through a pad's land.
    fn land(&self, c: P, sx: f64, sy: f64, deg: f64, shape: PadShape) -> Option<[f64; 2]> {
        let (s, co) = deg.to_radians().sin_cos();
        let at = |x: f64, y: f64| [c[0] + x * co - y * s, c[1] + x * s + y * co];
        if shape == PadShape::Round {
            let r = sx.min(sy) / 2.0;
            let (x, y) = (sx / 2.0 - r, sy / 2.0 - r);
            return self.stroke(at(-x, -y), at(x, y), r);
        }
        let (x, y) = (sx / 2.0, sy / 2.0);
        let k = match shape {
            PadShape::Octagon => sx.min(sy) / 4.0,
            _ => 0.0,
        };
        let ring = [
            at(-x + k, -y),
            at(x - k, -y),
            at(x, -y + k),
            at(x, y - k),
            at(x - k, y),
            at(-x + k, y),
            at(-x, y - k),
            at(-x, -y + k),
        ];
        self.rings(std::iter::once(&ring[..])).first().copied()
    }
}

fn mil(p: Point) -> P {
    [p.x.mil(), p.y.mil()]
}

/// Cuts the board open from `a` to `b` (mil).
pub fn section(board: &Board, a: P, b: P) -> Section {
    let len = (b[0] - a[0]).hypot(b[1] - a[1]);
    let mut out = Section {
        length: len,
        ..Default::default()
    };
    let (mut z, mut cu) = (0.0, 0u8);
    for l in &board.stackup.layers {
        if !matches!(
            l.kind,
            LayerKind::Copper | LayerKind::Dielectric | LayerKind::SolderMask
        ) {
            continue;
        }
        let copper = (l.kind == LayerKind::Copper).then(|| {
            cu += 1;
            cu - 1
        });
        let t = l.thickness.mil().max(0.0);
        out.slabs.push(Slab {
            name: l.name.clone(),
            kind: l.kind,
            copper,
            top: z,
            bottom: z + t,
            er: l.dielectric_constant,
        });
        z += t;
    }
    if len < 1e-3 {
        return out;
    }
    let line = Line {
        a,
        u: [(b[0] - a[0]) / len, (b[1] - a[1]) / len],
        len,
    };
    let g = &board.geometry;
    let ring = |r: &[Point]| r.iter().map(|&p| mil(p)).collect::<Vec<P>>();
    let edge: Vec<Vec<P>> = std::iter::once(&g.outline)
        .chain(&g.slots)
        .map(|r| ring(r))
        .collect();
    out.board = if g.outline.len() < 3 {
        vec![[0.0, len]]
    } else {
        line.rings(edge.iter().map(|r| &r[..]))
    };
    let last = cu.max(1) - 1;
    let mut put = |layer: u8, net: Option<u32>, what: What, at: Option<[f64; 2]>| {
        if let Some([from, to]) = at {
            out.pieces.push(Piece {
                layer,
                net,
                what,
                from,
                to,
            });
        }
    };
    for t in &g.tracks {
        if let LayerRef::Copper(l) = t.layer {
            let r = t.width.mil() / 2.0;
            put(
                l,
                t.net,
                What::Track,
                line.stroke(mil(t.start), mil(t.end), r),
            );
        }
    }
    for c in &g.arcs {
        let LayerRef::Copper(l) = c.layer else {
            continue;
        };
        let (o, r) = (mil(c.center), c.radius.mil());
        let sweep = match c.end_deg - c.start_deg {
            s if s <= 0.0 => s + 360.0,
            s => s,
        };
        let n = (sweep / 5.0).ceil().max(1.0) as usize;
        let at = |k: usize| {
            let t = (c.start_deg + sweep * k as f64 / n as f64).to_radians();
            [o[0] + r * t.cos(), o[1] + r * t.sin()]
        };
        for k in 0..n {
            let s = line.stroke(at(k), at(k + 1), c.width.mil() / 2.0);
            put(l, c.net, What::Track, s);
        }
    }
    for f in &g.polygons {
        let LayerRef::Copper(l) = f.layer else {
            continue;
        };
        let rings: Vec<Vec<P>> = std::iter::once(&f.outline)
            .chain(&f.holes)
            .map(|r| ring(r))
            .collect();
        for s in line.rings(rings.iter().map(|r| &r[..])) {
            put(l, f.net, What::Area, Some(s));
        }
    }
    let mut barrels = Vec::new();
    for v in &g.vias {
        let c = mil(v.at);
        let (lo, hi) = (v.from_layer.min(v.to_layer), v.from_layer.max(v.to_layer));
        for l in lo..=hi.min(last) {
            let d = (v.rings.iter().find(|r| r.0 == l)).map_or(v.diameter, |r| r.1);
            if d.0 > v.hole.0 && v.drilled(l).is_none() {
                put(l, v.net, What::Via, line.stroke(c, c, d.mil() / 2.0));
            }
        }
        if let Some([from, to]) = line.stroke(c, c, v.hole.mil() / 2.0) {
            barrels.push(Barrel {
                net: v.net,
                from,
                to,
                layers: [lo, hi.min(last)],
                plated: true,
            });
        }
    }
    for p in &g.pads {
        let c = mil(p.at);
        let on = |l: u8| p.layer == LayerRef::Copper(l) || p.layer == LayerRef::AllCopper;
        for l in (0..=last).filter(|&l| on(l)) {
            if !p.outline.is_empty() {
                let r = ring(&p.outline);
                for s in line.rings(std::iter::once(&r[..])) {
                    put(l, p.net, What::Pad, Some(s));
                }
                continue;
            }
            let land = if p.stack.is_empty() {
                Some((p.size_x, p.size_y, p.rotation_deg, p.shape))
            } else {
                (p.stack.iter().find(|s| s.layer == l))
                    .map(|s| (s.size_x, s.size_y, s.rotation_deg, s.shape))
            };
            // A land no larger than its hole is no copper.
            if let Some((x, y, deg, shape)) = land.filter(|s| s.0 .0.max(s.1 .0) > p.hole.0) {
                put(
                    l,
                    p.net,
                    What::Pad,
                    line.land(c, x.mil(), y.mil(), deg, shape),
                );
            }
        }
        if p.hole.0 > 0 {
            if let Some([from, to]) = line.stroke(c, c, p.hole.mil() / 2.0) {
                barrels.push(Barrel {
                    net: p.net,
                    from,
                    to,
                    layers: [0, last],
                    plated: p.size_x.0.min(p.size_y.0) > p.hole.0,
                });
            }
        }
    }
    out.barrels = barrels;
    out.pieces = join(std::mem::take(&mut out.pieces));
    out
}

/// Pieces of one net on one layer that touch, as one: named after the
/// track in it if there is one, for its width is what is asked for.
fn join(mut p: Vec<Piece>) -> Vec<Piece> {
    p.sort_by(|a, b| {
        (a.layer, a.net)
            .cmp(&(b.layer, b.net))
            .then(a.from.total_cmp(&b.from))
    });
    let mut out: Vec<Piece> = Vec::new();
    for q in p {
        match out.last_mut() {
            Some(l)
                if (l.layer, l.net) == (q.layer, q.net)
                    && q.net.is_some()
                    && q.from <= l.to + 1e-3 =>
            {
                // The larger of the two says what it is.
                if q.to - q.from > l.to - l.from {
                    l.what = q.what;
                }
                l.to = l.to.max(q.to);
            }
            _ => out.push(q),
        }
    }
    out.sort_by(|a, b| a.layer.cmp(&b.layer).then(a.from.total_cmp(&b.from)));
    out
}

/// A line square across the track under `p`, the one on copper layer
/// `prefer` first; `None` where no track is within `tol`. It takes in the
/// track's neighbours (16 widths, 60 mil or more) but is no longer than
/// `span`.
pub fn across(board: &Board, p: P, prefer: Option<u8>, tol: f64, span: f64) -> Option<[P; 2]> {
    let g = &board.geometry;
    // (not on the preferred layer, distance), where on its middle, which way.
    let mut best: Option<((bool, f64), P, P, f64)> = None;
    let mut offer = |layer: &LayerRef, d: f64, at: P, square: P, wide: f64| {
        let LayerRef::Copper(l) = layer else { return };
        let rank = (prefer != Some(*l), d.max(0.0));
        if d <= tol && best.is_none_or(|b| rank < b.0) {
            best = Some((rank, at, square, wide));
        }
    };
    for t in &g.tracks {
        let (a, b) = (mil(t.start), mil(t.end));
        let d = [b[0] - a[0], b[1] - a[1]];
        let n = d[0].hypot(d[1]);
        if n < 1e-6 {
            continue;
        }
        let u = [d[0] / n, d[1] / n];
        let k = ((p[0] - a[0]) * u[0] + (p[1] - a[1]) * u[1]).clamp(0.0, n);
        let at = [a[0] + u[0] * k, a[1] + u[1] * k];
        let off = (p[0] - at[0]).hypot(p[1] - at[1]) - t.width.mil() / 2.0;
        // Always towards the right, or up: the section does not flip over
        // as the pointer goes from one track to the next.
        let s = [-u[1], u[0]];
        let turn = s[0] < -1e-9 || (s[0].abs() <= 1e-9 && s[1] < 0.0);
        let s = if turn { [-s[0], -s[1]] } else { s };
        offer(&t.layer, off, at, s, t.width.mil());
    }
    for c in &g.arcs {
        let o = mil(c.center);
        let d = [p[0] - o[0], p[1] - o[1]];
        let n = d[0].hypot(d[1]);
        let turned = (d[1].atan2(d[0]).to_degrees() - c.start_deg).rem_euclid(360.0);
        let sweep = c.end_deg - c.start_deg;
        let sweep = if sweep <= 0.0 { sweep + 360.0 } else { sweep };
        if n < 1e-6 || turned > sweep {
            continue;
        }
        let (u, r) = ([d[0] / n, d[1] / n], c.radius.mil());
        let s = if u[0] < 0.0 { [-u[0], -u[1]] } else { u };
        let off = (n - r).abs() - c.width.mil() / 2.0;
        let at = [o[0] + u[0] * r, o[1] + u[1] * r];
        offer(&c.layer, off, at, s, c.width.mil());
    }
    let (_, at, s, wide) = best?;
    let h = (16.0 * wide).max(60.0).min(span) / 2.0;
    Some([-h, h].map(|k| [at[0] + s[0] * k, at[1] + s[1] * k]))
}

impl Section {
    /// Height of a copper layer's top and bottom.
    pub fn copper(&self, layer: u8) -> Option<[f64; 2]> {
        let s = self.slabs.iter().find(|s| s.copper == Some(layer))?;
        Some([s.top, s.bottom])
    }

    /// Free room to the next copper on its layer, before and after.
    pub fn gaps(&self, i: usize) -> [Option<f64>; 2] {
        let p = &self.pieces[i];
        let on = |q: &&Piece| q.layer == p.layer && q.net != p.net;
        let before = (self.pieces[..i].iter().rev().find(on)).map(|q| p.from - q.to);
        let after = (self.pieces[i + 1..].iter().find(on)).map(|q| q.from - p.to);
        [before, after].map(|g| g.filter(|g| *g > 0.0))
    }

    /// The nearest copper of another net straight above and below the
    /// middle of a piece: its layer and the dielectric between, in mil.
    pub fn planes(&self, i: usize) -> [Option<(u8, f64)>; 2] {
        let p = &self.pieces[i];
        let mid = (p.from + p.to) / 2.0;
        let over = |l: &u8| {
            (self.pieces.iter())
                .any(|q| q.layer == *l && q.net != p.net && q.from <= mid && q.to >= mid)
        };
        let Some([top, bottom]) = self.copper(p.layer) else {
            return [None, None];
        };
        let last = self
            .slabs
            .iter()
            .filter_map(|s| s.copper)
            .max()
            .unwrap_or(0);
        let up = (0..p.layer).rev().find(over);
        let down = (p.layer + 1..=last).find(over);
        [
            up.and_then(|l| Some((l, top - self.copper(l)?[1]))),
            down.and_then(|l| Some((l, self.copper(l)?[0] - bottom))),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Length, Pad, Polygon, StackLayer, Track, Via};

    fn board() -> Board {
        let mut b = Board::default();
        for (kind, t) in [
            (LayerKind::Copper, 1.4),
            (LayerKind::Dielectric, 4.0),
            (LayerKind::Copper, 1.2),
        ] {
            b.stackup.layers.push(StackLayer {
                name: "L".into(),
                altium_id: None,
                kind,
                thickness: Length::from_mil(t),
                dielectric_constant: Some(4.0),
                loss_tangent: None,
                roughness_um: None,
                material: None,
                spec_ghz: None,
                etch_factor: None,
            });
        }
        let m = Length::from_mil;
        for (x, net) in [(-10.0, 0), (6.0, 1)] {
            b.geometry.tracks.push(Track {
                layer: LayerRef::Copper(0),
                net: Some(net),
                start: Point::mil(x, -100.0),
                end: Point::mil(x, 100.0),
                width: m(5.0),
                component: None,
                text: false,
            });
        }
        let sq = |r: f64| {
            vec![
                Point::mil(-r, -r),
                Point::mil(r, -r),
                Point::mil(r, r),
                Point::mil(-r, r),
            ]
        };
        b.geometry.polygons.push(Polygon {
            layer: LayerRef::Copper(1),
            net: Some(2),
            outline: sq(80.0),
            holes: vec![sq(1.0)],
            pour: None,
            component: None,
            teardrop: false,
        });
        b.geometry.vias.push(Via {
            net: Some(2),
            from_layer: 0,
            to_layer: 1,
            at: Point::mil(40.0, 0.0),
            diameter: m(20.0),
            hole: m(10.0),
            rings: Vec::new(),
            fab: Default::default(),
        });
        b
    }

    #[test]
    fn a_pair_over_a_plane_shows_its_widths_gap_and_height() {
        let b = board();
        // The hole in the plane at the origin is crossed too.
        let s = section(&b, [-50.0, 0.0], [70.0, 0.0]);
        assert_eq!(s.length, 120.0);
        let top: Vec<_> = (s.pieces.iter().filter(|p| p.layer == 0))
            .map(|p| (p.net, p.what, p.from.round(), p.to.round()))
            .collect();
        assert_eq!(top[0], (Some(0), What::Track, 38.0, 43.0));
        assert_eq!(top[1].0, Some(1));
        assert_eq!(top[2], (Some(2), What::Via, 80.0, 100.0));
        assert!((s.pieces[0].to - s.pieces[0].from - 5.0).abs() < 1e-9);
        let [none, gap] = s.gaps(0);
        assert!(none.is_none() && (gap.unwrap() - 11.0).abs() < 1e-9);
        assert_eq!(s.planes(0)[0], None);
        let (l, h) = s.planes(0)[1].unwrap();
        assert!(l == 1 && (h - 4.0).abs() < 1e-9);
        // The plane: up to its hole, and on after it, the via joined to it.
        let low: Vec<_> = (s.pieces.iter().filter(|p| p.layer == 1))
            .map(|p| (p.from.round(), p.to.round()))
            .collect();
        assert_eq!(low, [(0.0, 49.0), (51.0, 120.0)]);
        assert_eq!(s.barrels.len(), 1);
        assert!((s.barrels[0].to - s.barrels[0].from - 10.0).abs() < 1e-9);
        // At 45 degrees a track is cut wider.
        let s = section(&b, [-30.0, -20.0], [10.0, 20.0]);
        let w = s.pieces[0].to - s.pieces[0].from;
        assert!((w - 5.0 * 2f64.sqrt()).abs() < 1e-6, "{w}");
        assert!(section(&b, [0.0, 0.0], [0.0, 0.0]).pieces.is_empty());
        // Square across the track under the pointer, from left to right.
        let l = across(&b, [-9.0, 30.0], Some(0), 1.0, 60.0).unwrap();
        assert_eq!(l, [[-40.0, 30.0], [20.0, 30.0]]);
        assert!(across(&b, [0.0, 30.0], Some(0), 1.0, 60.0).is_none());
    }

    #[test]
    fn turned_pads_are_cut_where_they_are() {
        let mut b = board();
        b.geometry.tracks.clear();
        b.geometry.pads.push(Pad {
            layer: LayerRef::Copper(0),
            net: Some(5),
            component: None,
            name: "1".into(),
            at: Point::mil(0.0, 0.0),
            size_x: Length::from_mil(30.0),
            size_y: Length::from_mil(10.0),
            hole: Length(0),
            shape: PadShape::Rect,
            rotation_deg: 90.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        });
        for (shape, y, want) in [
            (PadShape::Rect, 12.0, Some(10.0)),
            (PadShape::Round, 0.0, Some(10.0)),
            (PadShape::Round, 14.0, Some(6.0)),
            (PadShape::Rect, 16.0, None),
        ] {
            b.geometry.pads[0].shape = shape;
            let s = section(&b, [-25.0, y], [25.0, y]);
            let p = s.pieces.iter().find(|p| p.net == Some(5));
            let w = p.map(|p| ((p.to - p.from) * 1e6).round() / 1e6);
            assert_eq!(w, want, "{shape:?} at {y}");
        }
    }
}
