//! HFSS export: a 3D FEM model (`fem3d::Model`) and its setup written as an
//! IronPython script for ANSYS Electronics Desktop (Tools > Run Script),
//! which builds the same model Trace solves, so the two can be compared.
//!
//! - Units are mm. Every solid becomes a box or cylinder; where solids
//!   overlap the later one wins, as in Trace: each solid has the later
//!   solids it touches subtracted (originals kept), and a solid a later box
//!   holds whole is left out. The background (the model's `er`) is a
//!   "Region" box, with every solid subtracted where its sides are open.
//! - Perfect-conductor solids are `pec` (or `copper` with copper loss);
//!   zero-thickness sheets get a Perfect E boundary (or a two-sided finite
//!   conductivity, copper with the model's roughness), grouped by net.
//! - Walls: the outer surface is Perfect E by default in HFSS; radiation
//!   walls get a Radiation boundary, copper walls a finite conductivity,
//!   on the faces found on that side of the box when the script runs.
//! - Wave ports are sheets on the box face, driven modal, one mode (two
//!   for a differential port), Zpi, renormalised to the setup's reference
//!   impedance, de-embedded as in Trace. Each mode has an integration line
//!   from the nearest ground to the signal, which fixes the sign of S.
//!   Lumped ports are sheets with their resistance and a line along the
//!   current. Ports are numbered in Trace's order.
//! - The setup: adaptive at `f_adapt` with Trace's ΔS and passes, first or
//!   second order basis as Trace's, and the sweep (interpolating or
//!   discrete). Set `RUN = True` at the top to also solve and write the
//!   Touchstone file next to the script.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::fem3d::{Fill, Mode, Model, Port, Setup, Shape, Sheet, Solid, Wall};

/// The script, and what the export assumed or could not carry over.
#[derive(Clone, Debug)]
pub struct Export {
    pub script: String,
    pub notes: Vec<String>,
}

/// mm, as an HFSS expression string (Python literal).
fn mm(v: f64) -> String {
    let x = v * 1e3;
    let mut s = format!("{:.6}", if x.abs() < 5e-7 { 0.0 } else { x });
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    format!("\"{s}mm\"")
}

/// A float literal for Python, mm.
fn mmf(v: f64) -> String {
    let s = mm(v);
    s[1..s.len() - 3].to_string()
}

fn pt(p: [f64; 3]) -> String {
    format!("[{}, {}, {}]", mm(p[0]), mm(p[1]), mm(p[2]))
}

/// The two axes of a plane normal to `axis`, in increasing order.
fn plane_axes(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

/// A point (u, v) in the plane `axis` = `at` as x, y, z.
fn lift(axis: usize, at: f64, uv: [f64; 2]) -> [f64; 3] {
    let (a, b) = plane_axes(axis);
    let mut p = [0.0; 3];
    p[axis] = at;
    p[a] = uv[0];
    p[b] = uv[1];
    p
}

fn bbox(shape: &Shape) -> ([f64; 3], [f64; 3]) {
    match *shape {
        Shape::Box { lo, hi } => (
            [lo[0].min(hi[0]), lo[1].min(hi[1]), lo[2].min(hi[2])],
            [lo[0].max(hi[0]), lo[1].max(hi[1]), lo[2].max(hi[2])],
        ),
        Shape::Cyl { axis, c, r, lo, hi } => {
            let (a, b) = plane_axes(axis);
            let (mut l, mut h) = ([0.0; 3], [0.0; 3]);
            l[axis] = lo.min(hi);
            h[axis] = lo.max(hi);
            l[a] = c[0] - r;
            h[a] = c[0] + r;
            l[b] = c[1] - r;
            h[b] = c[1] + r;
            (l, h)
        }
        Shape::Prism {
            axis,
            ref poly,
            lo,
            hi,
        } => {
            let (a, b) = plane_axes(axis);
            let (mut l, mut h) = ([f64::MAX; 3], [f64::MIN; 3]);
            (l[axis], h[axis]) = (lo.min(hi), lo.max(hi));
            for p in poly {
                (l[a], h[a]) = (l[a].min(p[0]), h[a].max(p[0]));
                (l[b], h[b]) = (l[b].min(p[1]), h[b].max(p[1]));
            }
            (l, h)
        }
        Shape::Loft { axis, ref rings } => {
            let (a, b) = plane_axes(axis);
            let (mut l, mut h) = ([f64::MAX; 3], [f64::MIN; 3]);
            for (z, r) in rings {
                for p in r {
                    for (k, x) in [(axis, *z), (a, p[0]), (b, p[1])] {
                        (l[k], h[k]) = (l[k].min(x), h[k].max(x));
                    }
                }
            }
            (l, h)
        }
    }
}

/// Positive-volume overlap of two boxes.
fn overlap(a: &([f64; 3], [f64; 3]), b: &([f64; 3], [f64; 3])) -> bool {
    (0..3).all(|k| a.0[k].max(b.0[k]) < a.1[k].min(b.1[k]) - 1e-12)
}

fn contains(outer: &([f64; 3], [f64; 3]), inner: &([f64; 3], [f64; 3])) -> bool {
    (0..3).all(|k| outer.0[k] <= inner.0[k] + 1e-12 && outer.1[k] >= inner.1[k] - 1e-12)
}

/// Whether these boxes together leave nothing of the box `lo` to `hi`.
fn filled(lo: &[f64; 3], hi: &[f64; 3], by: &[([f64; 3], [f64; 3])]) -> bool {
    let cuts: Vec<Vec<f64>> = (0..3)
        .map(|k| {
            let ends = by.iter().flat_map(|b| [b.0[k], b.1[k]]);
            let mut v: Vec<f64> = ends.chain([lo[k], hi[k]]).collect();
            v.retain(|x| *x >= lo[k] - 1e-9 && *x <= hi[k] + 1e-9);
            v.sort_by(f64::total_cmp);
            v.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
            v.windows(2).map(|w| 0.5 * (w[0] + w[1])).collect()
        })
        .collect();
    cuts[0].iter().all(|&x| {
        cuts[1].iter().all(|&y| {
            cuts[2].iter().all(|&z| {
                let p = [x, y, z];
                by.iter()
                    .any(|b| (0..3).all(|k| p[k] > b.0[k] && p[k] < b.1[k]))
            })
        })
    })
}

/// Whether solid `a` holds the whole of `b`: cutting `a` out of `b` would
/// leave nothing, and HFSS keeps that as a null body it cannot solve.
fn swallows(a: &Shape, b: &Shape) -> bool {
    match (a, b) {
        (Shape::Box { .. }, _) => contains(&bbox(a), &bbox(b)),
        (
            Shape::Cyl { axis, c, r, .. },
            Shape::Cyl {
                axis: ax,
                c: cb,
                r: rb,
                ..
            },
        ) => {
            let (la, lb) = (bbox(a), bbox(b));
            let off = (c[0] - cb[0]).hypot(c[1] - cb[1]);
            axis == ax
                && off + rb <= r + 1e-9
                && la.0[*axis] <= lb.0[*axis] + 1e-9
                && la.1[*axis] >= lb.1[*axis] - 1e-9
        }
        _ => false,
    }
}

/// A polygon approximating a capsule hole (both ends, radius).
fn capsule(a: [f64; 2], b: [f64; 2], r: f64) -> Vec<[f64; 2]> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let th = dy.atan2(dx);
    let seg = 12;
    let mut out = Vec::new();
    // Around b from -90° to +90° of the axis, then around a.
    for (c, start) in [
        (b, th - std::f64::consts::FRAC_PI_2),
        (a, th + std::f64::consts::FRAC_PI_2),
    ] {
        for i in 0..=seg {
            let t = start + std::f64::consts::PI * i as f64 / seg as f64;
            out.push([c[0] + r * t.cos(), c[1] + r * t.sin()]);
        }
    }
    out
}

fn material_name(er: f64, tand: f64) -> String {
    let f = |x: f64, d: usize| format!("{x:.d$}").replace('.', "p").replace('-', "m");
    format!("trace_er{}_tand{}", f(er, 4), f(tand, 5))
}

/// Where a port's signal conductor crosses the port face: the middle of
/// its cut through the face, from the sheets (or failing them the
/// solids) of `net` that reach the face.
fn signal_point(model: &Model, port: &Port, at: f64, net: u32) -> Option<[f64; 3]> {
    let a = port.axis;
    let tol = 1e-9 + 1e-6 * (model.hi[a] - model.lo[a]).abs();
    let mut best: Option<([f64; 3], f64)> = None;
    for s in model.sheets.iter().filter(|s| s.net == net && s.axis != a) {
        // The sheet's in-plane axes; which of them is the port axis.
        let (u, v) = plane_axes(s.axis);
        let (ia, it) = if u == a { (0, 1) } else { (1, 0) };
        let t_axis = if u == a { v } else { u };
        let pts: Vec<[f64; 2]> = match s.disc {
            Some((c, r)) => (0..32)
                .map(|i| {
                    let t = std::f64::consts::TAU * i as f64 / 32.0;
                    [c[0] + r * t.cos(), c[1] + r * t.sin()]
                })
                .collect(),
            None => s.poly.clone(),
        };
        let mut ts: Vec<f64> = Vec::new();
        for i in 0..pts.len() {
            let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
            let (pa, qa) = (p[ia] - at, q[ia] - at);
            if pa.abs() <= tol {
                ts.push(p[it]);
            }
            if (pa < -tol && qa > tol) || (pa > tol && qa < -tol) {
                let f = pa / (pa - qa);
                ts.push(p[it] + f * (q[it] - p[it]));
            }
        }
        // Of a net that meets the face twice, what is on this port.
        let (pu, _) = plane_axes(a);
        let k = usize::from(pu != t_axis);
        let on = |t: &f64| (port.lo[k] - tol..=port.hi[k] + tol).contains(t);
        if ts.iter().any(on) {
            ts.retain(on);
        }
        if ts.is_empty() {
            continue;
        }
        let lo = ts.iter().cloned().fold(f64::INFINITY, f64::min);
        let hi = ts.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let mut p = [0.0; 3];
        p[a] = at;
        p[s.axis] = s.at;
        p[t_axis] = (lo + hi) / 2.0;
        // The widest cut wins (the line, not a stub touching the face).
        if best.is_none_or(|b| hi - lo > b.1) {
            best = Some((p, hi - lo));
        }
    }
    if let Some((p, _)) = best {
        return Some(p);
    }
    for so in &model.solids {
        if so.fill != (Fill::Pec { net }) {
            continue;
        }
        let (lo, hi) = bbox(&so.shape);
        if lo[a] <= at + tol && hi[a] >= at - tol {
            let mut p = [0.0; 3];
            for k in 0..3 {
                p[k] = (lo[k] + hi[k]) / 2.0;
            }
            p[a] = at;
            return Some(p);
        }
    }
    None
}

/// The nearest ground from `p` straight along `k` (either way), inside
/// the port face: ground sheets normal to `k` that cover `p`, ground
/// solids' faces, other nets given as `extra`, and perfect-conductor box
/// walls. The point on it.
fn ground_point(model: &Model, p: [f64; 3], k: usize, grounds: &[u32]) -> Option<[f64; 3]> {
    let mut best: Option<f64> = None;
    let mut take = |z: f64| {
        if (z - p[k]).abs() > 1e-12 && best.is_none_or(|b| (z - p[k]).abs() < (b - p[k]).abs()) {
            best = Some(z);
        }
    };
    let (u, v) = plane_axes(k);
    for s in model
        .sheets
        .iter()
        .filter(|s| s.axis == k && grounds.contains(&s.net))
    {
        let q = [p[u], p[v]];
        let inside = match s.disc {
            Some((c, r)) => (q[0] - c[0]).hypot(q[1] - c[1]) <= r,
            None => point_in(&s.poly, q),
        };
        let in_hole = s.holes.iter().any(|&(a, b, r)| seg_dist(q, a, b) < r);
        if inside && !in_hole {
            take(s.at);
        }
    }
    for so in &model.solids {
        if let Fill::Pec { net } = so.fill {
            if grounds.contains(&net) {
                let (lo, hi) = bbox(&so.shape);
                let covers = (0..3)
                    .filter(|&j| j != k)
                    .all(|j| lo[j] <= p[j] && hi[j] >= p[j]);
                if covers {
                    take(lo[k]);
                    take(hi[k]);
                }
            }
        }
    }
    if model.walls[2 * k] == Wall::Pec {
        take(model.lo[k]);
    }
    if model.walls[2 * k + 1] == Wall::Pec {
        take(model.hi[k]);
    }
    best.map(|z| {
        let mut g = p;
        g[k] = z;
        g
    })
}

fn point_in(poly: &[[f64; 2]], q: [f64; 2]) -> bool {
    let mut inside = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + n - 1) % n]);
        if (a[1] > q[1]) != (b[1] > q[1])
            && q[0] < (b[0] - a[0]) * (q[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
    }
    inside
}

/// Sheets of one plane, those that touch together.
fn apart(sheets: &[Sheet], of: &[usize]) -> Vec<Vec<usize>> {
    const NEAR: f64 = 1e-8;
    let ring = |s: &Sheet| match s.disc {
        Some((c, r)) => (0..32)
            .map(|k| {
                let (y, x) = (f64::from(k) * std::f64::consts::PI / 16.0).sin_cos();
                [c[0] + r * x, c[1] + r * y]
            })
            .collect(),
        None => s.poly.clone(),
    };
    let rings: Vec<Vec<[f64; 2]>> = of.iter().map(|&i| ring(&sheets[i])).collect();
    let side = |a: [f64; 2], b: [f64; 2], q: [f64; 2]| {
        (b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0])
    };
    let edges = |r: &[[f64; 2]]| -> Vec<([f64; 2], [f64; 2])> {
        (0..r.len()).map(|i| (r[i], r[(i + 1) % r.len()])).collect()
    };
    let on = |r: &[[f64; 2]], q: [f64; 2]| {
        point_in(r, q) || edges(r).iter().any(|(a, b)| seg_dist(q, *a, *b) < NEAR)
    };
    let touch = |p: &[[f64; 2]], q: &[[f64; 2]]| {
        let cross = |(a, b): &([f64; 2], [f64; 2]), (c, d): &([f64; 2], [f64; 2])| {
            side(*a, *b, *c) * side(*a, *b, *d) < 0.0 && side(*c, *d, *a) * side(*c, *d, *b) < 0.0
        };
        p.iter().any(|v| on(q, *v))
            || q.iter().any(|v| on(p, *v))
            || (edges(p).iter()).any(|e| edges(q).iter().any(|g| cross(e, g)))
    };
    let mut left: Vec<usize> = (0..of.len()).collect();
    let mut out = Vec::new();
    while !left.is_empty() {
        let mut one = vec![left.remove(0)];
        let mut k = 0;
        while k < one.len() {
            let (with, rest) = (left.iter()).partition(|&&j| touch(&rings[one[k]], &rings[j]));
            left = rest;
            one.extend::<Vec<usize>>(with);
            k += 1;
        }
        one.sort_unstable();
        out.push(one.into_iter().map(|j| of[j]).collect());
    }
    out
}

fn seg_dist(q: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 {
        (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (q[0] - a[0] - t * dx).hypot(q[1] - a[1] - t * dy)
}

/// The part of an integration line HFSS takes: on the port's face and out of
/// the metal. A coax pin's centre is inside the pin, and the nearest ground
/// may be behind the shell or off the face; the stretch kept is the one that
/// ends nearest the signal.
fn in_the_field(model: &Model, port: &Port, g: [f64; 3], p: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    const N: usize = 2000;
    let at = |t: f64| [0, 1, 2].map(|k| g[k] + (p[k] - g[k]) * t);
    let (u, v) = plane_axes(port.axis);
    // A hair inside the model, off the face itself.
    let inward = if port.high { -1e-7 } else { 1e-7 };
    let open = |t: f64| {
        let mut x = at(t);
        if [u, v]
            .iter()
            .enumerate()
            .any(|(i, &k)| x[k] < port.lo[i] - 1e-12 || x[k] > port.hi[i] + 1e-12)
        {
            return false;
        }
        x[port.axis] += inward;
        let held = |s: &Solid| match s.shape {
            Shape::Box { lo, hi } => (0..3).all(|k| x[k] >= lo[k] && x[k] <= hi[k]),
            Shape::Cyl { axis, c, r, lo, hi } => {
                let (a, b) = plane_axes(axis);
                (x[a] - c[0]).hypot(x[b] - c[1]) <= r
                    && x[axis] >= lo.min(hi)
                    && x[axis] <= lo.max(hi)
            }
            Shape::Prism {
                axis,
                ref poly,
                lo,
                hi,
            } => {
                let (a, b) = plane_axes(axis);
                crate::fdtd::point_in(poly, [x[a], x[b]]) && x[axis] >= lo && x[axis] <= hi
            }
            Shape::Loft { axis, ref rings } => {
                let (a, b) = plane_axes(axis);
                crate::fem3d::ring_at(rings, x[axis], 0.0)
                    .is_some_and(|r| crate::fdtd::point_in(&r, [x[a], x[b]]))
            }
        };
        !matches!(
            model.solids.iter().rev().find(|s| held(s)).map(|s| s.fill),
            Some(Fill::Pec { .. })
        )
    };
    let free: Vec<bool> = (0..N).map(|i| open((i as f64 + 0.5) / N as f64)).collect();
    let Some(end) = free.iter().rposition(|&o| o) else {
        return (g, p);
    };
    let start = free[..end].iter().rposition(|&o| !o).map_or(0, |i| i + 1);
    // Each end exactly where the field stops.
    let edge = |mut inside: f64, mut out: f64| {
        for _ in 0..40 {
            let m = (inside + out) / 2.0;
            if open(m) {
                inside = m;
            } else {
                out = m;
            }
        }
        inside
    };
    let mid = |i: usize| (i as f64 + 0.5) / N as f64;
    let from = if start == 0 {
        g
    } else {
        at(edge(mid(start), mid(start - 1)))
    };
    let to = if end + 1 == N {
        p
    } else {
        at(edge(mid(end), mid(end + 1)))
    };
    (from, to)
}

/// The integration line of a quasi-TEM port: from the nearest ground to the
/// signal, across the port face (along the sheet's normal; failing that
/// the other in-face axis).
fn int_line(
    model: &Model,
    port: &Port,
    at: f64,
    signal: u32,
    grounds: &[u32],
) -> Option<([f64; 3], [f64; 3])> {
    let p = signal_point(model, port, at, signal)?;
    let (u, v) = plane_axes(port.axis);
    // Prefer the axis a sheet of the signal lies normal to (z for traces).
    let normal = model
        .sheets
        .iter()
        .find(|s| s.net == signal && s.axis != port.axis)
        .map(|s| s.axis);
    let order: Vec<usize> = match normal {
        Some(n) => vec![n, if n == u { v } else { u }],
        None => vec![v, u],
    };
    for k in order {
        if let Some(g) = ground_point(model, p, k, grounds) {
            return Some(in_the_field(model, port, g, p));
        }
    }
    None
}

/// How a script is written.
#[derive(Clone, Debug)]
pub struct Options {
    /// Solve and export the Touchstone file as soon as the script runs.
    pub run: bool,
    /// The Touchstone file's name, without extension (`.sNp` is added),
    /// written beside the script.
    pub name: String,
    /// Upright inner corners of the model's metal to be rounded.
    pub fillets: Vec<Fillet>,
    /// The last so many lumped ports are resistors of their impedance, not
    /// ports.
    pub parts: usize,
    /// Those parts' ohm, nH and pF (0: not in it), and whether they are
    /// side by side rather than in a row; without, each is a resistor of
    /// its port's ohm.
    pub rlc: Vec<([f64; 3], bool)>,
    /// The copper's thickness where the script gives it one, mm.
    pub copper: f64,
    /// It does: for designs sized as real copper. (So does any with a
    /// second frequency to settle at.)
    pub thick: bool,
}

/// Metal left by a round cutter in an inner corner `at` (x, y; metres): what
/// lies between the corner and the circle about `mid`, from `z` to `z`.
#[derive(Clone, Copy, Debug)]
pub struct Fillet {
    pub at: [f64; 2],
    pub mid: [f64; 2],
    pub z: [f64; 2],
}

impl Default for Options {
    fn default() -> Self {
        Options {
            run: false,
            name: "trace_hfss".into(),
            fillets: Vec::new(),
            parts: 0,
            rlc: Vec::new(),
            copper: 0.035,
            thick: false,
        }
    }
}

/// Boxes of one laminate that lie flush against each other as one: a board
/// of 21 layers with a dozen vias took some 300 cuts otherwise, each a chance
/// for a modeller to fail. (Only neighbours in the list, so what wins where
/// two overlap stays as it was.)
fn merged(of: &[Solid]) -> Vec<Solid> {
    let mut out: Vec<Solid> = Vec::with_capacity(of.len());
    for s in of {
        if let (Some(last), Shape::Box { lo, hi }, Fill::Dielectric { .. }) =
            (out.last_mut(), &s.shape, &s.fill)
        {
            let same = last.fill == s.fill;
            if let (true, Shape::Box { lo: a, hi: b }) = (same, &mut last.shape) {
                let near = |p: f64, q: f64| (p - q).abs() < 1e-9;
                let flush = |k: usize| near(lo[k], a[k]) && near(hi[k], b[k]);
                let on = (0..3).find(|k| {
                    (0..3).all(|i| i == *k || flush(i))
                        && (near(hi[*k], a[*k]) || near(lo[*k], b[*k]))
                });
                if let Some(k) = on {
                    a[k] = a[k].min(lo[k]);
                    b[k] = b[k].max(hi[k]);
                    continue;
                }
            }
        }
        out.push(s.clone());
    }
    out
}

/// The HFSS script for `model` solved as `setup`.
pub fn script(model: &Model, setup: &Setup, title: &str) -> Export {
    script_with(model, setup, title, &Options::default())
}

/// `script`, with its output named and optionally solved straight away.
pub fn script_with(model: &Model, setup: &Setup, title: &str, opt: &Options) -> Export {
    let whole = Model {
        solids: merged(&model.solids),
        ..model.clone()
    };
    let model = &whole;
    let mut notes = Vec::new();
    let mut o = String::new();
    let w = &mut o;
    let _ = writeln!(w, "# -*- coding: utf-8 -*-");
    let _ = writeln!(w, "# {}", title.replace('\n', " "));
    let _ = writeln!(
        w,
        "# Written by Trace {} from its 3D FEM model. Run it in ANSYS Electronics",
        env!("CARGO_PKG_VERSION")
    );
    let _ = writeln!(w, "# Desktop: Tools > Run Script. Units: mm.");
    let _ = writeln!(w, "import os");
    let _ = writeln!(w, "import ScriptEnv");
    let _ = writeln!(w);
    let _ = writeln!(
        w,
        "# True: also solve and write the Touchstone file beside this script."
    );
    let _ = writeln!(w, "RUN = {}", if opt.run { "True" } else { "False" });
    let _ = writeln!(w);
    let _ = writeln!(w, "ScriptEnv.Initialize(\"Ansoft.ElectronicsDesktop\")");
    let _ = writeln!(w, "oDesktop.RestoreWindow()");
    let _ = writeln!(w, "oProject = oDesktop.NewProject()");
    let _ = writeln!(
        w,
        "oProject.InsertDesign(\"HFSS\", \"Trace\", \"DrivenModal\", \"\")"
    );
    let _ = writeln!(w, "oDesign = oProject.SetActiveDesign(\"Trace\")");
    let _ = writeln!(w, "oEditor = oDesign.SetActiveEditor(\"3D Modeler\")");
    let _ = writeln!(
        w,
        "oEditor.SetModelUnits([\"NAME:Units Parameter\", \"Units:=\", \"mm\", \"Rescale:=\", False])"
    );
    let _ = writeln!(w, "oDefs = oProject.GetDefinitionManager()");
    let _ = writeln!(w, "oBnd = oDesign.GetModule(\"BoundarySetup\")");
    let _ = writeln!(w, "oAna = oDesign.GetModule(\"AnalysisSetup\")");
    w.push_str(PY_HELPERS);
    let _ = writeln!(w);

    // Materials.
    let mut mats: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    let bg = if (model.er - 1.0).abs() < 1e-9 {
        "vacuum".to_string()
    } else {
        let n = material_name(model.er, 0.0);
        mats.insert(n.clone(), (model.er, 0.0));
        n
    };
    for s in &model.solids {
        if let Fill::Dielectric { er, tand } = s.fill {
            if (er - 1.0).abs() > 1e-9 || tand > 0.0 {
                mats.insert(material_name(er, tand), (er, tand));
            }
        }
    }
    let _ = writeln!(w, "# Materials");
    for (n, (er, tand)) in &mats {
        // Wideband laminates: Djordjevic-Sarkar in Freq, through the values
        // given at spec_ghz (as Trace solves them).
        match model
            .spec_ghz
            .filter(|g| *g > 0.0 && *er > 1.0 && *tand > 0.0)
        {
            Some(g) => {
                let (e, t) =
                    crate::dielectric::DjordjevicSarkar::fit(*er, *tand, g * 1e9).hfss_exprs();
                let _ = writeln!(w, "# er {er}, tand {tand} at {g} GHz, Djordjevic-Sarkar");
                let _ = writeln!(w, "material(\"{n}\", \"{e}\", \"{t}\")");
            }
            None => {
                let _ = writeln!(w, "material(\"{n}\", {er}, {tand})");
            }
        }
    }
    let _ = writeln!(w);

    // Solids, later wins.
    let boxes: Vec<_> = model.solids.iter().map(|s| bbox(&s.shape)).collect();
    let skip: Vec<bool> = (0..model.solids.len())
        .map(|i| {
            (i + 1..model.solids.len())
                .any(|j| swallows(&model.solids[j].shape, &model.solids[i].shape))
        })
        .collect();
    let (blo, bhi) = (model.lo, model.hi);
    // Readable names: what each solid is, numbered by kind.
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    let names: Vec<String> = model
        .solids
        .iter()
        .map(|s| {
            let kind = solid_kind(s);
            let n = count.entry(kind).or_insert(0);
            *n += 1;
            format!("{kind}{n}")
        })
        .collect();
    let pec_mat = if model.copper.is_some() {
        "copper"
    } else {
        "pec"
    };
    let _ = writeln!(w, "# Solids (where they overlap, the later one wins)");
    let mut outside = 0;
    for (i, s) in model.solids.iter().enumerate() {
        if skip[i] {
            continue;
        }
        let (lo, hi) = boxes[i];
        if (0..3).any(|k| lo[k] < blo[k] - 1e-9 || hi[k] > bhi[k] + 1e-9) {
            outside += 1;
        }
        let (mat, solve) = match s.fill {
            Fill::Dielectric { er, tand } => {
                if (er - 1.0).abs() < 1e-9 && tand == 0.0 {
                    ("vacuum".to_string(), true)
                } else {
                    (material_name(er, tand), true)
                }
            }
            Fill::Pec { .. } => (pec_mat.to_string(), false),
        };
        let solve = if solve { "True" } else { "False" };
        let (col, tr) = look(s);
        match s.shape {
            Shape::Box { .. } => {
                let _ = writeln!(
                    w,
                    "box(\"{}\", {}, {}, \"{mat}\", {solve}, \"{col}\", {tr})",
                    names[i],
                    pt(lo),
                    pt([hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]])
                );
            }
            Shape::Cyl {
                axis,
                c,
                r,
                lo: a0,
                hi: a1,
            } => {
                let base = lift(axis, a0.min(a1), c);
                let _ = writeln!(
                    w,
                    "cyl(\"{}\", \"{}\", {}, {}, {}, \"{mat}\", {solve}, \"{col}\", {tr})",
                    names[i],
                    ["X", "Y", "Z"][axis],
                    pt(base),
                    mm(r),
                    mm((a1 - a0).abs())
                );
            }
            Shape::Prism {
                axis,
                ref poly,
                lo: a0,
                hi: a1,
            } => {
                let pts: Vec<String> = poly.iter().map(|p| pt(lift(axis, a0, *p))).collect();
                let mut by = [0.0; 3];
                by[axis] = a1 - a0;
                let _ = writeln!(
                    w,
                    "prism(\"{}\", [{}], {}, \"{mat}\", {solve}, \"{col}\", {tr})",
                    names[i],
                    pts.join(", "),
                    pt(by)
                );
            }
            Shape::Loft { axis, ref rings } => {
                let list: Vec<String> =
                    (rings.iter()).map(|(z, r)| poly_pts(axis, *z, r)).collect();
                let _ = writeln!(
                    w,
                    "loft(\"{}\", [{}], \"{mat}\", {solve}, \"{col}\", {tr})",
                    names[i],
                    list.join(",\n    ")
                );
            }
        }
    }
    if outside > 0 {
        notes.push(format!(
            "{outside} solid(s) reach past the model box: HFSS solves them where they lie, Trace only inside the box"
        ));
    }
    for i in 0..model.solids.len() {
        if skip[i] {
            continue;
        }
        let tools: Vec<&str> = (i + 1..model.solids.len())
            .filter(|&j| !skip[j] && overlap(&boxes[i], &boxes[j]))
            .map(|j| names[j].as_str())
            .collect();
        if !tools.is_empty() {
            let _ = writeln!(w, "subtract(\"{}\", {:?})", names[i], tools);
        }
    }
    if !opt.fillets.is_empty() {
        let _ = writeln!(w, "# Corners as a round cutter leaves them");
    }
    for (i, f) in opt.fillets.iter().enumerate() {
        let (n, r, h) = (i + 1, (f.at[0] - f.mid[0]).abs(), f.z[1] - f.z[0]);
        let lo = [f.at[0].min(f.mid[0]), f.at[1].min(f.mid[1]), f.z[0]];
        let _ = writeln!(
            w,
            "box(\"Corner{n}\", {}, {}, \"{pec_mat}\", False, \"(255 128 0)\", 0)\ncyl(\"Cut{n}\", \"Z\", {}, {}, {}, \"{pec_mat}\", False)\nsubtract(\"Corner{n}\", [\"Cut{n}\"], False)",
            pt(lo),
            pt([r, r, h]),
            pt([f.mid[0], f.mid[1], f.z[0]]),
            mm(r),
            mm(h)
        );
    }
    let kept: Vec<&str> = (0..model.solids.len())
        .filter(|&i| !skip[i])
        .map(|i| names[i].as_str())
        .collect();
    // A laminate that fills the box (a stripline's) leaves no air: two
    // bodies in one place, and HFSS takes one of them, perhaps the lossless.
    let laid: Vec<([f64; 3], [f64; 3])> = (0..model.solids.len())
        .filter(|&i| !skip[i] && matches!(model.solids[i].fill, Fill::Dielectric { .. }))
        .filter(|&i| matches!(model.solids[i].shape, Shape::Box { .. }))
        .map(|i| boxes[i])
        .collect();
    let full = filled(&blo, &bhi, &laid);
    if !full {
        let _ = writeln!(
            w,
            "box(\"Region\", {}, {}, \"{bg}\", True, \"{AIR}\", 0.95)",
            pt(blo),
            pt([bhi[0] - blo[0], bhi[1] - blo[1], bhi[2] - blo[2]])
        );
    }
    // HFSS leaves out of a body whatever lies wholly inside it, so a closed
    // box needs no cut: cutting dozens of abutting solids out at once can
    // fail in its modeler. Open sides are cut, for their faces' sake; if
    // that fails, the box is put back whole.
    let closed = model.walls.iter().all(|x| *x == Wall::Pec);
    if !full && !kept.is_empty() && (!closed || outside > 0) {
        let _ = writeln!(w, "subtract(\"Region\", {kept:?})");
        let _ = writeln!(
            w,
            "if not there(\"Region\"):\n    box(\"Region\", {}, {}, \"{bg}\", True, \"{AIR}\", 0.95)",
            pt(blo),
            pt([bhi[0] - blo[0], bhi[1] - blo[1], bhi[2] - blo[2]])
        );
    }
    let _ = writeln!(w);

    // Sheets, grouped by net.
    // A filter's loss counts: HFSS gives a strip without thickness nearly
    // twice the loss of a real one.
    let thick =
        (opt.thick || !setup.also.is_empty()) && model.copper.is_some() && !model.sheets.is_empty();
    if thick {
        let _ = writeln!(
            w,
            "# Copper: drawn as sheets, then given its thickness\n# (mm; 0 leaves sheets, which lose too much in HFSS)\nCOPPER = {}",
            opt.copper
        );
    } else {
        let _ = writeln!(w, "# Copper sheets (zero thickness)");
    }
    let mut by_net: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    // And by the plane they lie in.
    let mut planes: BTreeMap<(u32, usize, i64), Vec<usize>> = BTreeMap::new();
    let mut sheet_names = Vec::new();
    for (i, s) in model.sheets.iter().enumerate() {
        let name = if s.net == 0 {
            format!("Ground{}", i + 1)
        } else {
            format!("Copper{}_net{}", i + 1, s.net)
        };
        write_sheet(w, &name, s);
        planes
            .entry((s.net, s.axis, (s.at * 1e9).round() as i64))
            .or_default()
            .push(i);
        sheet_names.push(name.clone());
        by_net.entry(s.net).or_default().push(name);
    }
    for (net, objs) in &by_net {
        match model.copper {
            Some(c) if thick => {
                // One body each: HFSS gives no thickness to sheets that are
                // united and lie apart.
                let bodies = (planes.iter())
                    .filter(|(p, _)| p.0 == *net)
                    .flat_map(|(p, of)| apart(&model.sheets, of).into_iter().map(move |o| (p, o)));
                for (k, ((_, axis, at), of)) in bodies.enumerate() {
                    let objs: Vec<&str> = of.iter().map(|&i| sheet_names[i].as_str()).collect();
                    // Up, out of the laminate below. On the box's own face it
                    // stays a sheet: thickness would eat the laminate.
                    let on_wall = [blo[*axis], bhi[*axis]]
                        .iter()
                        .any(|w| (*at as f64 * 1e-9 - w).abs() < 1e-6);
                    let mut sign = i32::from(!on_wall);
                    // The solids it cuts into: those its slab overlaps.
                    let (u, v) = plane_axes(*axis);
                    let at = *at as f64 * 1e-9;
                    let slab = |sign: i32| -> Vec<_> {
                        let end = at + f64::from(sign) * opt.copper * 1e-3;
                        of.iter()
                            .map(|&i| &model.sheets[i])
                            .map(|s| {
                                let pts = match s.disc {
                                    Some((c, r)) => {
                                        vec![[c[0] - r, c[1] - r], [c[0] + r, c[1] + r]]
                                    }
                                    None => s.poly.clone(),
                                };
                                let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
                                (lo[*axis], hi[*axis]) = (at.min(end), at.max(end));
                                for p in pts {
                                    for (k, x) in [(u, p[0]), (v, p[1])] {
                                        lo[k] = lo[k].min(x);
                                        hi[k] = hi[k].max(x);
                                    }
                                }
                                (lo, hi)
                            })
                            .collect()
                    };
                    let into = |slabs: &[_]| -> Vec<usize> {
                        (0..model.solids.len())
                            .filter(|&i| !skip[i] && slabs.iter().any(|b| overlap(&boxes[i], b)))
                            .collect()
                    };
                    let mut hit = into(&slab(sign));
                    // A ground under the laminate grows down, out of it.
                    if sign > 0 && !hit.is_empty() && into(&slab(-1)).is_empty() {
                        (sign, hit) = (-1, Vec::new());
                    }
                    let cut: Vec<&str> = (hit.into_iter()).map(|i| names[i].as_str()).collect();
                    let _ = writeln!(
                        w,
                        "step(\"copper {net}\", lambda: copper(\"Cu_net{net}{}\", {objs:?}, {axis}, {sign}, \"{}um\", {cut:?}))",
                        if k == 0 { String::new() } else { format!("_{}", k + 1) },
                        c.rough_um
                    );
                }
            }
            Some(c) => {
                let _ = writeln!(
                    w,
                    "oBnd.AssignFiniteCond([\"NAME:Cu_net{net}\", \"Objects:=\", {objs:?}, \"UseMaterial:=\", True, \"Material:=\", \"copper\", \"UseThickness:=\", False, \"Roughness:=\", \"{}um\", \"InfGroundPlane:=\", False, \"IsTwoSided:=\", True, \"IsInternal:=\", True])",
                    c.rough_um
                );
            }
            None => {
                let _ = writeln!(
                    w,
                    "oBnd.AssignPerfectE([\"NAME:PerfE_net{net}\", \"Objects:=\", {objs:?}, \"InfGroundPlane:=\", False])"
                );
            }
        }
    }
    if model.copper.is_some() && !model.sheets.is_empty() {
        notes.push(
            "copper roughness goes to HFSS's Groisse model; Trace uses Hammerstad, so the loss differs a little"
                .into(),
        );
    }
    let _ = writeln!(w);

    // Walls.
    let _ = writeln!(
        w,
        "# Walls (the outer surface is Perfect E unless set here)"
    );
    let side = ["xlo", "xhi", "ylo", "yhi", "zlo", "zhi"];
    for f in 0..6 {
        let (k, at) = (f / 2, if f % 2 == 0 { blo[f / 2] } else { bhi[f / 2] });
        match model.walls[f] {
            // A PML: HFSS's radiation boundary on the box face (the
            // layer's space is plain air there).
            Wall::Radiation | Wall::Pml(_) => {
                let _ = writeln!(
                    w,
                    "oBnd.AssignRadiation([\"NAME:Rad_{}\", \"Faces:=\", faces_on({k}, {}), \"IsFssReference:=\", False, \"IsForPML:=\", False])",
                    side[f],
                    mmf(at)
                );
            }
            Wall::Magnetic => {
                let _ = writeln!(
                    w,
                    "oBnd.AssignPerfectH([\"NAME:PerfH_{}\", \"Faces:=\", faces_on({k}, {})])",
                    side[f],
                    mmf(at)
                );
            }
            Wall::Pec => {
                if let Some(c) = model.copper.filter(|c| c.walls[f]) {
                    let _ = writeln!(
                        w,
                        "oBnd.AssignFiniteCond([\"NAME:Cu_{}\", \"Faces:=\", faces_on({k}, {}), \"UseMaterial:=\", True, \"Material:=\", \"copper\", \"UseThickness:=\", False, \"Roughness:=\", \"{}um\", \"InfGroundPlane:=\", False, \"IsTwoSided:=\", False, \"IsInternal:=\", False])",
                        side[f],
                        mmf(at),
                        c.rough_um
                    );
                }
            }
        }
    }
    if model.walls.iter().any(|w| w.pml() > 0.0) {
        notes.push(
            "Trace's PML walls: HFSS gets a radiation boundary on the box face, the PML's space as air (more air than Trace's, as HFSS wants about lambda/4)"
                .into(),
        );
    }
    let _ = writeln!(w);

    // Ports.
    let zref = setup.z_ref;
    let renorm = |w: &mut String| match zref {
        Some(z) => {
            let _ = write!(w, "\"CharImp:=\", \"Zpi\", \"RenormImp:=\", \"{z}ohm\"");
        }
        None => {
            let _ = write!(w, "\"CharImp:=\", \"Zpi\"");
        }
    };
    let renorm_all = if zref.is_some() { "True" } else { "False" };
    // Ground: net 0, and for a single-ended port every net it does not drive.
    let _ = writeln!(w, "# Ports (numbered in Trace's order)");
    let mut idx = 0;
    for p in &model.ports {
        idx += 1;
        let at = if p.high { bhi[p.axis] } else { blo[p.axis] };
        let face = format!("Port{idx}_{}", py_name(&p.name));
        let rect = vec![p.lo, [p.hi[0], p.lo[1]], p.hi, [p.lo[0], p.hi[1]]];
        let _ = writeln!(
            w,
            "poly(\"{face}\", {}, \"{PORT}\", 0.3)",
            poly_pts(p.axis, at, &rect)
        );
        let lines: Vec<Option<([f64; 3], [f64; 3])>> = match p.mode {
            Mode::Tem { signal } => {
                let mut l = int_line(model, p, at, signal, &[0]);
                // From above it ends on the copper, not inside it.
                if let Some((from, to)) = l.as_mut().filter(|_| thick) {
                    for k in 0..3 {
                        let t = opt.copper * 1e-3;
                        // Is there laminate just past the copper, that way?
                        let laminate = |d: f64| {
                            let mut q = *to;
                            q[k] += d;
                            boxes.iter().any(|(lo, hi)| {
                                (0..3).all(|i| q[i] >= lo[i] - 1e-9 && q[i] <= hi[i] + 1e-9)
                            })
                        };
                        if from[k] > to[k] + t {
                            to[k] += t;
                        } else if from[k] < to[k] - t && laminate(t) && !laminate(-t) {
                            // On the board's lower face it grows down.
                            to[k] -= t;
                        }
                    }
                }
                vec![l]
            }
            Mode::Diff { plus, minus } => {
                let odd = match (
                    signal_point(model, p, at, minus),
                    signal_point(model, p, at, plus),
                ) {
                    (Some(a), Some(b)) => Some(in_the_field(model, p, a, b)),
                    _ => None,
                };
                vec![odd, int_line(model, p, at, plus, &[0])]
            }
            Mode::Te10 => {
                // Across the short side of the port, through its middle.
                let (u, v) = plane_axes(p.axis);
                let (du, dv) = (p.hi[0] - p.lo[0], p.hi[1] - p.lo[1]);
                let mid = [(p.lo[0] + p.hi[0]) / 2.0, (p.lo[1] + p.hi[1]) / 2.0];
                let (mut a, mut b) = ([0.0; 3], [0.0; 3]);
                a[p.axis] = at;
                b[p.axis] = at;
                if du >= dv {
                    a[u] = mid[0];
                    b[u] = mid[0];
                    a[v] = p.lo[1];
                    b[v] = p.hi[1];
                } else {
                    a[v] = mid[1];
                    b[v] = mid[1];
                    a[u] = p.lo[0];
                    b[u] = p.hi[0];
                }
                vec![Some((a, b))]
            }
        };
        let _ = write!(
            w,
            "oBnd.AssignWavePort([\"NAME:{idx}_{}\", \"Objects:=\", [\"{face}\"], \"NumModes:=\", {}, \"RenormalizeAllTerminals:=\", {renorm_all}, \"UseLineModeAlignment:=\", False, \"DoDeembed:=\", {}, \"DeembedDist:=\", {}, [\"NAME:Modes\"",
            py_name(&p.name),
            lines.len(),
            if p.deembed != 0.0 { "True" } else { "False" },
            mm(p.deembed)
        );
        for (m, l) in lines.iter().enumerate() {
            let _ = write!(w, ", [\"NAME:Mode{}\", \"ModeNum:=\", {}, ", m + 1, m + 1);
            match l {
                Some((a, b)) => {
                    let _ = write!(
                        w,
                        "\"UseIntLine:=\", True, [\"NAME:IntLine\", \"Start:=\", {}, \"End:=\", {}], ",
                        pt(*a),
                        pt(*b)
                    );
                }
                None => {
                    notes.push(format!(
                        "port {}: no integration line found (no conductor of its net reaches the face); set one in HFSS for the sign of S",
                        p.name
                    ));
                    let _ = write!(w, "\"UseIntLine:=\", False, ");
                }
            }
            let _ = write!(w, "\"AlignmentGroup:=\", 0, ");
            renorm(w);
            w.push(']');
        }
        let _ = writeln!(
            w,
            "], \"ShowReporterFilter:=\", False, \"ReporterFilter:=\", [True], \"UseAnalyticAlignment:=\", False])"
        );
        if matches!(p.mode, Mode::Diff { .. }) {
            notes.push(format!(
                "port {}: two modes; check mode 1 is the odd mode (its line runs minus to plus): Trace's S is that mode",
                p.name
            ));
        }
        if p.passive {
            notes.push(format!(
                "port {} is a matched termination in Trace (not in S); HFSS adds it to S: terminate it in 50 ohm or drop its rows",
                p.name
            ));
        }
    }
    let ports = model.lumped.len() - opt.parts.min(model.lumped.len());
    for (li, l) in model.lumped.iter().enumerate() {
        idx += 1;
        let face = format!("Port{idx}_{}", py_name(&l.name));
        let rect = vec![l.lo, [l.hi[0], l.lo[1]], l.hi, [l.lo[0], l.hi[1]]];
        let _ = writeln!(
            w,
            "poly(\"{face}\", {}, \"{PORT}\", 0.3)",
            poly_pts(l.axis, l.z, &rect)
        );
        // The integration line along the current, across the middle.
        let (u, v) = plane_axes(l.axis);
        let d = l.dir.min(1);
        let (ga, go) = if d == 0 { (u, v) } else { (v, u) };
        let (mut a, mut b) = ([0.0; 3], [0.0; 3]);
        a[l.axis] = l.z;
        b[l.axis] = l.z;
        a[ga] = l.lo[d];
        b[ga] = l.hi[d];
        a[go] = (l.lo[1 - d] + l.hi[1 - d]) / 2.0;
        b[go] = a[go];
        if li >= ports {
            let ([r, l_nh, c_pf], beside) =
                (opt.rlc.get(li - ports).copied()).unwrap_or(([l.r, 0.0, 0.0], true));
            // ("Series" is taken without a word, for "Parallel".)
            let kind = if beside { "Parallel" } else { "Serial" };
            let py = |v: f64| if v > 0.0 { "True" } else { "False" };
            let _ = write!(
                w,
                "oBnd.AssignLumpedRLC([\"NAME:{}\", \"Objects:=\", [\"{face}\"], [\"NAME:CurrentLine\", \"Start:=\", {}, \"End:=\", {}], \"RLC Type:=\", \"{kind}\", \"UseResist:=\", {}",
                py_name(&l.name),
                pt(a),
                pt(b),
                py(r)
            );
            for (on, name, unit, v) in [
                ("", "Resistance", "ohm", r),
                ("UseInduct", "Inductance", "nH", l_nh),
                ("UseCap", "Capacitance", "pF", c_pf),
            ] {
                if !on.is_empty() {
                    let _ = write!(w, ", \"{on}:=\", {}", py(v));
                }
                if v > 0.0 {
                    let _ = write!(w, ", \"{name}:=\", \"{v}{unit}\"");
                }
            }
            let _ = writeln!(w, "])");
            continue;
        }
        let _ = write!(
            w,
            "oBnd.AssignLumpedPort([\"NAME:{idx}_{}\", \"Objects:=\", [\"{face}\"], \"RenormalizeAllTerminals:=\", {renorm_all}, \"DoDeembed:=\", False, [\"NAME:Modes\", [\"NAME:Mode1\", \"ModeNum:=\", 1, \"UseIntLine:=\", True, [\"NAME:IntLine\", \"Start:=\", {}, \"End:=\", {}], \"AlignmentGroup:=\", 0, ",
            py_name(&l.name),
            pt(a),
            pt(b)
        );
        renorm(w);
        let _ = writeln!(
            w,
            "]], \"ShowReporterFilter:=\", False, \"ReporterFilter:=\", [True], \"Impedance:=\", \"{}ohm\"])",
            l.r
        );
    }
    if !setup.loads.is_empty() {
        notes.push(
            "the parts' values are loads on their lumped ports in Trace; in HFSS, terminate those ports in the circuit or post-processing"
                .into(),
        );
    }
    let _ = writeln!(w);

    // Setup and sweep.
    // HFSS's own default whatever Trace solves with: its zero-order elements
    // stop on a mesh far too coarse for a match of 20 dB.
    let basis = 1;
    let _ = writeln!(w, "# Adaptive setup and sweep");
    // A filter: settled at several frequencies, twice over, and not before
    // a few passes; else at the one.
    let single = format!(
        "\"SolveType:=\", \"Single\", \"Frequency:=\", \"{}GHz\", \"MaxDeltaS:=\", {}",
        setup.f_adapt, setup.delta_s
    );
    let sharp = !setup.also.is_empty();
    // Fine enough from the start to hold every resonance.
    // (A model too big for it is also refined with more care: thirty percent
    // a pass, six times over, filled the memory.)
    let top = setup.also.iter().copied().fold(setup.f_adapt, f64::max);
    let er = (model.solids.iter())
        .filter_map(|s| match s.fill {
            Fill::Dielectric { er, .. } => Some(er),
            _ => None,
        })
        .fold(model.er, f64::max);
    let most = 299.792 / top / er.sqrt() / 8.0;
    // It holds in the air too: of a half-metre horn at 6 GHz that asked
    // for ten million tetrahedra, and HFSS never got out of the mesher.
    let room: f64 = (0..3).map(|i| (model.hi[i] - model.lo[i]) * 1e3).product();
    let cells = room * 6.0 * 2f64.sqrt() / most.powi(3);
    let big = cells > MESH_MOST;
    let insert = |how: &str| {
        format!(
            "oAna.InsertSetup(\"HfssDriven\", [\"NAME:Setup1\", {how}, \"UseMatrixConv:=\", False, \"MaximumPasses:=\", {}, \"MinimumPasses:=\", {}, \"MinimumConvergedPasses:=\", {}, \"PercentRefinement:=\", {}, \"IsEnabled:=\", True, \"BasisOrder:=\", {basis}, \"DoLambdaRefine:=\", True, \"DoMaterialLambda:=\", True, \"SetLambdaTarget:=\", False, \"Target:=\", 0.3333, \"UseMaxTetIncrease:=\", False, \"PortAccuracy:=\", 2, \"UseABCOnPort:=\", False, \"SetPortMinMaxTri:=\", False, \"EnableSolverDomains:=\", False, \"SaveRadFieldsOnly:=\", False, \"SaveAnyFields:=\", True, \"NoAdditionalRefinementOnImport:=\", False])",
            if sharp && !big { setup.max_passes.max(20) } else { setup.max_passes },
            if sharp && !big { setup.min_passes.max(6) } else { setup.min_passes.max(if sharp { 3 } else { 1 }) },
            if sharp { 2 } else { 1 },
            (setup.refine * 100.0).round().max(1.0)
        )
    };
    if sharp {
        if !big {
            let _ = writeln!(
                w,
                "step(\"mesh length\", lambda: oDesign.GetModule(\"MeshSetup\").AssignLengthOp([\"NAME:Fine\", \"RefineInside:=\", True, \"Enabled:=\", True, \"Objects:=\", FILLED, \"RestrictElem:=\", False, \"NumMaxElem:=\", \"1000\", \"RestrictLength:=\", True, \"MaxLength:=\", \"{most:.3}mm\"]))"
            );
        }
        let mut at: Vec<f64> = setup.also.clone();
        at.push(setup.f_adapt);
        at.sort_by(f64::total_cmp);
        at.dedup();
        let list: String = at
            .iter()
            .map(|f| format!(", \"{f:.6}GHz:=\", [{}]", setup.delta_s))
            .collect();
        let multi = format!(
            "\"SolveType:=\", \"MultiFrequency\", [\"NAME:MultipleAdaptiveFreqsSetup\"{list}]"
        );
        // Older versions know only the single one.
        let _ = writeln!(w, "try:\n    {}", insert(&multi));
        let _ = writeln!(
            w,
            "except Exception:\n    step(\"analysis setup Setup1\", lambda: {})",
            insert(&single)
        );
    } else {
        let _ = writeln!(w, "{}", insert(&single));
    }
    let mut sweep: Vec<f64> = setup.sweep.iter().cloned().filter(|f| *f > 0.0).collect();
    sweep.sort_by(|a, b| a.total_cmp(b));
    sweep.dedup();
    let dc = setup.sweep.iter().any(|f| *f <= 0.0);
    let mut sweep_name = "LastAdaptive".to_string();
    if !sweep.is_empty() {
        let n = sweep.len();
        let even = n > 2 && {
            let d = (sweep[n - 1] - sweep[0]) / (n - 1) as f64;
            sweep
                .iter()
                .enumerate()
                .all(|(i, f)| (f - (sweep[0] + d * i as f64)).abs() < 1e-6 * sweep[n - 1])
        };
        let interp = setup.interp_tol > 0.0;
        // An interpolating sweep costs HFSS little per point: a fine one.
        let count = if interp && n > 2 { n.max(1001) } else { n };
        // (Which takes no list of points.)
        let range = if even || n <= 2 || interp {
            format!(
                "\"RangeType:=\", \"LinearCount\", \"RangeStart:=\", \"{}GHz\", \"RangeEnd:=\", \"{}GHz\", \"RangeCount:=\", {count}",
                sweep[0],
                sweep[n - 1]
            )
        } else {
            let list: Vec<String> = sweep.iter().map(|f| format!("\"{f}GHz\"")).collect();
            format!(
                "\"RangeType:=\", \"SinglePoints\", \"RangeStart:=\", \"{}GHz\", \"RangeEnd:=\", \"{}GHz\", [\"NAME:SweepRanges\"{}]",
                sweep[0],
                sweep[n - 1],
                list.iter()
                    .map(|f| format!(", [\"NAME:Subrange\", \"RangeType:=\", \"SinglePoints\", \"RangeStart:=\", {f}, \"RangeEnd:=\", {f}]"))
                    .collect::<String>()
            )
        };
        let kind = if interp {
            format!(
                "\"Type:=\", \"Interpolating\", \"InterpTolerance:=\", {}, \"InterpMaxSolns:=\", {}, \"InterpMinSolns:=\", 0, \"InterpMinSubranges:=\", 1, \"ExtrapToDC:=\", {}, \"InterpUseS:=\", True, \"InterpUsePortImped:=\", False, \"InterpUsePropConst:=\", True, \"UseDerivativeConvergence:=\", False, \"InterpDerivTolerance:=\", 0.2, \"UseFullBasis:=\", True, \"EnforcePassivity:=\", True, \"PassivityErrorTolerance:=\", 0.0001",
                (setup.interp_tol * 100.0).max(0.1),
                setup.interp_max.max(50),
                if dc { "True" } else { "False" }
            )
        } else {
            "\"Type:=\", \"Discrete\"".to_string()
        };
        let _ = writeln!(
            w,
            "oAna.InsertFrequencySweep(\"Setup1\", [\"NAME:Sweep1\", \"IsEnabled:=\", True, {range}, {kind}, \"SaveFields:=\", False, \"SaveRadFields:=\", False])"
        );
        sweep_name = "Sweep1".into();
        if dc && !interp {
            notes.push("a discrete sweep cannot solve DC: the 0 GHz point is left out".into());
        }
    }
    if model.walls.iter().any(|x| x.is_open()) {
        let _ = writeln!(
            w,
            "
# Far field (open walls): a 2 degree sphere"
        );
        let _ = writeln!(
            w,
            "oDesign.GetModule(\"RadField\").InsertInfiniteSphereSetup([\"NAME:Infinite Sphere1\", \"UseCustomRadiationSurface:=\", False, \"CSDefinition:=\", \"Theta-Phi\", \"Polarization:=\", \"Linear\", \"ThetaStart:=\", \"0deg\", \"ThetaStop:=\", \"180deg\", \"ThetaStep:=\", \"2deg\", \"PhiStart:=\", \"-180deg\", \"PhiStop:=\", \"180deg\", \"PhiStep:=\", \"2deg\", \"UseLocalCS:=\", False])"
        );
    }
    let _ = writeln!(w);
    let _ = writeln!(w, "oDesign.ValidateDesign()");
    let _ = writeln!(w, "if RUN:");
    // (A solve that fails ends neither the script nor what HFSS said of it.)
    let _ = writeln!(w, "    step(\"solve\", lambda: oDesign.AnalyzeAll())");
    // Run Script does not always set __file__: then the home folder.
    let _ = writeln!(w, "    try:");
    let _ = writeln!(
        w,
        "        here = os.path.dirname(os.path.abspath(__file__))"
    );
    let _ = writeln!(w, "    except NameError:");
    let _ = writeln!(w, "        here = os.path.expanduser(\"~\")");
    let _ = writeln!(
        w,
        "    out = os.path.join(here, \"{}.s%dp\" % {})",
        py_name(&opt.name),
        // (The parts that became resistors are no ports.)
        model.ports.len() + ports
    );
    // All that HFSS said, in a file: to see why when nothing comes out.
    let _ = writeln!(w, "    def messages():");
    let _ = writeln!(
        w,
        "        with open(out.rsplit(\".\", 1)[0] + \"_messages.txt\", \"w\") as f:"
    );
    let _ = writeln!(
        w,
        "            f.write(\"\\n\".join(str(m) for m in oDesktop.GetMessages(oProject.GetName(), \"\", 0)))"
    );
    let _ = writeln!(w, "    step(\"messages\", messages)");
    let _ = writeln!(
        w,
        "    oDesign.GetModule(\"Solutions\").ExportNetworkData(\"\", [\"Setup1:{sweep_name}\"], 3, out, [\"All\"], {}, {}, \"S\", -1, 0, 15, True, True, False)",
        // A guide's S as its ports see it: there is no 50 ohm in it.
        if zref.is_some() { "True" } else { "False" },
        zref.unwrap_or(50.0)
    );
    let _ = writeln!(
        w,
        "    oDesktop.AddMessage(\"\", \"\", 0, \"Trace: wrote \" + out)"
    );
    // How the passes went, to judge the result by.
    let _ = writeln!(
        w,
        "    step(\"convergence\", lambda: oDesign.ExportConvergence(\"Setup1\", \"\", out.rsplit(\".\", 1)[0] + \"_passes.txt\"))"
    );
    // (Gold is in HFSS's own library too.)
    if model.copper.is_some_and(|c| c.sigma < 5e7) {
        o = (o.replace("\"Material:=\", \"copper\"", "\"Material:=\", \"gold\""))
            .replace("\"\\\"copper\\\"\"", "\"\\\"gold\\\"\"");
    }
    Export {
        script: guard_steps(&o),
        notes,
    }
}

/// Boundaries, ports, setups and the far field, each run through step():
/// one that HFSS refuses is reported in its message window, and the rest
/// of the model is still built.
fn guard_steps(script: &str) -> String {
    let mut out = String::with_capacity(script.len() + 4096);
    for line in script.lines() {
        let what = if let Some(r) = line.strip_prefix("oBnd.Assign") {
            Some(r.split('(').next().unwrap_or("boundary").to_string())
        } else if line.starts_with("oAna.Insert") {
            Some("analysis setup".to_string())
        } else if line.starts_with("oDesign.GetModule(\"RadField\")") {
            Some("far-field setup".to_string())
        } else {
            None
        };
        match what {
            Some(w) => {
                let name = line
                    .split("\"NAME:")
                    .nth(1)
                    .and_then(|s| s.split('"').next())
                    .unwrap_or("");
                out.push_str(&format!("step(\"{w} {name}\", lambda: {line})\n"));
            }
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

/// The most tetrahedra the start mesh of a script may ask for; beyond it
/// HFSS's own (a third of a wavelength) has to do.
const MESH_MOST: f64 = 150e3;

/// Colours in the HFSS model: copper orange, laminate white, see-through air.
const COPPER: &str = "(255 128 0)";
const AIR: &str = "(200 230 255)";
const PORT: &str = "(255 0 0)";

/// What a solid is, for its name in HFSS.
fn solid_kind(s: &Solid) -> &'static str {
    match (s.fill, &s.shape) {
        (Fill::Pec { .. }, _) => "Metal",
        (Fill::Dielectric { er, tand }, _) if (er - 1.0).abs() < 1e-9 && tand == 0.0 => "Air",
        (Fill::Dielectric { .. }, Shape::Box { .. }) => "Substrate",
        (Fill::Dielectric { er, .. }, Shape::Cyl { .. }) if er < 2.5 => "PTFE",
        (Fill::Dielectric { .. }, _) => "Insulator",
    }
}

/// A solid's colour and transparency in HFSS.
fn look(s: &Solid) -> (&'static str, f64) {
    match solid_kind(s) {
        "Metal" => (COPPER, 0.0),
        "Air" => (AIR, 0.9),
        "Substrate" => ("(250 250 245)", 0.3),
        "PTFE" => ("(245 245 245)", 0.4),
        _ => ("(215 215 205)", 0.0),
    }
}

/// A sheet: a covered polygon or a circle, minus its holes.
fn write_sheet(w: &mut String, name: &str, s: &Sheet) {
    match s.disc {
        Some((c, r)) => {
            let _ = writeln!(
                w,
                "circle(\"{name}\", \"{}\", {}, {})",
                ["X", "Y", "Z"][s.axis],
                pt(lift(s.axis, s.at, c)),
                mm(r)
            );
        }
        None => {
            let _ = writeln!(w, "poly(\"{name}\", {})", poly_pts(s.axis, s.at, &s.poly));
        }
    }
    let mut holes = Vec::new();
    for (k, &(a, b, r)) in s.holes.iter().enumerate() {
        let hn = format!("{name}_h{k}");
        if (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-12 {
            let _ = writeln!(
                w,
                "circle(\"{hn}\", \"{}\", {}, {})",
                ["X", "Y", "Z"][s.axis],
                pt(lift(s.axis, s.at, a)),
                mm(r)
            );
        } else {
            let _ = writeln!(
                w,
                "poly(\"{hn}\", {})",
                poly_pts(s.axis, s.at, &capsule(a, b, r))
            );
        }
        holes.push(hn);
    }
    if !holes.is_empty() {
        let _ = writeln!(w, "subtract(\"{name}\", {holes:?}, False)");
    }
}

fn poly_pts(axis: usize, at: f64, pts: &[[f64; 2]]) -> String {
    let v: Vec<String> = pts.iter().map(|&q| pt(lift(axis, at, q))).collect();
    format!("[{}]", v.join(", "))
}

fn py_name(s: &str) -> String {
    let n: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if n.is_empty() {
        "P".into()
    } else {
        n
    }
}

/// The script's helpers (IronPython 2.7: no f-strings).
const PY_HELPERS: &str = r#"

def attrs(name, mat, solve, color="(143 175 143)", transp=0.6):
    return ["NAME:Attributes", "Name:=", name, "Flags:=", "", "Color:=", color,
            "Transparency:=", transp, "PartCoordinateSystem:=", "Global", "UDMId:=", "",
            "MaterialValue:=", "\"" + mat + "\"", "SolveInside:=", solve]

def material(name, er, tand):
    if not oDefs.DoesMaterialExist(name):
        oDefs.AddMaterial(["NAME:" + name, "CoordinateSystemType:=", "Cartesian",
                           "BulkOrSurfaceType:=", 1, ["NAME:PhysicsTypes", "set:=", ["Electromagnetic"]],
                           "permittivity:=", str(er), "dielectric_loss_tangent:=", str(tand)])

# Names of the solids with a field inside.
FILLED = []

def box(name, lo, size, mat, solve, color="(143 175 143)", transp=0.6):
    if solve:
        FILLED.append(name)
    oEditor.CreateBox(["NAME:BoxParameters", "XPosition:=", lo[0], "YPosition:=", lo[1], "ZPosition:=", lo[2],
                       "XSize:=", size[0], "YSize:=", size[1], "ZSize:=", size[2]], attrs(name, mat, solve, color, transp))

def cyl(name, axis, base, r, h, mat, solve, color="(143 175 143)", transp=0.6):
    if solve:
        FILLED.append(name)
    oEditor.CreateCylinder(["NAME:CylinderParameters", "XCenter:=", base[0], "YCenter:=", base[1], "ZCenter:=", base[2],
                            "Radius:=", r, "Height:=", h, "WhichAxis:=", axis, "NumSides:=", "0"], attrs(name, mat, solve, color, transp))

def poly(name, pts, color="(255 128 0)", transp=0, mat="vacuum", solve=True):
    pts = pts + [pts[0]]
    points = ["NAME:PolylinePoints"] + [["NAME:PLPoint", "X:=", p[0], "Y:=", p[1], "Z:=", p[2]] for p in pts]
    segs = ["NAME:PolylineSegments"] + [["NAME:PLSegment", "SegmentType:=", "Line", "StartIndex:=", i, "NoOfPoints:=", 2]
                                        for i in range(len(pts) - 1)]
    oEditor.CreatePolyline(["NAME:PolylineParameters", "IsPolylineCovered:=", True, "IsPolylineClosed:=", True,
                            points, segs,
                            ["NAME:PolylineXSection", "XSectionType:=", "None", "XSectionOrient:=", "Auto",
                             "XSectionWidth:=", "0mm", "XSectionTopWidth:=", "0mm", "XSectionHeight:=", "0mm",
                             "XSectionNumSegments:=", "0", "XSectionBendType:=", "Corner"]],
                           attrs(name, mat, solve, color, transp))

def prism(name, pts, by, mat, solve, color="(143 175 143)", transp=0.6):
    poly(name, pts, color, transp, mat, solve)
    if solve:
        FILLED.append(name)
    oEditor.SweepAlongVector(["NAME:Selections", "Selections:=", name, "NewPartsModelFlag:=", "Model"],
                             ["NAME:VectorSweepParameters", "DraftAngle:=", "0deg", "DraftType:=", "Round",
                              "CheckFaceFaceIntersection:=", False,
                              "SweepVectorX:=", by[0], "SweepVectorY:=", by[1], "SweepVectorZ:=", by[2]])

def loft(name, rings, mat, solve, color="(143 175 143)", transp=0.6):
    # Straight from each outline to the next, then all of it one body.
    parts = []
    for i in range(len(rings) - 1):
        one = name if i == 0 else "%s_%d" % (name, i)
        poly(one, rings[i], color, transp, mat, solve)
        poly(one + "_end", rings[i + 1], color, transp, mat, solve)
        oEditor.Connect(["NAME:Selections", "Selections:=", one + "," + one + "_end"])
        parts.append(one)
    if len(parts) > 1:
        oEditor.Unite(["NAME:Selections", "Selections:=", ",".join(parts)],
                      ["NAME:UniteParameters", "KeepOriginals:=", False])
    if solve:
        FILLED.append(name)

def circle(name, axis, c, r, color="(255 128 0)", transp=0):
    oEditor.CreateCircle(["NAME:CircleParameters", "IsCovered:=", True, "XCenter:=", c[0], "YCenter:=", c[1],
                          "ZCenter:=", c[2], "Radius:=", r, "WhichAxis:=", axis, "NumSegments:=", "0"],
                         attrs(name, "vacuum", True, color, transp))

def there(name):
    # A body that exists and is not empty.
    try:
        return bool(oEditor.GetFaceIDs(name))
    except Exception:
        return False

def subtract(blank, tools, keep=True):
    tools = [t for t in tools if there(t)]
    if not tools or not there(blank):
        return
    try:
        oEditor.Subtract(["NAME:Selections", "Blank Parts:=", blank, "Tool Parts:=", ",".join(tools)],
                         ["NAME:SubtractParameters", "KeepOriginals:=", keep])
    except Exception as e:
        oDesktop.AddMessage("", "", 2, "Trace: cutting " + blank + " failed: " + str(e))
        if there(blank):
            return
    if not there(blank):
        # Nothing of it left: the later solids hold it whole. A null body
        # stops the solver.
        oEditor.Delete(["NAME:Selections", "Selections:=", blank])
        if blank in FILLED:
            FILLED.remove(blank)

def copper(name, objs, axis, sign, rough, solids):
    # Sheets of one net in one plane as metal COPPER mm thick.
    if COPPER <= 0 or sign == 0:
        oBnd.AssignFiniteCond(["NAME:" + name, "Objects:=", objs, "UseMaterial:=", True, "Material:=", "copper", "UseThickness:=", False, "Roughness:=", rough, "InfGroundPlane:=", False, "IsTwoSided:=", True, "IsInternal:=", True])
        return
    if len(objs) > 1:
        oEditor.Unite(["NAME:Selections", "Selections:=", ",".join(objs)],
                      ["NAME:UniteParameters", "KeepOriginals:=", False])
    one = objs[0]
    v = ["0mm", "0mm", "0mm"]
    v[axis] = "%gmm" % (sign * COPPER)
    oEditor.SweepAlongVector(["NAME:Selections", "Selections:=", one, "NewPartsModelFlag:=", "Model"],
                             ["NAME:VectorSweepParameters", "DraftAngle:=", "0deg", "DraftType:=", "Round",
                              "SweepVectorX:=", v[0], "SweepVectorY:=", v[1], "SweepVectorZ:=", v[2]])
    oEditor.AssignMaterial(["NAME:Selections", "Selections:=", one],
                           ["NAME:Attributes", "MaterialValue:=", "\"copper\"", "SolveInside:=", False])
    for s in solids + ["Region"]:
        subtract(s, [one])
    oBnd.AssignFiniteCond(["NAME:" + name, "Objects:=", [one], "UseMaterial:=", True, "Material:=", "copper", "UseThickness:=", False, "Roughness:=", rough, "InfGroundPlane:=", False, "IsTwoSided:=", False, "IsInternal:=", False])

def faces_on(axis, at):
    # Of all that is meshed: the air and every dielectric that reaches the
    # box's side. (The air's alone left the laminate's edge a metal wall.)
    out, bare = [], []

    def there(f):
        try:
            c = oEditor.GetFaceCenter(f)
            return abs(float(c[axis]) - at) < 1e-4
        except Exception:
            return False
    for o in FILLED:
        try:
            ids = oEditor.GetFaceIDs(o)
        except Exception:
            continue
        for f in ids:
            # (A round wall has no centre and HFSS reports an error for
            # each: only faces whose corners all lie there are asked. Those
            # without corners, whole rounds, only when nothing else is there.)
            try:
                at_it = [abs(float(oEditor.GetVertexPosition(int(v))[axis]) - at) < 1e-4
                         for v in oEditor.GetVertexIDsFromFace(int(f))]
            except Exception:
                at_it = [True]
            if not at_it:
                bare.append(int(f))
            elif all(at_it) and there(int(f)):
                out.append(int(f))
    out = out or [f for f in bare if there(f)]
    if out:
        return out
    raise Exception("no face at %s = %g mm" % ("xyz"[axis], at))

def step(what, f):
    # One step of the model; a failure is reported and the rest still built.
    try:
        return f()
    except Exception as e:
        oDesktop.AddMessage("", "", 2, "Trace: " + what + " failed: " + str(e))
"#;

/// `script` without the integration lines whose points use a variable.
fn drop_moving_lines(script: &str, vars: &[Var]) -> String {
    let key = "\"UseIntLine:=\", True, [\"NAME:IntLine\"";
    let mut out = String::with_capacity(script.len());
    let mut rest = script;
    while let Some(i) = rest.find(key) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        // The list opened at "[\"NAME:IntLine\"" and its closing bracket.
        let open = tail.find('[').unwrap_or(0);
        let mut depth = 0;
        let mut end = tail.len();
        for (k, ch) in tail[open..].char_indices() {
            match ch {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + k + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        let line = &tail[..end];
        let moves = vars.iter().any(|v| {
            line.split('"').any(|t| {
                t.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .any(|w| w == v.name)
            })
        });
        if moves {
            out.push_str("\"UseIntLine:=\", False");
        } else {
            out.push_str(line);
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// A dimension HFSS may vary: its name, value and limits (mm).
#[derive(Clone, Debug)]
pub struct Var {
    pub name: String,
    pub value: f64,
    pub lo: f64,
    pub hi: f64,
}

/// What HFSS's optimiser aims at: S11 at most `db` dB over lo..hi GHz.
#[derive(Clone, Debug)]
pub struct Goal {
    pub lo_ghz: f64,
    pub hi_ghz: f64,
    pub db: f64,
}

/// A script cut at its lengths (written "<number>mm"): the text between
/// them and the numbers.
fn split_lengths(s: &str) -> (Vec<String>, Vec<f64>) {
    let (mut text, mut nums) = (Vec::new(), Vec::new());
    let mut rest = s;
    let mut cur = String::new();
    while let Some(i) = rest.find("mm\"") {
        let head = &rest[..i];
        let parsed = head
            .rfind('"')
            .and_then(|q| head[q + 1..].parse::<f64>().ok().map(|v| (q, v)));
        match parsed {
            Some((q, v)) => {
                cur.push_str(&head[..=q]);
                text.push(std::mem::take(&mut cur));
                nums.push(v);
                cur.push_str("mm\"");
            }
            None => {
                cur.push_str(head);
                cur.push_str("mm\"");
            }
        }
        rest = &rest[i + 3..];
    }
    cur.push_str(rest);
    text.push(cur);
    (text, nums)
}

/// `t` without the coordinates in its faces_on(axis, at) calls.
fn no_faces(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(i) = rest.find("faces_on(") {
        let (head, tail) = rest.split_at(i + "faces_on(".len());
        out.push_str(head);
        let end = tail.find(')').unwrap_or(tail.len());
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// A number with up to 6 decimals, trailing zeros dropped.
fn num_str(v: f64) -> String {
    let mut s = format!("{:.6}", if v.abs() < 5e-7 { 0.0 } else { v });
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

/// The HFSS script `base` with its lengths written in the design
/// variables `vars`, found from the scripts of the same model with each
/// variable `delta` mm up (`plus`) and down (`minus`): a length that moves
/// with them becomes c + a·var. Then the variables (marked for
/// optimisation within their limits), an Optimetrics optimisation of the
/// first port's S11 against `goal`, and an S11 report.
pub fn parametric(
    base: &str,
    vars: &[Var],
    plus: &[String],
    minus: &[String],
    delta: f64,
    goal: &Goal,
) -> Result<Export, String> {
    let (text, b) = split_lengths(base);
    let mut slopes = vec![vec![0.0; vars.len()]; b.len()];
    let mut bent = 0;
    for (k, v) in vars.iter().enumerate() {
        let (tp, p) = split_lengths(&plus[k]);
        let (tm, m) = split_lengths(&minus[k]);
        // The walls are found by their place when the script runs (at the
        // starting design, which it builds): their numbers may differ.
        let same = |t: &[String]| {
            t.len() == text.len() && t.iter().zip(&text).all(|(x, y)| no_faces(x) == no_faces(y))
        };
        if !same(&tp) || !same(&tm) {
            return Err(format!(
                "{}: the model's parts change with it (not one HFSS model over its range)",
                v.name
            ));
        }
        for i in 0..b.len() {
            if ((p[i] - b[i]) - (b[i] - m[i])).abs() > 1e-5 {
                bent += 1;
            }
            slopes[i][k] = (p[i] - m[i]) / (2.0 * delta);
        }
    }
    let mut notes = Vec::new();
    if bent > 0 {
        notes.push(format!(
            "{bent} length(s) do not move in proportion to a variable: written as their linear part about the starting design"
        ));
    }
    // Each length: the text before it ends with `"`, the text after it
    // starts with `mm"`.
    let mut out = String::with_capacity(base.len() * 2);
    for (i, t) in text.iter().enumerate() {
        let t = if i > 0 { &t[2..] } else { &t[..] };
        if i > 0 {
            let (bv, a) = (b[i - 1], &slopes[i - 1]);
            if a.iter().all(|x| x.abs() < 1e-6) {
                out.push_str(&num_str(bv));
                out.push_str("mm");
            } else {
                let c0 = bv - a.iter().zip(vars).map(|(a, v)| a * v.value).sum::<f64>();
                let mut e = String::new();
                if c0.abs() > 1e-6 {
                    e.push_str(&num_str(c0));
                    e.push_str("mm");
                }
                for (a, v) in a.iter().zip(vars) {
                    if a.abs() < 1e-6 {
                        continue;
                    }
                    let term = if (a - 1.0).abs() < 1e-6 {
                        v.name.clone()
                    } else if (a + 1.0).abs() < 1e-6 {
                        format!("-{}", v.name)
                    } else {
                        format!("{}*{}", num_str(*a), v.name)
                    };
                    if !e.is_empty() && !term.starts_with('-') {
                        e.push('+');
                    }
                    e.push_str(&term);
                }
                out.push_str(&e);
            }
        }
        out.push_str(t);
    }
    // HFSS keeps a port's integration line where it was drawn: one that
    // would have to move with a variable is left out (the port's mode then
    // has no reference direction; |S| is the same).
    let out = drop_moving_lines(&out, vars);
    // The first port's name, for S11.
    let port = base
        .split("oBnd.Assign")
        .skip(1)
        .find(|s| s.starts_with("LumpedPort") || s.starts_with("WavePort"))
        .and_then(|s| s.split("\"NAME:").nth(1))
        .and_then(|s| s.split('"').next())
        .ok_or("no port in the script")?
        .to_string();
    let mut decl = String::from("\n# Design variables (mm): the dimensions HFSS may optimise\n");
    decl.push_str(PY_VAR);
    for v in vars {
        let _ = writeln!(
            decl,
            "var(\"{}\", \"{}mm\", \"{}mm\", \"{}mm\")",
            v.name,
            num_str(v.value),
            num_str(v.lo),
            num_str(v.hi)
        );
    }
    let anchor = "oAna = oDesign.GetModule(\"AnalysisSetup\")\n";
    if !out.contains(anchor) {
        return Err("the script has no analysis module line".into());
    }
    let out = out.replacen(anchor, &format!("{anchor}{decl}"), 1);
    let vars_py: Vec<String> = vars
        .iter()
        .map(|v| {
            let step = ((v.hi - v.lo) / 50.0).max(0.01);
            format!(
                "\"{n}:=\", [\"i:=\", True, \"int:=\", False, \"Min:=\", \"{lo}mm\", \"Max:=\", \"{hi}mm\", \"MinStep:=\", \"{st}mm\", \"MaxStep:=\", \"{mx}mm\", \"MinFocus:=\", \"{lo}mm\", \"MaxFocus:=\", \"{hi}mm\", \"UseManufacturableValues:=\", \"false\", \"Level:=\", \"[{lo}: {hi}] mm\"]",
                n = v.name,
                lo = num_str(v.lo),
                hi = num_str(v.hi),
                st = num_str(step / 10.0),
                mx = num_str(step * 10.0)
            )
        })
        .collect();
    let calc = format!("dB(S({port},{port}))");
    let (glo, ghi, gdb) = (num_str(goal.lo_ghz), num_str(goal.hi_ghz), num_str(goal.db));
    let mut opt = String::from(
        "# Optimetrics: HFSS optimises the same dimensions (Optimetrics > OptimizationSetup1 > Analyze)\n",
    );
    let _ = writeln!(opt, "try:");
    let _ = writeln!(
        opt,
        "    oDesign.GetModule(\"Optimetrics\").InsertSetup(\"OptiOptimization\", [\"NAME:OptimizationSetup1\", \"IsEnabled:=\", True, [\"NAME:ProdOptiSetupDataV2\", \"SaveFields:=\", False, \"CopyMesh:=\", False, \"SolveWithCopiedMeshOnly:=\", True], [\"NAME:StartingPoint\"], \"Optimizer:=\", \"Quasi Newton\", [\"NAME:AnalysisStopOptions\", \"StopForNumIteration:=\", True, \"StopForElapsTime:=\", False, \"StopForSlowImprovement:=\", False, \"StopForGrdTolerance:=\", False, \"MaxNumIteration:=\", 25, \"MaxSolTimeInSec:=\", 3600, \"RelGradientTolerance:=\", 0, \"MinNumIteration:=\", 10], \"CostFuncNormType:=\", \"L2\", \"PriorPSetup:=\", \"\", \"PreSolvePSetup:=\", True, [\"NAME:Variables\", {vars}], [\"NAME:LCS\"], [\"NAME:Goals\", [\"NAME:Goal\", \"ReportType:=\", \"Modal Solution Data\", \"Solution:=\", \"Setup1 : Sweep1\", [\"NAME:SimValueContext\", \"Domain:=\", \"Sweep\"], \"Calculation:=\", \"{calc}\", \"Name:=\", \"{calc}\", [\"NAME:Ranges\", \"Range:=\", [\"Var:=\", \"Freq\", \"Type:=\", \"rd\", \"Start:=\", \"{glo}GHz\", \"Stop:=\", \"{ghi}GHz\", \"DiscreteValues:=\", \"\"]], \"Condition:=\", \"<=\", [\"NAME:GoalValue\", \"GoalValueType:=\", \"Independent\", \"Format:=\", \"Real/Imag\", \"bG:=\", [\"v:=\", \"[{gdb};]\"]], \"Weight:=\", \"[1;]\"]], \"Acceptable_Cost:=\", 0, \"Noise:=\", 0.0001, \"UpdateDesign:=\", False, \"UpdateIteration:=\", 5, \"KeepReportAxis:=\", True, \"UpdateDesignWhenDone:=\", True])",
        vars = vars_py.join(", ")
    );
    let _ = writeln!(opt, "except Exception as e:");
    let _ = writeln!(
        opt,
        "    oDesktop.AddMessage(\"\", \"\", 1, \"Trace: add the optimisation by hand (Optimetrics > Add > Optimization; goal {calc} <= {gdb} over {glo}-{ghi} GHz): \" + str(e))"
    );
    let _ = writeln!(opt, "try:");
    let _ = writeln!(
        opt,
        "    oDesign.GetModule(\"ReportSetup\").CreateReport(\"S11\", \"Modal Solution Data\", \"Rectangular Plot\", \"Setup1 : Sweep1\", [\"Domain:=\", \"Sweep\"], [\"Freq:=\", [\"All\"]], [\"X Component:=\", \"Freq\", \"Y Component:=\", [\"{calc}\"]])"
    );
    let _ = writeln!(opt, "except Exception:");
    let _ = writeln!(opt, "    pass");
    let _ = writeln!(opt);
    let tail = "oDesign.ValidateDesign()\n";
    let out = out.replacen(tail, &format!("{opt}{tail}"), 1);
    Ok(Export { script: out, notes })
}

/// A design variable, then (if HFSS takes it) marked for optimisation.
const PY_VAR: &str = r#"def var(name, value, lo, hi):
    tab = ["NAME:LocalVariableTab", ["NAME:PropServers", "LocalVariables"]]
    oDesign.ChangeProperty(["NAME:AllTabs", tab + [["NAME:NewProps", ["NAME:" + name, "PropType:=", "VariableProp", "UserDef:=", True, "Value:=", value]]]])
    try:
        oDesign.ChangeProperty(["NAME:AllTabs", tab + [["NAME:ChangedProps", ["NAME:" + name, ["NAME:Optimization", "Included:=", True, "Min:=", lo, "Max:=", hi]]]]])
    except Exception:
        oDesktop.AddMessage("", "", 1, "Trace: mark " + name + " for optimisation by hand")
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fem3d::{self, LineKind};

    #[test]
    fn layers_of_one_laminate_are_one() {
        let slab = |z: [f64; 2], er: f64| Solid {
            shape: Shape::Box {
                lo: [0.0, 0.0, z[0]],
                hi: [1.0, 1.0, z[1]],
            },
            fill: Fill::Dielectric { er, tand: 0.0 },
        };
        let of = [
            slab([0.8, 1.0], 3.0),
            slab([0.5, 0.8], 3.0),
            slab([0.3, 0.5], 4.0),
            slab([0.0, 0.3], 3.0),
        ];
        let got = merged(&of);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0], slab([0.5, 1.0], 3.0));
    }

    #[test]
    fn lengths_become_expressions() {
        let at = |l1: f64, gap: f64| {
            format!(
                "box(\"A\", [\"{}mm\", \"0mm\", \"1.524mm\"], [\"{}mm\", \"5mm\", \"{}mm\"])\noAna = oDesign.GetModule(\"AnalysisSetup\")\noBnd.AssignLumpedPort([\"NAME:1_SMA\", 1])\noDesign.ValidateDesign()\n",
                num_str(-l1 / 2.0),
                num_str(l1),
                num_str(1.524 + gap)
            )
        };
        let vars = vec![
            Var {
                name: "l1".into(),
                value: 20.2,
                lo: 18.0,
                hi: 23.0,
            },
            Var {
                name: "gap".into(),
                value: 7.2,
                lo: 3.0,
                hi: 9.0,
            },
        ];
        let plus = vec![at(20.7, 7.2), at(20.2, 7.7)];
        let minus = vec![at(19.7, 7.2), at(20.2, 6.7)];
        let goal = Goal {
            lo_ghz: 3.8,
            hi_ghz: 4.2,
            db: -15.0,
        };
        let e = parametric(&at(20.2, 7.2), &vars, &plus, &minus, 0.5, &goal).unwrap();
        assert!(
            e.script.contains("[\"-0.5*l1\", \"0mm\", \"1.524mm\"]"),
            "{}",
            e.script
        );
        assert!(
            e.script.contains("[\"l1\", \"5mm\", \"1.524mm+gap\"]"),
            "{}",
            e.script
        );
        assert!(e
            .script
            .contains("var(\"gap\", \"7.2mm\", \"3mm\", \"9mm\")"));
        assert!(e.script.contains("dB(S(1_SMA,1_SMA))"));
        assert!(e.notes.is_empty());
        let s = "x, [\"NAME:Mode1\", \"UseIntLine:=\", True, [\"NAME:IntLine\", \"Start:=\", [\"0mm\", \"-feed\", \"1mm\"], \"End:=\", [\"2mm\", \"-feed\", \"1mm\"]], \"AlignmentGroup:=\", 0]";
        let feed = vec![Var {
            name: "feed".into(),
            value: 6.0,
            lo: 3.0,
            hi: 9.0,
        }];
        assert_eq!(
            drop_moving_lines(s, &feed),
            "x, [\"NAME:Mode1\", \"UseIntLine:=\", False, \"AlignmentGroup:=\", 0]"
        );
        let g = guard_steps("oBnd.AssignRadiation([\"NAME:Rad_xlo\", 1])\nbox(1)\n");
        assert_eq!(
            g,
            "step(\"Radiation Rad_xlo\", lambda: oBnd.AssignRadiation([\"NAME:Rad_xlo\", 1]))\nbox(1)\n"
        );
    }

    fn balanced(s: &str) -> bool {
        let mut depth = 0i64;
        let mut in_str = false;
        let mut prev = ' ';
        for c in s.chars() {
            if c == '"' && prev != '\\' {
                in_str = !in_str;
            } else if !in_str {
                match c {
                    '[' | '(' => depth += 1,
                    ']' | ')' => depth -= 1,
                    _ => {}
                }
                if depth < 0 {
                    return false;
                }
            }
            prev = c;
        }
        depth == 0 && !in_str
    }

    #[test]
    fn microstrip_script() {
        let m = fem3d::line(LineKind::Microstrip, 10.0, 5.0, 4.0, 0.02, 300.0);
        let setup = fem3d::Setup {
            f_adapt: 6.0,
            sweep: (0..11).map(|i| i as f64 * 0.6).collect(),
            ..fem3d::Setup::default()
        };
        let e = script(&m, &setup, "microstrip");
        let s = &e.script;
        assert!(balanced(s), "brackets");
        assert_eq!(s.matches("AssignWavePort").count(), 2);
        assert!(s.contains("material(\"trace_er4p0000_tand0p02000\", 4, 0.02)"));
        assert!(s.contains("AssignPerfectE([\"NAME:PerfE_net1\""));
        // 0 GHz is extrapolated; 10 points from 0.6 to 6 GHz, evenly.
        assert!(s.contains(
            "\"RangeStart:=\", \"0.6GHz\", \"RangeEnd:=\", \"6GHz\", \"RangeCount:=\", 10"
        ));
        assert!(s.contains("\"ExtrapToDC:=\", True"));
        // The integration line: from the ground wall (z = 0) up to the strip
        // (5 mil = 0.127 mm), in the middle of the strip.
        let x = (10.0 + 50.0) / 2.0 * 0.0254;
        let want = format!(
            "\"Start:=\", [{}, \"0mm\", \"0mm\"], \"End:=\", [{}, \"0mm\", \"0.127mm\"]",
            mm(x * 1e-3),
            mm(x * 1e-3)
        );
        assert!(s.contains(&want), "{want}\n{s}");
        assert!(e.notes.is_empty(), "{:?}", e.notes);
    }

    #[test]
    fn sheets_apart_stay_apart() {
        let sq = |x: f64, y: f64, a: f64, b: f64| Sheet {
            axis: 2,
            at: 0.0,
            poly: vec![[x, y], [x + a, y], [x + a, y + b], [x, y + b]],
            holes: Vec::new(),
            disc: None,
            net: 0,
        };
        let mm = 1e-3;
        // Two that share an edge, one that lies apart, a cross on it.
        let s = [
            sq(0.0, 0.0, mm, mm),
            sq(3.0 * mm, 0.0, mm, 5.0 * mm),
            sq(mm, 0.2 * mm, mm, mm),
            sq(2.5 * mm, 2.0 * mm, 2.0 * mm, mm),
        ];
        assert_eq!(
            super::apart(&s, &[0, 1, 2, 3]),
            vec![vec![0, 2], vec![1, 3]]
        );
    }

    #[test]
    fn later_solid_wins() {
        let mut m = fem3d::line(LineKind::Stripline, 10.0, 20.0, 4.0, 0.0, 100.0);
        // A solid wholly inside a later box is left out.
        m.solids.insert(
            0,
            fem3d::Solid {
                shape: Shape::Box {
                    lo: [0.0, 0.0, 0.0],
                    hi: [1e-4, 1e-4, 1e-4],
                },
                fill: Fill::Dielectric { er: 2.0, tand: 0.0 },
            },
        );
        let e = script(&m, &fem3d::Setup::default(), "t");
        assert!(!e.script.contains("box(\"Substrate1\""));
        assert!(e.script.contains("box(\"Substrate2\""));
        // Shut all round: nothing to cut; with a side open, cut.
        assert!(!e.script.contains("subtract(\"Region\""));
        // The laminate fills the box: no second body in its place.
        assert!(!e.script.contains("box(\"Region\""));
        m.walls[5] = fem3d::Wall::Radiation;
        let e = script(&m, &fem3d::Setup::default(), "t");
        assert!(!e.script.contains("box(\"Region\""));
        // Air above it is a body, and cut.
        m.hi[2] += 1e-3;
        let e = script(&m, &fem3d::Setup::default(), "t");
        assert!(e.script.contains("box(\"Region\""));
        assert!(e.script.contains("subtract(\"Region\", [\"Substrate2\"])"));
    }

    #[test]
    fn a_standing_coax_scripts_clean() {
        let sma = crate::standsma::StandSma::new(crate::standsma::SAMTEC);
        let m = sma.model(true).unwrap();
        let e = script(&m, &fem3d::Setup::default(), "t");
        // The port's line runs from the shell to the pin, on its face.
        let port = e.script.lines().find(|l| l.contains("NAME:1_SMA")).unwrap();
        let at = |key: &str| -> f64 {
            let t = &port[port.find(key).unwrap() + key.len()..];
            let y = t.split(',').nth(1).unwrap();
            y.trim()
                .trim_matches('"')
                .trim_end_matches("mm")
                .parse()
                .unwrap()
        };
        let (a, b) = (at("\"Start:=\", ["), at("\"End:=\", ["));
        assert!(
            a.abs() > b.abs() && b.abs() > 0.3 && a.abs() < 2.2,
            "{a} {b}"
        );
        // A box closed all round is not cut: HFSS leaves out what is inside.
        let mut shut = m.clone();
        shut.walls = [fem3d::Wall::Pec; 6];
        let e = script(&shut, &fem3d::Setup::default(), "t");
        assert!(!e.script.contains("subtract(\"Region\""));
    }

    #[test]
    fn a_solid_in_a_later_cylinder_is_left_out() {
        let cyl = |r, lo, hi| Shape::Cyl {
            axis: 2,
            c: [1e-3, 1e-3],
            r,
            lo,
            hi,
        };
        let post = cyl(2e-3, 0.0, 9e-3);
        assert!(swallows(&post, &post));
        assert!(swallows(&post, &cyl(1e-3, 1e-3, 9e-3)));
        assert!(!swallows(&post, &cyl(1e-3, 1e-3, 10e-3)));
        assert!(!swallows(&cyl(1e-3, 0.0, 9e-3), &post));
        let b = Shape::Box {
            lo: [0.0; 3],
            hi: [1e-4; 3],
        };
        assert!(swallows(&b, &b) && !swallows(&post, &b));
    }

    #[test]
    fn mm_format() {
        assert_eq!(mm(0.000127), "\"0.127mm\"");
        assert_eq!(mm(0.0), "\"0mm\"");
        assert_eq!(mm(-0.0015), "\"-1.5mm\"");
        assert_eq!(mmf(0.0025), "2.5");
    }
}
