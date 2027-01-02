//! A start mesh for flat copper: the copper's plane cut into triangles with
//! every edge of the model on them, small beside the copper and growing away
//! from it, drawn out through the board and the air. A grid carries each
//! edge's line across the whole board instead: a diplexer took a million
//! unknowns so and S still moved by 0.2 from one mesh to the next.

use crate::fem3d::{Fill, Mesh, Model, Shape};
use spade::{
    AngleLimit, ConstrainedDelaunayTriangulation, Point2, PositionInTriangulation,
    RefinementParameters, Triangulation,
};

type P = [f64; 2];
/// Metres to mm.
const MM: f64 = 1e3;
/// Points nearer than this are one, mm.
const SAME: f64 = 2e-6;

/// A stretch of an edge between two points of a list, and how fine the mesh
/// is to be beside it (infinite: the edge is only to be there).
#[derive(Clone, Copy)]
struct Edge {
    a: usize,
    b: usize,
    /// 0: no copper's; else its height's number (`ANY`: of no one height).
    copper: u32,
    /// How long it was before others cut it, mm.
    long: f64,
}

const ANY: u32 = u32::MAX;

fn far(p: P, a: P, b: P) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let l = d[0] * d[0] + d[1] * d[1];
    let t = if l > 0.0 {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - a[0] - t * d[0]).hypot(p[1] - a[1] - t * d[1])
}

/// In a housing of its own, air under it too: no copper is the ground under
/// the rest.
fn boxed(m: &Model) -> bool {
    let low = m.sheets.iter().map(|s| s.at).fold(f64::MAX, f64::min);
    m.walls[4].is_conductor() && low > m.lo[2] + 1e-9
}

/// Every edge of the model along the plane's axes, cut where another one
/// meets it. None: something that is not flat copper, straight walls.
fn edges(m: &Model) -> Option<(Vec<P>, Vec<Edge>)> {
    let mut at: Vec<P> = Vec::new();
    // (`copper`: 0 none, else the sheet's height and one more.)
    let mut raw: Vec<(P, P, u32)> = Vec::new();
    let mut ring = |p: &[P], copper: u32| {
        for i in 0..p.len() {
            let (a, b) = (p[i], p[(i + 1) % p.len()]);
            raw.push((a.map(|v| v * MM), b.map(|v| v * MM), copper));
        }
    };
    let whole = |lo: P, hi: P| [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]];
    let (lo, hi) = ([m.lo[0], m.lo[1]], [m.hi[0], m.hi[1]]);
    ring(&whole(lo, hi), 0);
    let ground = m.sheets.iter().map(|s| s.at).fold(f64::MAX, f64::min);
    let boxed = boxed(m);
    // (Where a ground with openings ends nothing runs: no cells for that.)
    let mut rim = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for s in &m.sheets {
        if s.axis != 2 || s.disc.is_some() || !s.holes.is_empty() {
            return None;
        }
        // (A ground with openings has a number of its own.)
        let height = ((s.at - ground) * 1e6).round() as u32 + 1;
        let copper = boxed || s.at > ground + 1e-9 || s.net > 0;
        ring(&s.poly, if copper { height } else { 0 });
        if s.at <= ground + 1e-9 && copper && !boxed {
            for p in &s.poly {
                for k in 0..2 {
                    rim[k] = rim[k].min(p[k] * MM);
                    rim[k + 2] = rim[k + 2].max(p[k] * MM);
                }
            }
        }
    }
    for s in &m.solids {
        match &s.shape {
            Shape::Box { lo, hi } => ring(
                &whole([lo[0], lo[1]], [hi[0], hi[1]]),
                if matches!(s.fill, Fill::Pec { .. }) {
                    ANY
                } else {
                    0
                },
            ),
            _ => return None,
        }
    }
    for l in &m.lumped {
        let (a, b) = match l.axis {
            0 => ([l.z, l.lo[0]], [l.z, l.hi[0]]),
            1 => ([l.lo[0], l.z], [l.hi[0], l.z]),
            // (A resistor lies flat, its sides where the copper's are.)
            _ => {
                ring(&whole(l.lo, l.hi), 0);
                continue;
            }
        };
        ring(&[a, b], ANY);
    }
    // A port over an end of the housing asks for no edges of its own.
    let end = |p: &crate::fem3d::Port| {
        let same = |a: f64, b: f64| (a - b).abs() < 1e-9;
        let (u, v) = ((p.axis + 1) % 3, (p.axis + 2) % 3);
        let (u, v) = (u.min(v), u.max(v));
        p.axis < 2
            && same(p.lo[0], m.lo[u])
            && same(p.lo[1], m.lo[v])
            && same(p.hi[0], m.hi[u])
            && same(p.hi[1], m.hi[v])
    };
    if !m.ports.iter().all(end) {
        return None;
    }
    let mut id = |p: P| -> usize {
        let same = |q: &P| (p[0] - q[0]).abs() < SAME && (p[1] - q[1]).abs() < SAME;
        at.iter().position(same).unwrap_or_else(|| {
            at.push(p);
            at.len() - 1
        })
    };
    let ends: Vec<(usize, usize, u32)> = (raw.iter())
        .map(|(a, b, c)| (id(*a), id(*b), *c))
        .filter(|(a, b, _)| a != b)
        .collect();
    // Where two cross.
    for (i, (a, b, _)) in raw.iter().enumerate() {
        for (p, q, _) in &raw[..i] {
            let (d, e) = ([b[0] - a[0], b[1] - a[1]], [q[0] - p[0], q[1] - p[1]]);
            let det = d[0] * e[1] - d[1] * e[0];
            if det.abs() <= 1e-9 * d[0].hypot(d[1]) * e[0].hypot(e[1]) {
                continue;
            }
            let w = [p[0] - a[0], p[1] - a[1]];
            let t = (w[0] * e[1] - w[1] * e[0]) / det;
            let u = (w[0] * d[1] - w[1] * d[0]) / det;
            if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                id([a[0] + t * d[0], a[1] + t * d[1]]);
            }
        }
    }
    let mut cut: std::collections::BTreeMap<(usize, usize), (Vec<u32>, f64)> = Default::default();
    for (a, b, copper) in ends {
        let (p, q) = (at[a], at[b]);
        let along = |k: &usize| (at[*k][0] - p[0]).hypot(at[*k][1] - p[1]);
        let mut on: Vec<usize> = (0..at.len()).filter(|k| far(at[*k], p, q) < SAME).collect();
        on.sort_by(|i, j| along(i).total_cmp(&along(j)));
        for w in on.windows(2) {
            let (e, long) =
                (cut.entry((w[0].min(w[1]), w[0].max(w[1])))).or_insert((Vec::new(), f64::MAX));
            if copper > 0 {
                *long = long.min((q[0] - p[0]).hypot(q[1] - p[1]));
            }
            // Two sheets of one height that meet there have no edge.
            match e.iter().position(|c| *c == copper && copper != ANY) {
                Some(k) if copper > 0 => {
                    e.swap_remove(k);
                }
                _ => e.push(copper),
            }
        }
    }
    let of = (cut.into_iter())
        .map(|((a, b), (of, long))| Edge {
            a,
            b,
            long,
            copper: {
                let along = |i: usize| [a, b].iter().all(|p| (at[*p][i % 2] - rim[i]).abs() < SAME);
                let skip = (0..4).any(along);
                (of.iter().copied().filter(|c| !skip || *c > 1).max()).unwrap_or(0)
            },
        })
        .collect();
    Some((at, of))
}

/// How fine the mesh is to be about a point, mm.
struct Fine {
    /// Copper edges with the size beside each.
    of: Vec<(P, P, f64)>,
    most: f64,
    times: f64,
    /// A row of flat triangles on either side of every edge, so wide as a
    /// share of the size there (0: none). The field runs to infinity at an
    /// edge, and what a coarse first row makes of that is another gap.
    rim: f64,
}

/// How much longer than wide the triangles of a rim may be.
const FLAT: f64 = 8.0;
/// The most the sizes beside copper are let grow to save unknowns. By the
/// static field on the cross-section (lines of 0.2 to 3.9 mm and pairs 0.15
/// and 0.3 mm apart, 0.5 mm over ground): up to here each edge counts as
/// 15 to 20 um further out whatever the strip, which is what 35 um of copper
/// does too, and Z0 is within 2 %. Four times: 6 %; twenty: 15 %, with a
/// thin line read a third low.
const COARSE: f64 = 2.0;

impl Fine {
    fn new(at: &[P], edges: &[Edge], h: f64, most: f64, rim: f64) -> Fine {
        let copper: Vec<&Edge> = edges.iter().filter(|e| e.copper > 0).collect();
        let of = (copper.iter())
            .map(|e| {
                let (a, b) = (at[e.a], at[e.b]);
                // A gap's or a strip's width: across to the nearest edge that
                // does not start here.
                let mut s = 1.6 * h;
                for t in [0.1, 0.5, 0.9] {
                    let p = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
                    for o in &copper {
                        // (One a board's height away is never that near.)
                        let level = o.copper == e.copper || o.copper.max(e.copper) == ANY;
                        if level && [o.a, o.b].iter().all(|v| *v != e.a && *v != e.b) {
                            s = s.min(far(p, at[o.a], at[o.b]));
                        }
                    }
                }
                (a, b, s.min(1.5 * e.long).max(0.05))
            })
            .collect();
        Fine {
            of,
            most,
            times: 1.0,
            rim,
        }
    }

    fn at(&self, p: P) -> f64 {
        (self.of.iter())
            .map(|(a, b, s)| self.times * s + 0.6 * far(p, *a, *b))
            .fold(self.most, f64::min)
    }
}

/// The plane's nodes and triangles.
fn plane(at: &[P], edges: &[Edge], fine: &Fine) -> Option<(Vec<P>, Vec<[usize; 3]>)> {
    let mut v: Vec<Point2<f64>> = at.iter().map(|p| Point2::new(p[0], p[1])).collect();
    let mut beside: Vec<(P, f64)> = Vec::new();
    let mut e: Vec<[usize; 2]> = Vec::new();
    for s in edges {
        let (a, b) = (at[s.a], at[s.b]);
        let wide = (fine.of.iter())
            .find(|(p, q, _)| s.copper > 0 && *p == a && *q == b)
            .map_or(0.0, |e| fine.rim * e.2);
        let most = if wide > 0.0 { FLAT * wide } else { f64::MAX };
        // In steps as long as the mesh is fine there.
        let mut on = vec![0.0f64, 1.0];
        let long = (b[0] - a[0]).hypot(b[1] - a[1]);
        let mut i = 0;
        while i + 1 < on.len() {
            let mid = (on[i] + on[i + 1]) / 2.0;
            let p = [a[0] + mid * (b[0] - a[0]), a[1] + mid * (b[1] - a[1])];
            if long * (on[i + 1] - on[i]) > 1.4 * fine.at(p).min(most) {
                on.insert(i + 1, mid);
            } else {
                i += 1;
            }
        }
        for t in on.iter().filter(|_| wide > 0.0) {
            for side in [wide, -wide] {
                let p = [
                    a[0] + t * (b[0] - a[0]) - side * (b[1] - a[1]) / long,
                    a[1] + t * (b[1] - a[1]) + side * (b[0] - a[0]) / long,
                ];
                // (Not where another edge has its own.)
                let clear = |o: &Edge| far(p, at[o.a], at[o.b]) > 0.99 * wide;
                if edges.iter().all(clear) {
                    beside.push((p, wide));
                }
            }
        }
        let mut last = s.a;
        for t in &on[1..on.len() - 1] {
            v.push(Point2::new(
                a[0] + t * (b[0] - a[0]),
                a[1] + t * (b[1] - a[1]),
            ));
            e.push([last, v.len() - 1]);
            last = v.len() - 1;
        }
        e.push([last, s.b]);
    }
    let mut t = ConstrainedDelaunayTriangulation::<Point2<f64>>::bulk_load_cdt(v, e).ok()?;
    for (p, wide) in &beside {
        let q = Point2::new(p[0], p[1]);
        let near = |of: &[Point2<f64>]| {
            (of.iter())
                .map(|n| (n.x - q.x).hypot(n.y - q.y))
                .fold(f64::MAX, f64::min)
        };
        // (Two edges' rows meet at a corner: one point of the two.)
        let apart = (0.3 * wide).max(1e-3);
        let ok = match t.locate(q) {
            PositionInTriangulation::OnFace(f) => near(&t.face(f).positions()) > apart,
            PositionInTriangulation::OnEdge(e) => near(&t.directed_edge(e).positions()) > apart,
            _ => false,
        };
        if ok {
            t.insert(q).ok()?;
        }
    }
    // Points between, the longest edges first, till none is too long.
    for _ in 0..30 {
        let mut long: Vec<(f64, P)> = (t.undirected_edges())
            .filter(|e| !e.is_constraint_edge())
            .filter_map(|e| {
                let [a, b] = e.positions();
                let p = [(a.x + b.x) / 2.0, (a.y + b.y) / 2.0];
                let over = (a.x - b.x).hypot(a.y - b.y) / fine.at(p);
                (over > 1.4).then_some((over, p))
            })
            .collect();
        long.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut more = false;
        for (_, p) in long {
            let q = Point2::new(p[0], p[1]);
            // The corners about it, those put in just now too.
            let about: Vec<Point2<f64>> = match t.locate(q) {
                PositionInTriangulation::OnFace(f) => t.face(f).positions().to_vec(),
                PositionInTriangulation::OnEdge(e) => {
                    let e = t.directed_edge(e);
                    let sides = [e.face(), e.rev().face()];
                    (sides.iter().filter_map(|f| f.as_inner()))
                        .flat_map(|f| f.positions())
                        .collect()
                }
                _ => continue,
            };
            let near = (about.iter())
                .map(|n| (n.x - q.x).hypot(n.y - q.y))
                .fold(f64::MAX, f64::min);
            if near > 0.6 * fine.at(p) {
                t.insert(q).ok()?;
                more = true;
            }
        }
        if !more {
            break;
        }
    }
    let most = 4 * t.num_vertices();
    t.refine(
        RefinementParameters::<f64>::new()
            .with_angle_limit(AngleLimit::from_deg(if fine.rim > 0.0 {
                5.0
            } else {
                24.0
            }))
            .with_max_additional_vertices(most),
    );
    let nodes = t
        .vertices()
        .map(|v| [v.position().x, v.position().y])
        .collect();
    let tris = (t.inner_faces())
        .map(|f| f.vertices().map(|v| v.fix().index()))
        .collect();
    Some((nodes, tris))
}

/// The planes, metres: every one of the model's, finer beside the copper.
fn heights(m: &Model, most: f64, first: f64, grow: f64) -> Vec<f64> {
    let mut hard = vec![m.lo[2], m.hi[2]];
    hard.extend(m.sheets.iter().map(|s| s.at));
    for s in &m.solids {
        if let Shape::Box { lo, hi } = &s.shape {
            hard.extend([lo[2], hi[2]]);
        }
    }
    hard.retain(|z| *z >= m.lo[2] && *z <= m.hi[2]);
    hard.sort_by(f64::total_cmp);
    hard.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    let copper = |z: f64| m.sheets.iter().any(|s| (s.at - z).abs() < 1e-9);
    let first = (hard.windows(2))
        .filter(|w| copper(w[0]) || copper(w[1]))
        .map(|w| w[1] - w[0])
        .fold(f64::MAX, f64::min)
        * first;
    let mut out = vec![hard[0]];
    for w in hard.windows(2) {
        let step = |z: f64| {
            let d = [w[0], w[1]].into_iter().filter(|e| copper(*e));
            d.map(|e| first + grow * (z - e).abs()).fold(most, f64::min)
        };
        loop {
            let z = out[out.len() - 1];
            // (Towards copper they shrink as they grew from it.)
            let end = if copper(w[1]) {
                (first + grow * (w[1] - z)) / (1.0 + grow)
            } else {
                1.3 * step(w[1])
            };
            let s = step(z).min(end).max(first);
            if w[1] - z <= 1.45 * s {
                break;
            }
            // (Two even ones to the end, not a thin last.)
            let s = if w[1] - z < 2.0 * s {
                (w[1] - z) / 2.0
            } else {
                s
            };
            out.push(z + s);
        }
        out.push(w[1]);
    }
    out
}

impl Model {
    /// The same with every sheet so many mm thick, outwards from the board
    /// midway up: in air 17.5 um of it moved a suspended filter's edges up by
    /// 2 and 3 %, to within 1 % of HFSS's. The sheets stay as its near faces.
    pub fn thick(&self, mm: f64) -> Model {
        let mut m = self.clone();
        let mid = (self.lo[2] + self.hi[2]) / 2.0;
        for s in self.sheets.iter().filter(|s| s.axis == 2) {
            let side = |k: usize, f: fn(f64, f64) -> f64| {
                s.poly.iter().map(|p| p[k]).reduce(f).unwrap_or(0.0)
            };
            let t = if s.at > mid { mm / MM } else { -mm / MM };
            let (lo, hi) = (s.at.min(s.at + t), s.at.max(s.at + t));
            m.solids.push(crate::fem3d::Solid {
                shape: Shape::Box {
                    lo: [side(0, f64::min), side(1, f64::min), lo],
                    hi: [side(0, f64::max), side(1, f64::max), hi],
                },
                fill: Fill::Pec { net: s.net },
            });
        }
        m
    }

    /// A start mesh of about so many second-order unknowns for flat copper
    /// (`Setup.start`), every edge of it on the nodes; of more where fewer
    /// would be too coarse beside it (`COARSE`). None: this model has
    /// something round, or a wave port on part of a side.
    pub fn layered(&self, f_ghz: f64, unknowns: usize) -> Option<Mesh> {
        let first = if boxed(self) { 1.0 } else { 0.5 };
        self.layered_so(f_ghz, unknowns, 0.33, first)
    }

    fn layered_so(&self, f_ghz: f64, unknowns: usize, rim: f64, first: f64) -> Option<Mesh> {
        let (at, edges) = edges(self)?;
        let wave = 299.792 / f_ghz;
        let z = heights(self, wave / 5.0 / MM, first, 1.2);
        let h = (z.windows(2)).map(|w| w[1] - w[0]).fold(f64::MAX, f64::min) * MM / first;
        // (Between two lids far from a thin board, they say how the field
        // spreads, not the board.)
        let h = if boxed(self) {
            h.max(0.2 * (self.hi[2] - self.lo[2]) * MM)
        } else {
            h
        };
        let mut fine = Fine::new(&at, &edges, h, wave / 7.0, rim);
        let want = unknowns as f64 / 6.3 / 3.0 / (z.len() - 1) as f64;
        let mut best: Option<(f64, Vec<P>, Vec<[usize; 3]>)> = None;
        for _ in 0..6 {
            let (n, t) = plane(&at, &edges, &fine)?;
            let over = t.len() as f64 / want;
            let off = over.ln().abs();
            if best.as_ref().is_none_or(|b| off < b.0) {
                best = Some((off, n, t));
            }
            if off < 0.1 {
                break;
            }
            let was = fine.times;
            fine.times = (was * over.powf(0.7).clamp(0.4, 2.5)).min(COARSE);
            if fine.times == was {
                break;
            }
        }
        let (_, flat, tris) = best?;
        let across = flat.len();
        let nodes = (z.iter())
            .flat_map(|z| flat.iter().map(move |p| [p[0] / MM, p[1] / MM, *z]))
            .collect();
        let mut tets = Vec::with_capacity(3 * tris.len() * (z.len() - 1));
        for k in 0..z.len() - 1 {
            for t in &tris {
                // By their numbers: neighbours cut their common side alike.
                let mut t = *t;
                t.sort_unstable();
                let (lo, hi) = (t.map(|i| k * across + i), t.map(|i| (k + 1) * across + i));
                for v in [
                    [lo[0], lo[1], lo[2], hi[2]],
                    [lo[0], lo[1], hi[1], hi[2]],
                    [lo[0], hi[0], hi[1], hi[2]],
                ] {
                    tets.push(v.map(|i| i as u32));
                }
            }
        }
        Some(Mesh {
            nodes,
            tets,
            short: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All of the copper in it, to its edges, no more, and no needles.
    #[test]
    fn the_triangles_hold_the_copper() {
        let a = crate::mux::Ask::default();
        let m = crate::mux::Made::start(&a).unwrap();
        for k in 0..2 {
            let m = m.alone(k).model();
            let at = std::time::Instant::now();
            let mesh = m.layered(4.0, 300_000).unwrap();
            let time = at.elapsed().as_secs_f64();
            let top = m.sheets[1].at;
            let (mut got, mut volume, mut worst) = (0.0, 0.0, 180.0f64);
            for t in &mesh.tets {
                let p = t.map(|i| mesh.nodes[i as usize]);
                let d = |i: usize| [0, 1, 2].map(|k| p[i][k] - p[0][k]);
                let (a, b, c) = (d(1), d(2), d(3));
                let cross = [
                    a[1] * b[2] - a[2] * b[1],
                    a[2] * b[0] - a[0] * b[2],
                    a[0] * b[1] - a[1] * b[0],
                ];
                let v = (0..3).map(|k| cross[k] * c[k]).sum::<f64>().abs() / 6.0;
                assert!(v > 0.0);
                volume += v;
                // Its face down on the copper's plane.
                let on: Vec<P> = (p.iter())
                    .filter(|p| (p[2] - top).abs() < 1e-12)
                    .map(|p| [p[0], p[1]])
                    .collect();
                if on.len() == 3 && p.iter().any(|p| p[2] > top + 1e-9) {
                    let mid = [0, 1].map(|k| (on[0][k] + on[1][k] + on[2][k]) / 3.0);
                    let inside = m.sheets[1..]
                        .iter()
                        .any(|s| crate::fem3d::on_sheet(s, [mid[0], mid[1], top], 1e-12));
                    let e = |i: usize| {
                        let (p, q) = (on[(i + 1) % 3], on[(i + 2) % 3]);
                        let (u, v) = (
                            [p[0] - on[i][0], p[1] - on[i][1]],
                            [q[0] - on[i][0], q[1] - on[i][1]],
                        );
                        (u[0] * v[1] - u[1] * v[0], u[0] * v[0] + u[1] * v[1])
                    };
                    if inside {
                        got += e(0).0.abs() / 2.0;
                    }
                    for i in 0..3 {
                        let (s, c) = e(i);
                        worst = worst.min(s.abs().atan2(c).to_degrees());
                    }
                }
            }
            let want: f64 = (m.sheets[1..].iter())
                .map(|s| {
                    let p = &s.poly;
                    let n = p.len();
                    (0..n)
                        .map(|i| p[i][0] * p[(i + 1) % n][1] - p[(i + 1) % n][0] * p[i][1])
                        .sum::<f64>()
                        .abs()
                        / 2.0
                })
                .sum();
            let room: f64 = (0..3).map(|k| m.hi[k] - m.lo[k]).product();
            println!(
                "{} tetrahedra in {time:.2} s, copper {:.6} of {:.6} mm2, least angle {worst:.1}",
                mesh.tets.len(),
                got * 1e6,
                want * 1e6
            );
            assert!((got / want - 1.0).abs() < 1e-6);
            assert!((volume / room - 1.0).abs() < 1e-9);
            assert!(worst > 3.0);
        }
    }

    #[test]
    #[ignore]
    fn debug_edges_settle() {
        // The coupled strips and one stub: how S goes with the mesh.
        let a = crate::mux::Ask::default();
        let mut m = crate::mux::Made::start(&a).unwrap().alone(1);
        m.arms[0].lines.truncate(2);
        m.arms[0].stubs.truncate(1);
        m.known = vec![0.0; m.dials().len()];
        println!("{:?}", m.arms[0]);
        let f = [2.4, 3.2, 4.0, 5.0];
        let say = |s: &[faer::c64]| {
            let v: Vec<String> = s
                .iter()
                .map(|v| format!("{:7.4} {:7.4}", v.re, v.im))
                .collect();
            v.join(" ")
        };
        for s in m.as_solver().unwrap().sweep(&f, true) {
            println!("  calculated {}", say(&[s[0], s[2]]));
        }
        let of = std::env::var("RIMS").unwrap_or("0,0.5".into());
        let n: Vec<usize> = std::env::var("SIZES")
            .unwrap_or("40000,80000".into())
            .split(',')
            .map(|v| v.parse().unwrap())
            .collect();
        for p in of.split(' ') {
            let v: Vec<f64> = p.split(',').map(|v| v.parse().unwrap()).collect();
            for n in &n {
                let m = m.model();
                let mesh = m.layered_so(4.0, *n, v[0], v[1]).unwrap();
                let set = crate::fem3d::Setup {
                    f_adapt: 4.0,
                    sweep: f.to_vec(),
                    start: Some(mesh),
                    max_passes: 1,
                    max_unknowns: 2_000_000,
                    z_ref: Some(50.0),
                    order: 2,
                    ..Default::default()
                };
                let s = crate::fem3d::solve(&m, &set, |_| true).unwrap();
                println!(
                    "rim {} first {} unknowns {}",
                    v[0], v[1], s.passes[0].unknowns
                );
                for s in &s.s {
                    println!("  {}", say(&[s[0], s[2]]));
                }
            }
        }
    }

    #[test]
    #[ignore = "a check of each kind of piece by itself"]
    fn debug_pieces() {
        let a = crate::mux::Ask::default();
        let m = crate::mux::Made::start(&a).unwrap();
        let (low, high) = (m.alone(0), m.alone(1));
        let p = m.port;
        let n: usize = std::env::var("SIZES")
            .unwrap_or("60000".into())
            .parse()
            .unwrap();
        let only = std::env::var("ONLY").unwrap_or_default();
        let rim: f64 = std::env::var("RIMS")
            .unwrap_or("0.33".into())
            .parse()
            .unwrap();
        let first: f64 = std::env::var("FIRST")
            .unwrap_or("0.5".into())
            .parse()
            .unwrap();
        type Case = (&'static str, bool, Vec<[f64; 2]>, Vec<[f64; 2]>);
        let cases: Vec<Case> = vec![
            ("port line", true, vec![[p, 20.0]], vec![]),
            ("thin line", true, vec![[0.2, 8.0]], vec![]),
            (
                "open stub",
                true,
                vec![[p, 8.0], [p, 8.0]],
                vec![[2.2, 11.0]],
            ),
            (
                "narrow open stub",
                true,
                vec![[p, 8.0], [p, 8.0]],
                vec![[0.4, 11.0]],
            ),
            (
                "wide shorted stub",
                false,
                vec![[p, 8.0], [p, 8.0]],
                vec![[3.9, 14.0]],
            ),
            (
                "narrow shorted stub",
                false,
                vec![[p, 8.0], [p, 8.0]],
                vec![[1.1, 14.0]],
            ),
            ("strips", false, vec![[0.25, 4.0]], vec![]),
        ];
        for (name, open, lines, stubs) in cases {
            if !only.is_empty() && !only.split(',').any(|o| o == name) {
                continue;
            }
            let mut m = if open { low.clone() } else { high.clone() };
            m.arms[0].lines = lines;
            m.arms[0].stubs = stubs;
            m.known = vec![0.0; m.dials().len()];
            let f = [1.0, 2.5, 4.0];
            let own = m.as_solver().unwrap().sweep(&f, true);
            let g = m.model();
            let mesh = g.layered_so(4.0, n, rim, first).unwrap();
            let set = crate::fem3d::Setup {
                f_adapt: 4.0,
                sweep: f.to_vec(),
                start: Some(mesh),
                max_passes: 1,
                max_unknowns: 2_000_000,
                z_ref: Some(50.0),
                order: 2,
                interp_tol: 0.0,
                ..Default::default()
            };
            let s = crate::fem3d::solve(&g, &set, |_| true).unwrap();
            println!(
                "{name}: {} unknowns; S11 and S21, calculated then 3D, off",
                s.passes[0].unknowns
            );
            for ((f, a), b) in s.f.iter().zip(&own).zip(&s.s) {
                let v = |s: &faer::c64| format!("{:7.3}{:+7.3}j", s.re, s.im);
                println!(
                    "  {f:.1}  {} {}  {} {}  {:.3} {:.3}",
                    v(&a[0]),
                    v(&b[0]),
                    v(&a[2]),
                    v(&b[2]),
                    (a[0] - b[0]).norm(),
                    (a[2] - b[2]).norm()
                );
            }
        }
    }
}

#[cfg(test)]
mod thick {
    use super::*;

    #[test]
    fn copper_grows_away_from_its_board() {
        let sheet =
            |z: f64| crate::antenna::sheet(z, &[[0.0, 1.0], [5.0, 1.0], [5.0, 2.0], [0.0, 2.0]], 1);
        let m = Model {
            spec_ghz: None,
            lo: [0.0; 3],
            hi: [5e-3, 3e-3, 3e-3],
            walls: [crate::fem3d::Wall::Pec; 6],
            er: 1.0,
            solids: vec![crate::antenna::dbox(
                [0.0, 0.0, 1.4],
                [5.0, 3.0, 1.6],
                2.2,
                0.0,
            )],
            sheets: vec![sheet(1.6), sheet(1.4)],
            ports: Vec::new(),
            copper: None,
            lumped: Vec::new(),
        };
        let t = m.thick(0.0175);
        let z: Vec<[f64; 2]> = (t.solids[1..].iter())
            .map(|s| match &s.shape {
                Shape::Box { lo, hi } => [lo[2] * MM, hi[2] * MM],
                _ => [0.0; 2],
            })
            .collect();
        for (z, want) in z.iter().zip([[1.6, 1.6175], [1.3825, 1.4]]) {
            assert!(
                (z[0] - want[0]).abs() + (z[1] - want[1]).abs() < 1e-9,
                "{z:?}"
            );
        }
        assert!(t.layered(5.0, 5000).is_some());
    }
}
