//! STEP part models (AP203/AP214, as vendors and EDA libraries ship them)
//! turned into triangle meshes with their face colours, ready to draw.
//!
//! The B-rep geometry is read and tessellated by the `truck` crates. This
//! crate adds what they leave out: the colours in `STYLED_ITEM`s, the
//! placement of each part of an assembly, and the file's length unit.

use std::collections::{HashMap, HashSet};
use truck_meshalgo::prelude::{PolygonMesh, RobustMeshableShape};
use truck_stepio::r#in::Table;

/// A triangle mesh in millimetres, in the model's own frame.
#[derive(Clone, Debug, Default)]
pub struct Mesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub colors: Vec<[u8; 3]>,
    pub indices: Vec<u32>,
}

impl Mesh {
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let mut it = self.positions.iter();
        let first = *it.next()?;
        Some(it.fold((first, first), |(lo, hi), p| {
            (
                [lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])],
                [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])],
            )
        }))
    }
}

/// Meshes many STEP models on a few threads; a model that cannot be read,
/// panics the reader or takes over 30 s is `None`.
pub fn mesh_all(steps: Vec<std::sync::Arc<Vec<u8>>>) -> Vec<Option<Mesh>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    let n = steps.len();
    let out = Arc::new(Mutex::new((0..n).map(|_| None).collect::<Vec<_>>()));
    let next = Arc::new(AtomicUsize::new(0));
    let steps = Arc::new(steps);
    let workers = std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .clamp(1, 8);
    let handles: Vec<_> = (0..workers)
        .map(|_| {
            let (steps, out, next) = (steps.clone(), out.clone(), next.clone());
            std::thread::spawn(move || loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(step) = steps.get(i).cloned() else {
                    break;
                };
                // A model the reader chokes on must not hold up the others.
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let r = std::panic::catch_unwind(|| mesh(&step).ok()).ok().flatten();
                    let _ = tx.send(r);
                });
                let mesh = rx
                    .recv_timeout(std::time::Duration::from_secs(30))
                    .ok()
                    .flatten();
                if let Ok(mut o) = out.lock() {
                    o[i] = mesh;
                }
            })
        })
        .collect();
    for h in handles {
        let _ = h.join();
    }
    let v = out.lock().map(|mut o| std::mem::take(&mut *o));
    v.unwrap_or_default()
}

/// Raised whenever the same file comes out as another mesh, so that meshes
/// kept on disk are made anew.
pub const REVISION: u32 = 2;

/// Grey for faces the file gives no colour.
pub const DEFAULT_COLOR: [u8; 3] = [168, 168, 172];

/// Reads a STEP file and tessellates every solid in it. Shells that cannot
/// be read are left out; an error means nothing could be read.
pub fn mesh(data: &[u8]) -> Result<Mesh, String> {
    let text = String::from_utf8_lossy(data);
    let ents = parse_entities(&text);
    let scale = length_unit(&text);
    let colors = colors(&ents);
    let placements = placements(&ents);

    let table = std::panic::catch_unwind(|| Table::from_step(&text))
        .map_err(|_| "the STEP reader failed on this file".to_string())?
        .ok_or("not a STEP file the reader understands")?;

    let mut out = Mesh::default();
    let mut ids: Vec<&u64> = table.shell.keys().collect();
    ids.sort();
    let mut read = 0;
    for &id in ids {
        let holder = &table.shell[&id];
        let shell_color = colors.get(&id).copied();
        let faces: Vec<u64> = ents.get(&id).map(|e| e.refs.clone()).unwrap_or_default();
        let prep = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut cs = table.to_compressed_shell(holder).ok()?;
            mend(&mut cs);
            let mut lo = [f64::MAX; 3];
            let mut hi = [f64::MIN; 3];
            // Along the edges as well: a round written in two halves has
            // its corners on two sides only.
            use truck_meshalgo::prelude::*;
            let along = cs.edges.iter().flat_map(|e| {
                let r = e.curve.try_range_tuple();
                (1..16).filter_map(move |k| {
                    let (a, b) = r?;
                    Some(e.curve.subs(a + (b - a) * k as f64 / 16.0))
                })
            });
            let finite = |p: &Point3| (0..3).all(|k| p[k].is_finite());
            for v in cs.vertices.iter().copied().chain(along).filter(finite) {
                for k in 0..3 {
                    lo[k] = lo[k].min(v[k]);
                    hi[k] = hi[k].max(v[k]);
                }
            }
            let size = if lo[0] > hi[0] {
                1.0
            } else {
                ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt()
            };
            let tol = (size * 0.004).clamp(0.002 / scale, 0.025 / scale);
            let pad = size * 0.1 + 0.01;
            let keep = (
                [lo[0] - pad, lo[1] - pad, lo[2] - pad],
                [hi[0] + pad, hi[1] + pad, hi[2] + pad],
            );
            Some((cs, tol, keep))
        }));
        let Ok(Some((cs, tol, keep))) = prep else {
            continue;
        };
        // Spline faces bounded by their own surface's edges are drawn as a
        // grid over the surface; the tessellator is kept off them, as it can
        // take minutes on one (a thin ring of a rational surface, say).
        let grids: Vec<Option<PolygonMesh>> = (0..cs.faces.len())
            .map(|fi| natural_grid(&cs, fi))
            .collect();
        let mut rest = cs.clone();
        for (f, g) in rest.faces.iter_mut().zip(&grids) {
            if g.is_some() {
                f.boundaries.clear();
            }
        }
        let whole = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rest.robust_triangulation(tol)
        }));
        let meshed = match whole {
            Ok(m) => m,
            // One face the tessellator cannot take (a sphere smaller than
            // the tolerance, say) would lose the whole solid: each face on
            // its own then, finer where it fails, and those that still fail
            // left out.
            Err(_) => {
                let mut faces_out = Vec::with_capacity(cs.faces.len());
                for f in &rest.faces {
                    let one = Shell {
                        vertices: rest.vertices.clone(),
                        edges: rest.edges.clone(),
                        faces: vec![f.clone()],
                    };
                    let mut got = None;
                    for k in [1.0, 0.1, 0.01] {
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            one.robust_triangulation(tol * k)
                        }));
                        if let Ok(m) = r {
                            got = m.faces.into_iter().next();
                            break;
                        }
                    }
                    match got {
                        Some(face) => faces_out.push(face),
                        None => faces_out.push(truck_topology::compress::CompressedFace {
                            boundaries: Vec::new(),
                            orientation: true,
                            surface: None,
                        }),
                    }
                }
                truck_topology::compress::CompressedShell {
                    vertices: Vec::new(),
                    edges: Vec::new(),
                    faces: faces_out,
                }
            }
        };
        read += 1;
        let per_face = meshed.faces.len() == faces.len();
        let transforms = placements
            .get(&id)
            .cloned()
            .unwrap_or_else(|| vec![IDENTITY]);
        let mut bands = HashSet::new();
        for (fi, face) in meshed.faces.iter().enumerate() {
            let grid = grids
                .get(fi)
                .cloned()
                .flatten()
                .or_else(|| helix_band(&cs, &meshed, fi, &mut bands))
                .or_else(|| ring_band(&cs, &meshed, fi));
            let Some(poly) = grid.as_ref().or(face.surface.as_ref()) else {
                continue;
            };
            let color = per_face
                .then(|| colors.get(&faces[fi]).copied())
                .flatten()
                .or(shell_color)
                .unwrap_or(DEFAULT_COLOR);
            for t in &transforms {
                push_polygon(&mut out, poly, t, scale, color, keep);
            }
        }
    }
    if read == 0 || out.indices.is_empty() {
        return Err("no solid in the file could be read".into());
    }
    Ok(out)
}

/// A spline face bounded by its surface's own edges (a thread swept round
/// many turns, say) meshed as a grid over the whole surface. Trimming such
/// a face finds its edges' points at the wrong turn and leaves spikes.
fn natural_grid(cs: &Shell, fi: usize) -> Option<PolygonMesh> {
    use truck_meshalgo::prelude::*;
    use truck_stepio::r#in::alias::Surface;
    let f = cs.faces.get(fi)?;
    if f.boundaries.len() != 1 {
        return None;
    }
    let corners: Vec<Point3> = f.boundaries[0]
        .iter()
        .filter_map(|e| {
            let edge = cs.edges.get(e.index)?;
            (edge.vertices.0 < cs.vertices.len()).then(|| cs.vertices[edge.vertices.0])
        })
        .collect();
    if corners.is_empty() {
        return None;
    }
    let (sub, (u0, u1), (v0, v1), spans): (Eval, _, _, (usize, usize)) = match &f.surface {
        Surface::BSplineSurface(b) => {
            let (ur, vr) = b.range_tuple();
            let n = (
                b.uknot_vec().len() * b.udegree().max(1),
                b.vknot_vec().len() * b.vdegree().max(1),
            );
            let b = b.clone();
            (Box::new(move |u, v| b.subs(u, v)), ur, vr, n)
        }
        Surface::NurbsSurface(b) => {
            let (ur, vr) = b.range_tuple();
            let n = (
                b.uknot_vec().len() * b.udegree().max(1),
                b.vknot_vec().len() * b.vdegree().max(1),
            );
            let b = b.clone();
            (Box::new(move |u, v| b.subs(u, v)), ur, vr, n)
        }
        _ => return None,
    };
    let (nu, nv) = (spans.0.clamp(2, 400), spans.1.clamp(2, 400));
    let ends = [sub(u0, v0), sub(u1, v0), sub(u0, v1), sub(u1, v1)];
    let size = ends
        .iter()
        .flat_map(|a| ends.iter().map(move |b| (*a - *b).magnitude()))
        .fold(0.0, f64::max)
        .max(1e-6);
    let near = |p: Point3| corners.iter().any(|c| (*c - p).magnitude() < size * 0.02);
    // Its own edges bound it, or it is a long thread trimmed only at its
    // ends, too fine for the tessellator to follow.
    if !ends.iter().all(|&e| near(e)) && nu.max(nv) < 400 {
        return None;
    }
    let mut positions = Vec::with_capacity((nu + 1) * (nv + 1));
    for i in 0..=nu {
        for j in 0..=nv {
            let u = u0 + (u1 - u0) * i as f64 / nu as f64;
            let v = v0 + (v1 - v0) * j as f64 / nv as f64;
            positions.push(sub(u, v));
        }
    }
    let at = |i: usize, j: usize| i * (nv + 1) + j;
    let mut tris: Vec<[StandardVertex; 3]> = Vec::new();
    let sv = |k: usize| StandardVertex {
        pos: k,
        uv: None,
        nor: None,
    };
    for i in 0..nu {
        for j in 0..nv {
            let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
            tris.push([sv(a), sv(b), sv(c)]);
            tris.push([sv(a), sv(c), sv(d)]);
        }
    }
    if !f.orientation {
        for t in &mut tris {
            t.swap(1, 2);
        }
    }
    Some(PolygonMesh::new(
        StandardAttributes {
            positions,
            ..Default::default()
        },
        Faces::from_tri_and_quad_faces(tris, Vec::new()),
    ))
}

/// A face on a cylinder that winds round its axis many times (a thread's
/// crest between two helices). Some vendors' files bound it by the two
/// whole helices and two edges a few microns long, an outline that does
/// not close, which the tessellator turns into spikes: here it is the band
/// between the two helices instead, once for every face that names them.
fn helix_band(
    cs: &Shell,
    meshed: &truck_topology::compress::CompressedShell<
        truck_meshalgo::prelude::Point3,
        truck_meshalgo::prelude::PolylineCurve<truck_meshalgo::prelude::Point3>,
        Option<PolygonMesh>,
    >,
    fi: usize,
    done: &mut HashSet<(usize, usize)>,
) -> Option<PolygonMesh> {
    use truck_meshalgo::prelude::*;
    use truck_stepio::r#in::alias::Surface;
    let f = cs.faces.get(fi)?;
    if !matches!(f.surface, Surface::ElementarySurface(_)) {
        return None;
    }
    let mf = meshed.faces.get(fi)?;
    if mf.boundaries.len() != 1 || meshed.edges.is_empty() {
        return None;
    }
    let len = |l: &[Point3]| l.windows(2).map(|w| (w[1] - w[0]).magnitude()).sum::<f64>();
    let mut long = Vec::new();
    let mut short = 0.0;
    for e in &mf.boundaries[0] {
        let l = &meshed.edges.get(e.index)?.curve;
        if l.len() > 40 {
            long.push(e.index);
        } else {
            short += len(l);
        }
    }
    if long.len() != 2 || long[0] == long[1] {
        return None;
    }
    let p: Vec<Point3> = meshed.edges[long[0]].curve.iter().copied().collect();
    let mut q: Vec<Point3> = meshed.edges[long[1]].curve.iter().copied().collect();
    // Only when the short edges are next to nothing beside the helices.
    if short > 0.01 * len(&p).min(len(&q)) {
        return None;
    }
    let key = (long[0].min(long[1]), long[0].max(long[1]));
    if !done.insert(key) {
        return Some(PolygonMesh::default());
    }
    if (p[0] - q[0]).magnitude() > (p[0] - q[q.len() - 1]).magnitude() {
        q.reverse();
    }
    let mut positions = p.clone();
    positions.extend(q.iter().copied());
    let (n, m) = (p.len(), q.len());
    let sv = |k: usize| StandardVertex {
        pos: k,
        uv: None,
        nor: None,
    };
    let mut tris: Vec<[StandardVertex; 3]> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i + 1 < n || j + 1 < m {
        // Step along whichever side is behind.
        let ahead_p = j + 1 >= m || (i + 1 < n && (i + 1) * (m - 1) <= (j + 1) * (n - 1));
        if ahead_p {
            tris.push([sv(i), sv(i + 1), sv(n + j)]);
            i += 1;
        } else {
            tris.push([sv(i), sv(n + j + 1), sv(n + j)]);
            j += 1;
        }
    }
    // Facing out of the solid: the normal of the surface it lies on.
    let mid = positions[n / 2];
    let (u, v) = f.surface.search_parameter(mid, None, 100)?;
    let mut out = f.surface.normal(u, v);
    if !f.orientation {
        out = -out;
    }
    let t = &tris[tris.len() / 2];
    let geo = (positions[t[1].pos] - positions[t[0].pos])
        .cross(positions[t[2].pos] - positions[t[0].pos]);
    if geo.dot(out) < 0.0 {
        for t in &mut tris {
            t.swap(1, 2);
        }
    }
    Some(PolygonMesh::new(
        StandardAttributes {
            positions,
            ..Default::default()
        },
        Faces::from_tri_and_quad_faces(tris, Vec::new()),
    ))
}

/// A cone or cylinder face between two whole circles (a chamfer at a
/// screw's tip, say): the tessellator can mesh the wrong side of such an
/// annulus, out to the surface's far end. It is the band between the
/// two circles, sampled at the same angles round their common axis.
fn ring_band(
    cs: &Shell,
    meshed: &truck_topology::compress::CompressedShell<
        truck_meshalgo::prelude::Point3,
        truck_meshalgo::prelude::PolylineCurve<truck_meshalgo::prelude::Point3>,
        Option<PolygonMesh>,
    >,
    fi: usize,
) -> Option<PolygonMesh> {
    use truck_meshalgo::prelude::*;
    use truck_stepio::r#in::alias::{ElementarySurface as E, Surface};
    let f = cs.faces.get(fi)?;
    let round = match &f.surface {
        Surface::ElementarySurface(e) => {
            matches!(**e, E::ConicalSurface(_) | E::CylindricalSurface(_))
        }
        _ => false,
    };
    if !round || f.boundaries.len() != 2 {
        return None;
    }
    let mut loops: Vec<Vec<Point3>> = Vec::new();
    for b in &f.boundaries {
        let [e] = b.as_slice() else { return None };
        let edge = cs.edges.get(e.index)?;
        let nv = cs.vertices.len();
        if edge.vertices.0 >= nv || edge.vertices.1 >= nv {
            return None;
        }
        if (cs.vertices[edge.vertices.0] - cs.vertices[edge.vertices.1]).magnitude() > 1e-6 {
            return None;
        }
        // The meshed edge, or (when the shell was meshed face by face,
        // without edges) points along the curve itself.
        let l: Vec<Point3> = match meshed.edges.get(e.index) {
            Some(m) => m.curve.iter().copied().collect(),
            None => {
                let (t0, t1) = edge.curve.range_tuple();
                (0..=96)
                    .map(|k| edge.curve.subs(t0 + (t1 - t0) * k as f64 / 96.0))
                    .collect()
            }
        };
        if l.len() < 4 {
            return None;
        }
        loops.push(l);
    }
    let centre = |l: &[Point3]| {
        let k = l.len() as f64;
        let s = l
            .iter()
            .fold(Vector3::new(0.0, 0.0, 0.0), |a, p| a + p.to_vec());
        Point3::from_vec(s / k)
    };
    let (c0, c1) = (centre(&loops[0]), centre(&loops[1]));
    let axis = c1 - c0;
    if axis.magnitude() < 1e-9 {
        return None;
    }
    let axis = axis.normalize();
    let side = if axis.x.abs() < 0.9 {
        Vector3::unit_x()
    } else {
        Vector3::unit_y()
    };
    let e1 = axis.cross(side).normalize();
    let e2 = axis.cross(e1);
    let n = loops.iter().map(Vec::len).max()?.clamp(12, 256);
    // Each loop as points at angles 2 pi k / n round the axis.
    let sample = |l: &[Point3], c: Point3| -> Vec<Point3> {
        let mut at: Vec<(f64, Point3)> = l
            .iter()
            .map(|p| {
                let d = *p - c;
                (
                    d.dot(e2).atan2(d.dot(e1)).rem_euclid(std::f64::consts::TAU),
                    *p,
                )
            })
            .collect();
        at.sort_by(|a, b| a.0.total_cmp(&b.0));
        at.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-12);
        let first = at[0];
        at.push((first.0 + std::f64::consts::TAU, first.1));
        let last = at[at.len() - 2];
        at.insert(0, (last.0 - std::f64::consts::TAU, last.1));
        (0..n)
            .map(|k| {
                let t = std::f64::consts::TAU * k as f64 / n as f64;
                let i = at.partition_point(|a| a.0 <= t).clamp(1, at.len() - 1);
                let (a, b) = (at[i - 1], at[i]);
                let w = if b.0 > a.0 {
                    (t - a.0) / (b.0 - a.0)
                } else {
                    0.0
                };
                a.1 + (b.1 - a.1) * w
            })
            .collect()
    };
    let p = sample(&loops[0], c0);
    let q = sample(&loops[1], c1);
    let mut positions = p;
    positions.extend(q);
    let sv = |k: usize| StandardVertex {
        pos: k,
        uv: None,
        nor: None,
    };
    let mut tris: Vec<[StandardVertex; 3]> = Vec::with_capacity(2 * n);
    for i in 0..n {
        let j = (i + 1) % n;
        tris.push([sv(i), sv(j), sv(n + j)]);
        tris.push([sv(i), sv(n + j), sv(n + i)]);
    }
    // Facing out of the solid: on a cone or cylinder the surface normal
    // points away from the axis everywhere, or towards it everywhere.
    let radial = |p: Point3, c: Point3| {
        let d = p - c;
        d - axis * d.dot(axis)
    };
    let (sp, sn) = (f.surface.subs(0.0, 0.0), f.surface.normal(0.0, 0.0));
    let outward = sn.dot(radial(sp, c0)) >= 0.0;
    let mut out = radial(positions[0], c0);
    if outward != f.orientation {
        out = -out;
    }
    let t = &tris[0];
    let geo = (positions[t[1].pos] - positions[t[0].pos])
        .cross(positions[t[2].pos] - positions[t[0].pos]);
    if geo.dot(out) < 0.0 {
        for t in &mut tris {
            t.swap(1, 2);
        }
    }
    Some(PolygonMesh::new(
        StandardAttributes {
            positions,
            ..Default::default()
        },
        Faces::from_tri_and_quad_faces(tris, Vec::new()),
    ))
}

type Eval = Box<dyn Fn(f64, f64) -> truck_meshalgo::prelude::Point3>;

type Shell = truck_topology::compress::CompressedShell<
    truck_meshalgo::prelude::Point3,
    truck_stepio::r#in::alias::Curve3D,
    truck_stepio::r#in::alias::Surface,
>;

/// Mends faces whose surface came out of the reader with NaN in it (a
/// plane from a zero-length direction), which send the tessellator into
/// allocating without end: a plane is rebuilt through its boundary, and
/// any other such face is left out.
fn mend(cs: &mut Shell) {
    use truck_meshalgo::prelude::*;
    use truck_stepio::r#in::alias::{Curve2D, Curve3D};
    use truck_stepio::r#in::alias::{ElementarySurface, Surface};
    let finite = |p: Point3| p.x.is_finite() && p.y.is_finite() && p.z.is_finite();
    let mut drop = Vec::new();
    // A spline edge whose knots are not clamped is read over its whole knot
    // range, outside the curve's own span, where dividing it never ends: it
    // becomes the chord between its ends, and a closed one takes its faces
    // out.
    let mut lost = HashSet::new();
    for (ei, e) in cs.edges.iter_mut().enumerate() {
        // A spline over its own span: cut at the span's two ends, the
        // middle piece is the curve itself, clamped.
        macro_rules! trim {
            ($c:expr) => {{
                let kv = $c.knot_vec().clone();
                let p = $c.degree();
                if kv.len() > 2 * p + 1 {
                    let (a, b) = (kv[p], kv[kv.len() - 1 - p]);
                    if b > a {
                        let mut head = $c.clone();
                        let mut mid = head.cut(a);
                        let _tail = mid.cut(b);
                        if mid.is_clamped() {
                            *$c = mid;
                        }
                    }
                }
            }};
        }
        match &mut e.curve {
            Curve3D::BSplineCurve(c) if !c.is_clamped() => trim!(c),
            Curve3D::NurbsCurve(c) if !c.is_clamped() => trim!(c),
            _ => {}
        }
        let loose = match &e.curve {
            Curve3D::BSplineCurve(c) => !c.is_clamped(),
            Curve3D::NurbsCurve(c) => !c.is_clamped(),
            Curve3D::PCurve(pc) => match pc.curve().as_ref() {
                Curve2D::BSplineCurve(c) => !c.is_clamped(),
                Curve2D::NurbsCurve(c) => !c.is_clamped(),
                _ => false,
            },
            _ => false,
        };
        if !loose {
            continue;
        }
        let (a, b) = (cs.vertices[e.vertices.0], cs.vertices[e.vertices.1]);
        if (a - b).magnitude2() > 1e-18 {
            e.curve = Curve3D::Line(truck_stepio::r#in::alias::Line(a, b));
        } else {
            lost.insert(ei);
        }
    }
    for (fi, f) in cs.faces.iter_mut().enumerate() {
        let bad = match &f.surface {
            Surface::ElementarySurface(e) => match e.as_ref() {
                ElementarySurface::Plane(p) => {
                    !(finite(p.origin())
                        && p.u_axis().magnitude2().is_finite()
                        && p.v_axis().magnitude2().is_finite())
                }
                other => format!("{other:?}").contains("NaN"),
            },
            Surface::SweptCurve(c) => format!("{c:?}").contains("NaN"),
            Surface::BSplineSurface(b) => !b.control_points().iter().flatten().all(|&p| finite(p)),
            Surface::NurbsSurface(_) => false,
        };
        if f.boundaries
            .iter()
            .flatten()
            .any(|e| lost.contains(&e.index))
        {
            drop.push(fi);
            continue;
        }
        if !bad {
            continue;
        }
        let is_plane = matches!(&f.surface, Surface::ElementarySurface(e) if matches!(e.as_ref(), ElementarySurface::Plane(_)));
        // The outer boundary's corners.
        let pts: Vec<Point3> = f
            .boundaries
            .first()
            .into_iter()
            .flatten()
            .filter_map(|e| {
                let edge = cs.edges.get(e.index)?;
                let v = if e.orientation {
                    edge.vertices.0
                } else {
                    edge.vertices.1
                };
                (v < cs.vertices.len()).then(|| cs.vertices[v])
            })
            .filter(|&p| finite(p))
            .collect();
        // Newell's normal, which follows the loop's turn.
        let mut n = Vector3::new(0.0, 0.0, 0.0);
        for i in 0..pts.len() {
            let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
            n += Vector3::new(
                (a.y - b.y) * (a.z + b.z),
                (a.z - b.z) * (a.x + b.x),
                (a.x - b.x) * (a.y + b.y),
            );
        }
        let far = pts
            .iter()
            .skip(1)
            .map(|&p| p - pts[0])
            .max_by(|a, b| a.magnitude2().total_cmp(&b.magnitude2()));
        match far {
            Some(u) if is_plane && n.magnitude2() > 1e-24 && u.magnitude2() > 1e-24 => {
                let n = n.normalize();
                let u = (u - n * u.dot(n)).normalize();
                let v = n.cross(u);
                let o = pts[0];
                f.surface = Surface::ElementarySurface(Box::new(ElementarySurface::Plane(
                    truck_stepio::r#in::alias::Plane::new(o, o + u, o + v),
                )));
            }
            _ => drop.push(fi),
        }
    }
    for fi in drop.into_iter().rev() {
        cs.faces.remove(fi);
    }
}

/// Adds a face's triangles, leaving out any that stray outside the shell's
/// own bounds (`keep`), which the tessellator sometimes produces.
fn push_polygon(
    out: &mut Mesh,
    poly: &PolygonMesh,
    t: &Xform,
    scale: f64,
    color: [u8; 3],
    keep: ([f64; 3], [f64; 3]),
) {
    let pos = poly.positions();
    let nor = poly.normals();
    // A mesh made here without normals (a spline grid, a thread's band)
    // gets each corner's from the triangles round it, so it shades smooth.
    let smooth: Vec<[f64; 3]> = if nor.is_empty() {
        let mut acc = vec![[0.0f64; 3]; pos.len()];
        for tri in poly.faces().triangle_iter() {
            let (a, b, c) = (pos[tri[0].pos], pos[tri[1].pos], pos[tri[2].pos]);
            let (u, w) = (b - a, c - a);
            let n = [
                u[1] * w[2] - u[2] * w[1],
                u[2] * w[0] - u[0] * w[2],
                u[0] * w[1] - u[1] * w[0],
            ];
            for v in tri.iter() {
                for k in 0..3 {
                    acc[v.pos][k] += n[k];
                }
            }
        }
        acc
    } else {
        Vec::new()
    };
    for tri in poly.faces().triangle_iter() {
        let inside = tri.iter().all(|v| {
            let q = pos[v.pos];
            (0..3).all(|k| q[k] >= keep.0[k] && q[k] <= keep.1[k])
        });
        if !inside {
            continue;
        }
        let i0 = out.positions.len() as u32;
        let p: Vec<[f64; 3]> = tri
            .iter()
            .map(|v| {
                let q = pos[v.pos];
                [q[0], q[1], q[2]]
            })
            .collect();
        let flat = {
            let (a, b, c) = (p[0], p[1], p[2]);
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let w = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            [
                u[1] * w[2] - u[2] * w[1],
                u[2] * w[0] - u[0] * w[2],
                u[0] * w[1] - u[1] * w[0],
            ]
        };
        for (k, v) in tri.iter().enumerate() {
            let n: [f64; 3] = v
                .nor
                .and_then(|i| nor.get(i))
                .map(|n| [n[0], n[1], n[2]])
                .or_else(|| {
                    // Smooth only where the corner's normal is near the
                    // face's own: sharp edges stay sharp.
                    let m = smooth.get(v.pos)?;
                    let (lm, lf) = (
                        (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt(),
                        (flat[0] * flat[0] + flat[1] * flat[1] + flat[2] * flat[2]).sqrt(),
                    );
                    let cos =
                        (m[0] * flat[0] + m[1] * flat[1] + m[2] * flat[2]) / (lm * lf).max(1e-30);
                    (cos > 0.8).then_some(*m)
                })
                .unwrap_or(flat);
            let q = t.apply(p[k]);
            out.positions.push([
                (q[0] * scale) as f32,
                (q[1] * scale) as f32,
                (q[2] * scale) as f32,
            ]);
            let n = t.rotate(n);
            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-12);
            out.normals
                .push([(n[0] / l) as f32, (n[1] / l) as f32, (n[2] / l) as f32]);
            out.colors.push(color);
        }
        out.indices.extend_from_slice(&[i0, i0 + 1, i0 + 2]);
    }
}

// ---- A small reader for the parts of STEP that truck leaves out -----------

struct Entity {
    /// Type name; for a complex entity, every name in it joined by spaces.
    kind: String,
    /// The text inside the outer parentheses.
    args: String,
    /// Every `#n` reference in the arguments, in order.
    refs: Vec<u64>,
}

fn parse_entities(text: &str) -> HashMap<u64, Entity> {
    let mut out = HashMap::new();
    let data = match text.find("DATA;") {
        Some(i) => &text[i + 5..],
        None => text,
    };
    let b = data.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'#' {
            i += 1;
            continue;
        }
        // "#id ="
        let mut j = i + 1;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        let Ok(id) = data[i + 1..j].parse::<u64>() else {
            i = j.max(i + 1);
            continue;
        };
        let mut k = j;
        while k < b.len() && b[k].is_ascii_whitespace() {
            k += 1;
        }
        if k >= b.len() || b[k] != b'=' {
            i = j;
            continue;
        }
        // Find the closing ';' outside strings.
        let start = k + 1;
        let mut e = start;
        let mut quoted = false;
        while e < b.len() {
            match b[e] {
                b'\'' => quoted = !quoted,
                b';' if !quoted => break,
                _ => {}
            }
            e += 1;
        }
        let body = data[start..e.min(b.len())].trim();
        let (kind, args) = if let Some(rest) = body.strip_prefix('(') {
            // Complex entity: names of each part.
            let names: Vec<&str> = split_complex(rest);
            (names.join(" "), rest.to_string())
        } else if let Some(p) = body.find('(') {
            (
                body[..p].trim().to_string(),
                body[p + 1..body.rfind(')').unwrap_or(body.len())].to_string(),
            )
        } else {
            (body.to_string(), String::new())
        };
        let refs = refs_in(&args);
        out.insert(id, Entity { kind, args, refs });
        i = e + 1;
    }
    out
}

/// Names of the parts of a complex entity such as
/// `( REPRESENTATION_RELATIONSHIP(...) SHAPE_REPRESENTATION_RELATIONSHIP() )`.
fn split_complex(s: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let b = s.as_bytes();
    let (mut depth, mut i, mut quoted) = (0, 0, false);
    let mut name_start = None;
    while i < b.len() {
        let c = b[i];
        if quoted {
            if c == b'\'' {
                quoted = false;
            }
        } else if c == b'\'' {
            quoted = true;
        } else if c == b'(' {
            if depth == 0 {
                if let Some(s0) = name_start.take() {
                    names.push(s[s0..i].trim());
                }
            }
            depth += 1;
        } else if c == b')' {
            depth -= 1;
        } else if depth == 0 && (c.is_ascii_alphanumeric() || c == b'_') && name_start.is_none() {
            name_start = Some(i);
        }
        i += 1;
    }
    names
}

fn refs_in(args: &str) -> Vec<u64> {
    let b = args.as_bytes();
    let mut out = Vec::new();
    let mut quoted = false;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\'' => quoted = !quoted,
            b'#' if !quoted => {
                let mut j = i + 1;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                if let Ok(n) = args[i + 1..j].parse() {
                    out.push(n);
                }
                i = j;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// The numbers in an argument list, outside strings and references.
fn numbers_in(args: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut quoted = false;
    let mut cur = String::new();
    let mut after_hash = false;
    for c in args.chars().chain(std::iter::once(',')) {
        if c == '\'' {
            quoted = !quoted;
            continue;
        }
        if quoted {
            continue;
        }
        if c == '#' {
            after_hash = true;
            cur.clear();
            continue;
        }
        if c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'E' | 'e') {
            cur.push(c);
        } else {
            if !after_hash && !cur.is_empty() {
                if let Ok(v) = cur.parse::<f64>() {
                    out.push(v);
                }
            }
            cur.clear();
            after_hash = false;
        }
    }
    out
}

/// Millimetres per file length unit.
fn length_unit(text: &str) -> f64 {
    let t: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    if t.contains("CONVERSION_BASED_UNIT('INCH'") {
        return 25.4;
    }
    if t.contains("CONVERSION_BASED_UNIT('FOOT'") {
        return 304.8;
    }
    // The prefix of the SI length unit: SI_UNIT(.CENTI.,.METRE.).
    let mut rest = t.as_str();
    while let Some(i) = rest.find("SI_UNIT(") {
        rest = &rest[i + 8..];
        let Some(end) = rest.find(')') else { break };
        let args = &rest[..end];
        if let Some(prefix) = args.strip_suffix(",.METRE.") {
            return match prefix {
                ".MILLI." => 1.0,
                ".CENTI." => 10.0,
                ".DECI." => 100.0,
                ".MICRO." => 0.001,
                ".KILO." => 1e6,
                _ => 1000.0,
            };
        }
    }
    1.0
}

#[cfg(test)]
#[test]
fn reads_the_length_unit() {
    assert_eq!(
        length_unit("#1=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.CENTI.,.METRE.));"),
        10.0
    );
    assert_eq!(
        length_unit("( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT( .MILLI., .METRE. ) )"),
        1.0
    );
    assert_eq!(
        length_unit("SI_UNIT($,.RADIAN.) SI_UNIT($,.METRE.)"),
        1000.0
    );
    assert_eq!(length_unit("CONVERSION_BASED_UNIT ( 'INCH', #5 )"), 25.4);
    assert_eq!(length_unit("nothing"), 1.0);
}

/// Colour of each styled item, keyed by the shell or face it applies to.
fn colors(ents: &HashMap<u64, Entity>) -> HashMap<u64, [u8; 3]> {
    let mut out = HashMap::new();
    let mut styled: Vec<(&u64, &Entity)> = ents
        .iter()
        .filter(|(_, e)| e.kind == "STYLED_ITEM" || e.kind == "OVER_RIDING_STYLED_ITEM")
        .collect();
    // Overriding styles win: apply them last.
    styled.sort_by_key(|(id, e)| (e.kind != "STYLED_ITEM", **id));
    for (_, e) in styled {
        let Some(&item) = e.refs.last() else { continue };
        let Some(c) = e.refs[..e.refs.len() - 1]
            .iter()
            .find_map(|&s| find_color(ents, s, 0))
        else {
            continue;
        };
        for target in shells_or_faces(ents, item) {
            out.insert(target, c);
        }
    }
    out
}

fn find_color(ents: &HashMap<u64, Entity>, id: u64, depth: u32) -> Option<[u8; 3]> {
    let e = ents.get(&id)?;
    if depth > 8 || e.kind.contains("CURVE_STYLE") {
        return None;
    }
    if e.kind == "COLOUR_RGB" {
        let n = numbers_in(&e.args);
        if n.len() >= 3 {
            let c = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            return Some([c(n[0]), c(n[1]), c(n[2])]);
        }
    }
    if e.kind == "DRAUGHTING_PRE_DEFINED_COLOUR" {
        let name = e.args.trim().trim_matches('\'').to_ascii_lowercase();
        return Some(match name.as_str() {
            "red" => [220, 40, 40],
            "green" => [40, 180, 60],
            "blue" => [40, 70, 200],
            "yellow" => [230, 210, 40],
            "magenta" => [200, 40, 200],
            "cyan" => [40, 200, 210],
            "black" => [25, 25, 25],
            "white" => [235, 235, 235],
            _ => DEFAULT_COLOR,
        });
    }
    e.refs.iter().find_map(|&r| find_color(ents, r, depth + 1))
}

/// The shells (or single faces) an item stands for.
fn shells_or_faces(ents: &HashMap<u64, Entity>, id: u64) -> Vec<u64> {
    let Some(e) = ents.get(&id) else {
        return Vec::new();
    };
    match e.kind.as_str() {
        "CLOSED_SHELL" | "OPEN_SHELL" | "ADVANCED_FACE" | "FACE_SURFACE" => vec![id],
        "MANIFOLD_SOLID_BREP"
        | "BREP_WITH_VOIDS"
        | "SHELL_BASED_SURFACE_MODEL"
        | "FACETED_BREP" => e
            .refs
            .iter()
            .filter(|r| ents.get(r).is_some_and(|x| x.kind.ends_with("_SHELL")))
            .copied()
            .collect(),
        _ => Vec::new(),
    }
}

// ---- Assembly placement -----------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Xform {
    /// Row-major 3x3 rotation and a translation.
    r: [[f64; 3]; 3],
    t: [f64; 3],
}

const IDENTITY: Xform = Xform {
    r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    t: [0.0; 3],
};

impl Xform {
    fn apply(&self, p: [f64; 3]) -> [f64; 3] {
        let mut q = self.rotate(p);
        for (k, v) in q.iter_mut().enumerate() {
            *v += self.t[k];
        }
        q
    }
    fn rotate(&self, p: [f64; 3]) -> [f64; 3] {
        let r = &self.r;
        [
            r[0][0] * p[0] + r[0][1] * p[1] + r[0][2] * p[2],
            r[1][0] * p[0] + r[1][1] * p[1] + r[1][2] * p[2],
            r[2][0] * p[0] + r[2][1] * p[1] + r[2][2] * p[2],
        ]
    }
    /// self ∘ o: apply o first.
    fn then_after(&self, o: &Xform) -> Xform {
        let mut r = [[0.0; 3]; 3];
        for (i, row) in r.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = (0..3).map(|k| self.r[i][k] * o.r[k][j]).sum();
            }
        }
        Xform {
            r,
            t: self.apply(o.t),
        }
    }
    fn inverse(&self) -> Xform {
        let mut r = [[0.0; 3]; 3];
        for (i, row) in r.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = self.r[j][i];
            }
        }
        let inv = Xform { r, t: [0.0; 3] };
        let t = inv.rotate(self.t);
        Xform {
            r,
            t: [-t[0], -t[1], -t[2]],
        }
    }
}

fn vec3(ents: &HashMap<u64, Entity>, id: Option<&u64>) -> Option<[f64; 3]> {
    let n = numbers_in(&ents.get(id?)?.args);
    (n.len() >= 3).then(|| [n[0], n[1], n[2]])
}

fn axis_placement(ents: &HashMap<u64, Entity>, id: u64) -> Xform {
    let Some(e) = ents.get(&id).filter(|e| e.kind == "AXIS2_PLACEMENT_3D") else {
        return IDENTITY;
    };
    let o = vec3(ents, e.refs.first()).unwrap_or([0.0; 3]);
    let norm = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if l < 1e-12 {
            None
        } else {
            Some([v[0] / l, v[1] / l, v[2] / l])
        }
    };
    let z = vec3(ents, e.refs.get(1))
        .and_then(norm)
        .unwrap_or([0.0, 0.0, 1.0]);
    let xr = vec3(ents, e.refs.get(2))
        .and_then(norm)
        .unwrap_or(if z[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        });
    // x = ref minus its z part, y = z × x.
    let d = xr[0] * z[0] + xr[1] * z[1] + xr[2] * z[2];
    let x = norm([xr[0] - d * z[0], xr[1] - d * z[1], xr[2] - d * z[2]]).unwrap_or([1.0, 0.0, 0.0]);
    let y = [
        z[1] * x[2] - z[2] * x[1],
        z[2] * x[0] - z[0] * x[2],
        z[0] * x[1] - z[1] * x[0],
    ];
    Xform {
        r: [[x[0], y[0], z[0]], [x[1], y[1], z[1]], [x[2], y[2], z[2]]],
        t: o,
    }
}

/// Where each shell sits in the top-level model, once per instance.
fn placements(ents: &HashMap<u64, Entity>) -> HashMap<u64, Vec<Xform>> {
    // Representations joined without a transform share a frame: group them.
    let mut group: HashMap<u64, u64> = HashMap::new();
    fn find(g: &mut HashMap<u64, u64>, x: u64) -> u64 {
        let p = *g.get(&x).unwrap_or(&x);
        if p == x {
            return x;
        }
        let r = find(g, p);
        g.insert(x, r);
        r
    }
    // Which representation is the parent in each relationship with a
    // transform: writers differ, so ask the assembly usage behind it
    // (CONTEXT_DEPENDENT_SHAPE_REPRESENTATION -> NEXT_ASSEMBLY_USAGE_OCCURRENCE
    // relating, related) and the representation of each product definition.
    let mut rep_of_pd: HashMap<u64, Vec<u64>> = HashMap::new();
    for e in ents.values() {
        if e.kind != "SHAPE_DEFINITION_REPRESENTATION" {
            continue;
        }
        let (Some(pds), Some(&rep)) = (e.refs.first().and_then(|r| ents.get(r)), e.refs.get(1))
        else {
            continue;
        };
        if let Some(&pd) = pds.refs.first() {
            rep_of_pd.entry(pd).or_default().push(rep);
        }
    }
    let mut parent_of_rel: HashMap<u64, u64> = HashMap::new();
    for e in ents.values() {
        if e.kind != "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION" {
            continue;
        }
        let (Some(&rel), Some(pds)) = (e.refs.first(), e.refs.get(1).and_then(|r| ents.get(r)))
        else {
            continue;
        };
        let Some(nauo) = pds.refs.first().and_then(|r| ents.get(r)) else {
            continue;
        };
        if let Some(reps) = nauo.refs.first().and_then(|pd| rep_of_pd.get(pd)) {
            for &r in reps {
                parent_of_rel.insert(rel, r);
            }
        }
    }
    // (child, parent, child item, parent item)
    let mut raw: Vec<(u64, u64, u64, u64)> = Vec::new();
    for (&id, e) in ents.iter() {
        if !e.kind.contains("REPRESENTATION_RELATIONSHIP") {
            continue;
        }
        let (Some(&r1), Some(&r2)) = (e.refs.first(), e.refs.get(1)) else {
            continue;
        };
        let items = e
            .refs
            .get(2)
            .and_then(|t| ents.get(t))
            .filter(|t| t.kind == "ITEM_DEFINED_TRANSFORMATION")
            .map(|t| (*t.refs.first().unwrap_or(&0), *t.refs.get(1).unwrap_or(&0)));
        match items {
            Some((i1, i2)) => {
                // Unless the assembly says otherwise, rep_1 is the child.
                if parent_of_rel.get(&id) == Some(&r1) {
                    raw.push((r2, r1, i2, i1));
                } else {
                    raw.push((r1, r2, i1, i2));
                }
            }
            None => {
                let (a, b) = (find(&mut group, r1), find(&mut group, r2));
                if a != b {
                    group.insert(a, b);
                }
            }
        }
    }
    // (child, parent, transform child -> parent)
    let links: Vec<(u64, u64, Xform)> = raw
        .into_iter()
        .map(|(c, p, ci, pi)| {
            let from = axis_placement(ents, ci);
            let to = axis_placement(ents, pi);
            (c, p, to.then_after(&from.inverse()))
        })
        .collect();
    if links.is_empty() {
        return HashMap::new();
    }
    // Shells held by each representation group.
    let mut shells_of: HashMap<u64, Vec<u64>> = HashMap::new();
    let reps: Vec<u64> = ents
        .iter()
        .filter(|(_, e)| e.kind.ends_with("REPRESENTATION") && !e.kind.contains("RELATIONSHIP"))
        .map(|(id, _)| *id)
        .collect();
    for rep in reps {
        let g = find(&mut group, rep);
        let e = &ents[&rep];
        for item in &e.refs {
            let s = shells_or_faces(ents, *item);
            shells_of.entry(g).or_default().extend(s);
        }
    }
    let mut children: HashMap<u64, Vec<(u64, Xform)>> = HashMap::new();
    let mut is_child = HashSet::new();
    for (c, p, x) in &links {
        let (c, p) = (find(&mut group, *c), find(&mut group, *p));
        children.entry(p).or_default().push((c, *x));
        is_child.insert(c);
    }
    let roots: Vec<u64> = children
        .keys()
        .chain(shells_of.keys())
        .copied()
        .filter(|g| !is_child.contains(g))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let mut out: HashMap<u64, Vec<Xform>> = HashMap::new();
    fn walk(
        g: u64,
        x: Xform,
        depth: u32,
        children: &HashMap<u64, Vec<(u64, Xform)>>,
        shells_of: &HashMap<u64, Vec<u64>>,
        out: &mut HashMap<u64, Vec<Xform>>,
    ) {
        if depth > 16 {
            return;
        }
        for s in shells_of.get(&g).into_iter().flatten() {
            out.entry(*s).or_default().push(x);
        }
        for (c, cx) in children.get(&g).into_iter().flatten() {
            walk(*c, x.then_after(cx), depth + 1, children, shells_of, out);
        }
    }
    for r in roots {
        walk(r, IDENTITY, 0, &children, &shells_of, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_entities() {
        let t = "DATA;\n#1=CARTESIAN_POINT('',(1.,2.,3.));\n#2=( A(#1) B('x;y') );\nENDSEC;";
        let e = parse_entities(t);
        assert_eq!(e[&1].kind, "CARTESIAN_POINT");
        assert_eq!(numbers_in(&e[&1].args), vec![1.0, 2.0, 3.0]);
        assert_eq!(e[&2].kind, "A B");
        assert_eq!(e[&2].refs, vec![1]);
    }

    #[test]
    fn inverse_undoes() {
        let a = Xform {
            r: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            t: [1.0, 2.0, 3.0],
        };
        let p = a.inverse().apply(a.apply([4.0, 5.0, 6.0]));
        assert!((p[0] - 4.0).abs() < 1e-9 && (p[1] - 5.0).abs() < 1e-9);
    }
}
