//! Interactive 3D view of a 3D FEM model: its exact geometry as glTF
//! binary (.glb: Windows 3D Viewer, Blender, any glTF viewer) and a
//! self-contained HTML page around it (three.js: orbit, zoom, hide parts,
//! section cuts, click a part for its size and material).
//!
//! Built from `fem3d::Model` itself, the geometry the solver meshes: round
//! pins and barrels as 64-sided cylinders, a coax's shield as a tube round
//! its PTFE, copper sheets with their holes, ports, the radiation box.

use crate::fem3d::{Fill, Mode, Model, Shape, Sheet, Wall};
use serde_json::json;

type V = [f64; 3];

const SEG: usize = 64;
/// Copper thickness drawn for zero-thickness sheets (35 um, 1 oz).
const COPPER_T: f64 = 35e-6;

fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn others(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

/// A point from in-plane (x, y) on the plane `axis` = z.
fn place(axis: usize, p: [f64; 2], z: f64) -> V {
    let (u, v) = others(axis);
    let mut q = [0.0; 3];
    q[u] = p[0];
    q[v] = p[1];
    q[axis] = z;
    q
}

fn unit(axis: usize, s: f64) -> V {
    let mut n = [0.0; 3];
    n[axis] = s;
    n
}

/// One part: triangles (or lines) with one material.
struct Part {
    name: String,
    group: &'static str,
    info: String,
    colour: [f64; 4],
    metal: bool,
    lines: bool,
    pos: Vec<V>,
    nrm: Vec<V>,
    idx: Vec<u32>,
    label: Option<V>,
}

impl Part {
    fn new(name: String, group: &'static str, info: String, colour: [f64; 4], metal: bool) -> Part {
        Part {
            name,
            group,
            info,
            colour,
            metal,
            lines: false,
            pos: Vec::new(),
            nrm: Vec::new(),
            idx: Vec::new(),
            label: None,
        }
    }

    /// A triangle facing `n` (wound so its front faces `n`).
    fn tri(&mut self, a: V, b: V, c: V, n: V) {
        let k = self.pos.len() as u32;
        let flip = dot(cross(sub(b, a), sub(c, a)), n) < 0.0;
        let (b, c) = if flip { (c, b) } else { (b, c) };
        self.pos.extend([a, b, c]);
        self.nrm.extend([n, n, n]);
        self.idx.extend([k, k + 1, k + 2]);
    }

    /// A triangle with a normal per corner (smooth sides), wound to face
    /// their mean.
    fn tri_smooth(&mut self, p: [V; 3], n: [V; 3]) {
        let k = self.pos.len() as u32;
        let m = [
            n[0][0] + n[1][0] + n[2][0],
            n[0][1] + n[1][1] + n[2][1],
            n[0][2] + n[1][2] + n[2][2],
        ];
        let flip = dot(cross(sub(p[1], p[0]), sub(p[2], p[0])), m) < 0.0;
        if flip {
            self.pos.extend([p[0], p[2], p[1]]);
            self.nrm.extend([n[0], n[2], n[1]]);
        } else {
            self.pos.extend(p);
            self.nrm.extend(n);
        }
        self.idx.extend([k, k + 1, k + 2]);
    }

    fn quad(&mut self, a: V, b: V, c: V, d: V, n: V) {
        self.tri(a, b, c, n);
        self.tri(a, c, d, n);
    }

    fn cuboid(&mut self, lo: V, hi: V) {
        for axis in 0..3 {
            let (u, v) = others(axis);
            for (z, s) in [(lo[axis], -1.0), (hi[axis], 1.0)] {
                let p = |a: f64, b: f64| place(axis, [a, b], z);
                let _ = (u, v);
                let (u0, u1, v0, v1) = (lo[u], hi[u], lo[v], hi[v]);
                self.quad(p(u0, v0), p(u1, v0), p(u1, v1), p(u0, v1), unit(axis, s));
            }
        }
    }

    /// A cylinder, or a tube (inner radius `ri` > 0), with its end caps.
    fn cylinder(&mut self, axis: usize, c: [f64; 2], r: f64, ri: f64, lo: f64, hi: f64) {
        let ring = |rad: f64, k: usize| -> [f64; 2] {
            let t = 2.0 * std::f64::consts::PI * k as f64 / SEG as f64;
            [c[0] + rad * t.cos(), c[1] + rad * t.sin()]
        };
        let radial = |k: usize, s: f64| -> V {
            let t = 2.0 * std::f64::consts::PI * k as f64 / SEG as f64;
            place(axis, [s * t.cos(), s * t.sin()], 0.0)
        };
        for k in 0..SEG {
            let k1 = (k + 1) % SEG;
            for (rad, s) in [(r, 1.0), (ri, -1.0)] {
                if rad <= 0.0 {
                    continue;
                }
                let (a, b) = (ring(rad, k), ring(rad, k1));
                let (na, nb) = (radial(k, s), radial(k1, s));
                let (pa0, pb0, pb1, pa1) = (
                    place(axis, a, lo),
                    place(axis, b, lo),
                    place(axis, b, hi),
                    place(axis, a, hi),
                );
                self.tri_smooth([pa0, pb0, pb1], [na, nb, nb]);
                self.tri_smooth([pa0, pb1, pa1], [na, nb, na]);
            }
            for (z, s) in [(lo, -1.0), (hi, 1.0)] {
                let n = unit(axis, s);
                if ri > 0.0 {
                    self.quad(
                        place(axis, ring(ri, k), z),
                        place(axis, ring(r, k), z),
                        place(axis, ring(r, k1), z),
                        place(axis, ring(ri, k1), z),
                        n,
                    );
                } else {
                    self.tri(
                        place(axis, c, z),
                        place(axis, ring(r, k), z),
                        place(axis, ring(r, k1), z),
                        n,
                    );
                }
            }
        }
    }

    /// A flat plate between z0 and z1 along `axis`: outline and holes.
    /// Outlines one after the other, straight from corner to corner.
    fn loft(&mut self, axis: usize, rings: &[(f64, Vec<[f64; 2]>)]) {
        for (end, s) in [(rings.first(), -1.0), (rings.last(), 1.0)] {
            let Some((z, r)) = end else { return };
            for t in earcut(r, &[]).chunks(3) {
                let [a, b, c] = [0, 1, 2].map(|k| place(axis, r[t[k]], *z));
                self.tri(a, b, c, unit(axis, s));
            }
        }
        for w in rings.windows(2) {
            let ((z0, r0), (z1, r1)) = (&w[0], &w[1]);
            let n = r0.len();
            let area: f64 = (0..n)
                .map(|i| r0[i][0] * r0[(i + 1) % n][1] - r0[(i + 1) % n][0] * r0[i][1])
                .sum();
            for i in 0..n {
                let k = (i + 1) % n;
                let [a, b, c, d] = [
                    place(axis, r0[i], *z0),
                    place(axis, r0[k], *z0),
                    place(axis, r1[k], *z1),
                    place(axis, r1[i], *z1),
                ];
                // Square to both diagonals, outward.
                let (p, q) = (
                    [0, 1, 2].map(|i| c[i] - a[i]),
                    [0, 1, 2].map(|i| d[i] - b[i]),
                );
                let mut m = [
                    p[1] * q[2] - p[2] * q[1],
                    p[2] * q[0] - p[0] * q[2],
                    p[0] * q[1] - p[1] * q[0],
                ];
                let e = [r0[k][0] - r0[i][0], r0[k][1] - r0[i][1]];
                let sense = if area >= 0.0 { 1.0 } else { -1.0 };
                let out = place(axis, [sense * e[1], -sense * e[0]], 0.0);
                let dot: f64 = (0..3).map(|i| m[i] * out[i]).sum();
                let l = m.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-30);
                m.iter_mut().for_each(|v| *v *= dot.signum() / l);
                self.quad(a, b, c, d, m);
            }
        }
    }

    fn slab(&mut self, axis: usize, z0: f64, z1: f64, outer: &[[f64; 2]], holes: &[Vec<[f64; 2]>]) {
        let mut pts: Vec<[f64; 2]> = outer.to_vec();
        let mut starts = Vec::new();
        for h in holes {
            starts.push(pts.len());
            pts.extend_from_slice(h);
        }
        for t in earcut(&pts, &starts).chunks(3) {
            for (z, s) in [(z0, -1.0), (z1, 1.0)] {
                self.tri(
                    place(axis, pts[t[0]], z),
                    place(axis, pts[t[1]], z),
                    place(axis, pts[t[2]], z),
                    unit(axis, s),
                );
            }
        }
        // Sides: outward from the copper (into a hole for a hole's loop).
        let mut loops: Vec<(&[[f64; 2]], f64)> = vec![(outer, 1.0)];
        for h in holes {
            loops.push((h, -1.0));
        }
        for (lp, sense) in loops {
            let n = lp.len();
            if n < 3 {
                continue;
            }
            let area: f64 = (0..n)
                .map(|i| {
                    let (a, b) = (lp[i], lp[(i + 1) % n]);
                    a[0] * b[1] - b[0] * a[1]
                })
                .sum();
            let s = if area >= 0.0 { sense } else { -sense };
            for i in 0..n {
                let (a, b) = (lp[i], lp[(i + 1) % n]);
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let l = dx.hypot(dy);
                if l <= 0.0 {
                    continue;
                }
                let nn = place(axis, [s * dy / l, -s * dx / l], 0.0);
                self.quad(
                    place(axis, a, z0),
                    place(axis, b, z0),
                    place(axis, b, z1),
                    place(axis, a, z1),
                    nn,
                );
            }
        }
    }

    /// A flat rectangle (ports): both faces.
    fn rect(&mut self, axis: usize, at: f64, lo: [f64; 2], hi: [f64; 2]) {
        let p = |a: f64, b: f64| place(axis, [a, b], at);
        self.quad(
            p(lo[0], lo[1]),
            p(hi[0], lo[1]),
            p(hi[0], hi[1]),
            p(lo[0], hi[1]),
            unit(axis, 1.0),
        );
    }

    /// The twelve edges of a box, as lines.
    fn wire_box(&mut self, lo: V, hi: V) {
        self.lines = true;
        let c = |i: usize| -> V {
            [
                if i & 1 == 0 { lo[0] } else { hi[0] },
                if i & 2 == 0 { lo[1] } else { hi[1] },
                if i & 4 == 0 { lo[2] } else { hi[2] },
            ]
        };
        for i in 0..8 {
            self.pos.push(c(i));
            self.nrm.push([0.0, 0.0, 1.0]);
        }
        for i in 0..8u32 {
            for bit in [1u32, 2, 4] {
                if i & bit == 0 {
                    self.idx.extend([i, i | bit]);
                }
            }
        }
    }
}

/// A capsule (both ends, radius) or circle as a polygon.
pub(crate) fn capsule(a: [f64; 2], b: [f64; 2], r: f64) -> Vec<[f64; 2]> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l = dx.hypot(dy);
    if l < 1e-12 {
        return (0..SEG)
            .map(|k| {
                let t = 2.0 * std::f64::consts::PI * k as f64 / SEG as f64;
                [a[0] + r * t.cos(), a[1] + r * t.sin()]
            })
            .collect();
    }
    let base = dy.atan2(dx);
    let half = SEG / 2;
    let mut out = Vec::new();
    for (c, off) in [
        (b, -std::f64::consts::FRAC_PI_2),
        (a, std::f64::consts::FRAC_PI_2),
    ] {
        for k in 0..=half {
            let t = base + off + std::f64::consts::PI * k as f64 / half as f64;
            out.push([c[0] + r * t.cos(), c[1] + r * t.sin()]);
        }
    }
    out
}

fn mm(x: f64) -> f64 {
    x * 1e3
}

fn fmt_mm(x: f64) -> String {
    let v = mm(x);
    if (v - v.round()).abs() < 1e-6 {
        format!("{v:.0}")
    } else if v.abs() >= 10.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.3}")
    }
}

/// The parts of `model`, in the order they are drawn.
fn parts(model: &Model) -> Vec<Part> {
    let tol = 1e-9
        * (0..3)
            .map(|a| model.hi[a] - model.lo[a])
            .fold(0.0, f64::max);
    // Driven nets and their ports' names.
    let mut driven: Vec<(u32, String)> = Vec::new();
    for p in &model.ports {
        let nets = match p.mode {
            Mode::Tem { signal } => vec![signal],
            Mode::Diff { plus, minus } => vec![plus, minus],
            Mode::Te10 => Vec::new(),
        };
        for n in nets {
            if !driven.iter().any(|d| d.0 == n) {
                driven.push((n, p.name.clone()));
            }
        }
    }
    let copper_colour = |net: u32| -> [f64; 4] {
        if net == 0 {
            return [0.83, 0.62, 0.22, 1.0];
        }
        match driven.iter().position(|d| d.0 == net) {
            Some(0) => [0.85, 0.36, 0.20, 1.0],
            Some(1) => [0.25, 0.45, 0.90, 1.0],
            Some(_) => [0.60, 0.30, 0.80, 1.0],
            None if model.sheets.iter().any(|s| s.net == net) => [0.85, 0.36, 0.20, 1.0],
            None => [0.70, 0.71, 0.74, 1.0],
        }
    };
    let net_name = |net: u32| -> String {
        if net == 0 {
            return "ground".into();
        }
        match driven.iter().find(|d| d.0 == net) {
            Some((_, p)) => format!("net {net} (port {p})"),
            None => format!("net {net}"),
        }
    };
    let mut out = Vec::new();
    // Solids: later ones win where they overlap. A metal cylinder with a
    // coaxial dielectric cylinder after it (a coax's PTFE in its shield)
    // is drawn as a tube round it.
    for (si, s) in model.solids.iter().enumerate() {
        match (&s.fill, &s.shape) {
            // Air placed over other solids only cuts them (a castellation
            // flush with a part's side): nothing to draw.
            (Fill::Dielectric { er, tand }, _)
                if (*er - 1.0).abs() < 1e-9 && *tand == 0.0 && (model.er - 1.0).abs() < 1e-9 => {}
            (Fill::Dielectric { er, tand }, shape) => {
                // A board (a box) green, a coax's PTFE (a cylinder) white.
                let teflon = matches!(shape, Shape::Cyl { .. });
                let colour = if teflon {
                    [0.93, 0.93, 0.90, 0.45]
                } else if *er > 20.0 {
                    // Ceramic: a capacitor's, or alumina.
                    [0.72, 0.55, 0.38, 1.0]
                } else if *er > 8.5 {
                    [0.95, 0.95, 0.93, 1.0]
                } else {
                    [0.20, 0.55, 0.25, 0.55]
                };
                let mut p = Part::new(String::new(), "Dielectric", String::new(), colour, false);
                match shape {
                    Shape::Box { lo, hi } => {
                        p.name = format!("Dielectric box εr {er}");
                        p.info = format!(
                            "εr {er}, tan δ {tand}; {} × {} × {} mm",
                            fmt_mm(hi[0] - lo[0]),
                            fmt_mm(hi[1] - lo[1]),
                            fmt_mm(hi[2] - lo[2])
                        );
                        if !notched_box(model, si, *lo, *hi, tol, &mut p) {
                            p.cuboid(*lo, *hi);
                        }
                    }
                    Shape::Cyl { axis, c, r, lo, hi } => {
                        p.name = format!("Dielectric cylinder εr {er}");
                        p.info = format!(
                            "εr {er}, tan δ {tand}; Ø {} mm, {} mm long",
                            fmt_mm(2.0 * r),
                            fmt_mm(hi - lo)
                        );
                        p.cylinder(*axis, *c, *r, 0.0, *lo, *hi);
                    }
                    Shape::Prism { axis, poly, lo, hi } => {
                        p.name = format!("Dielectric εr {er}");
                        p.info = format!("εr {er}, tan δ {tand}; {} mm thick", fmt_mm(hi - lo));
                        p.slab(*axis, *lo, *hi, poly, &[]);
                    }
                    Shape::Loft { axis, rings } => {
                        p.name = format!("Dielectric εr {er}");
                        p.info = format!("εr {er}, tan δ {tand}");
                        p.loft(*axis, rings);
                    }
                }
                out.push(p);
            }
            (Fill::Pec { net }, Shape::Prism { axis, poly, lo, hi }) => {
                let mut p = Part::new(
                    format!("Lead, {}", net_name(*net)),
                    "Metal",
                    format!(
                        "perfect conductor, {}; {} mm thick",
                        net_name(*net),
                        fmt_mm(hi - lo)
                    ),
                    copper_colour(*net),
                    true,
                );
                p.slab(*axis, *lo, *hi, poly, &[]);
                out.push(p);
            }
            (Fill::Pec { net }, Shape::Loft { axis, rings }) => {
                let long = rings.last().map_or(0.0, |r| r.0) - rings.first().map_or(0.0, |r| r.0);
                let mut p = Part::new(
                    format!("Shaped metal, {}", net_name(*net)),
                    "Metal",
                    format!(
                        "perfect conductor, {}; {} mm long",
                        net_name(*net),
                        fmt_mm(long)
                    ),
                    copper_colour(*net),
                    true,
                );
                p.loft(*axis, rings);
                out.push(p);
            }
            (Fill::Pec { net }, Shape::Box { lo, hi }) => {
                let mut p = Part::new(
                    format!("Metal block, {}", net_name(*net)),
                    "Metal",
                    format!(
                        "perfect conductor, {}; {} × {} × {} mm",
                        net_name(*net),
                        fmt_mm(hi[0] - lo[0]),
                        fmt_mm(hi[1] - lo[1]),
                        fmt_mm(hi[2] - lo[2])
                    ),
                    copper_colour(*net),
                    true,
                );
                p.cuboid(*lo, *hi);
                out.push(p);
            }
            (Fill::Pec { net }, Shape::Cyl { axis, c, r, lo, hi }) => {
                // A later coaxial dielectric inside it: its bore.
                let bore = model.solids[si + 1..]
                    .iter()
                    .find_map(|o| match (&o.fill, &o.shape) {
                        (
                            Fill::Dielectric { .. },
                            Shape::Cyl {
                                axis: a2,
                                c: c2,
                                r: r2,
                                lo: l2,
                                hi: h2,
                            },
                        ) if a2 == axis
                            && (c2[0] - c[0]).abs() < tol
                            && (c2[1] - c[1]).abs() < tol
                            && *r2 < *r
                            && *l2 < *hi
                            && *h2 > *lo =>
                        {
                            Some((*r2, l2.max(*lo), h2.min(*hi)))
                        }
                        _ => None,
                    });
                let floating = *net != 0
                    && !driven.iter().any(|d| d.0 == *net)
                    && !model.sheets.iter().any(|s| s.net == *net);
                let is_cut = bore.is_none()
                    && cut_cylinder(model, si, *axis, *c, *r, *lo, *hi, tol).is_some();
                let kind = if bore.is_some() {
                    "Coax shield"
                } else if is_cut {
                    "Castellation plating"
                } else if floating {
                    "Floating metal (screw, standoff)"
                } else if r * 2.0 < 2e-3 {
                    "Pin"
                } else {
                    "Metal cylinder"
                };
                let mut p = Part::new(
                    format!("{kind}, {}", net_name(*net)),
                    "Metal",
                    match bore {
                        Some((ri, _, _)) => format!(
                            "perfect conductor, {}; Ø {} mm outside, bore Ø {} mm, {} mm long",
                            net_name(*net),
                            fmt_mm(2.0 * r),
                            fmt_mm(2.0 * ri),
                            fmt_mm(hi - lo)
                        ),
                        None => format!(
                            "perfect conductor, {}; Ø {} mm, {} mm long",
                            net_name(*net),
                            fmt_mm(2.0 * r),
                            fmt_mm(hi - lo)
                        ),
                    },
                    copper_colour(*net),
                    true,
                );
                match bore {
                    Some((ri, b0, b1)) => {
                        p.cylinder(*axis, *c, *r, ri, b0, b1);
                        if b0 > *lo + tol {
                            p.cylinder(*axis, *c, *r, 0.0, *lo, b0);
                        }
                        if b1 < *hi - tol {
                            p.cylinder(*axis, *c, *r, 0.0, b1, *hi);
                        }
                    }
                    None => match cut_planes(model, si, *axis, *c, *r, *lo, *hi, tol) {
                        Some((poly, planes)) if poly.len() >= 3 => {
                            // A plated groove filled with solder: the
                            // plating copper, the fill its own part (solved
                            // as one metal).
                            let band = groove_band(*c, *r, &planes);
                            if band.len() >= 3 {
                                p.slab(*axis, *lo, *hi, &band, &[]);
                            }
                            let mut fill = capsule(*c, *c, *r - PLATING);
                            for &(k, at, keep_hi) in &planes {
                                fill = clip_half(&fill, k, at, keep_hi);
                            }
                            if fill.len() >= 3 {
                                let mut sp = Part::new(
                                    format!("Solder fill, {}", net_name(*net)),
                                    "Solder",
                                    "solder in the castellation's groove (solved with the                                      plating as one metal)"
                                        .into(),
                                    [0.62, 0.63, 0.66, 1.0],
                                    true,
                                );
                                sp.slab(*axis, *lo, *hi, &fill, &[]);
                                out.push(sp);
                            }
                        }
                        Some(_) => {}
                        None => p.cylinder(*axis, *c, *r, 0.0, *lo, *hi),
                    },
                }
                out.push(p);
            }
        }
    }
    // Copper sheets, drawn 35 um thick on the side away from the laminate.
    for s in &model.sheets {
        let (z0, z1) = sheet_span(model, s, tol);
        let outer: Vec<[f64; 2]> = match s.disc {
            Some((c, r)) => capsule(c, c, r),
            None => s.poly.clone(),
        };
        let holes: Vec<Vec<[f64; 2]>> = s
            .holes
            .iter()
            .map(|(a, b, r)| capsule(*a, *b, *r))
            .collect();
        let (u, v) = others(s.axis);
        let ext = |k: usize| {
            let lo = outer.iter().map(|p| p[k]).fold(f64::MAX, f64::min);
            let hi = outer.iter().map(|p| p[k]).fold(f64::MIN, f64::max);
            hi - lo
        };
        let _ = (u, v);
        let mut p = Part::new(
            if s.net == 0 {
                "Ground copper".into()
            } else {
                format!("Copper, {}", net_name(s.net))
            },
            "Copper",
            format!(
                "copper sheet (solved as zero thickness), {}; {} × {} mm{}",
                net_name(s.net),
                fmt_mm(ext(0)),
                fmt_mm(ext(1)),
                if s.holes.is_empty() {
                    String::new()
                } else {
                    format!(", {} hole(s)", s.holes.len())
                }
            ),
            copper_colour(s.net),
            true,
        );
        // Holes cut out first (a clearance can reach past the outline, as
        // round a castellation on a part's edge: triangulated as holes,
        // it drew a fan across the plane).
        for (o, inner) in subtract(&outer, &holes) {
            p.slab(s.axis, z0, z1, &o, &inner);
        }
        out.push(p);
    }
    // Ports.
    for pt in &model.ports {
        let at = if pt.high {
            model.hi[pt.axis]
        } else {
            model.lo[pt.axis]
        };
        let mut p = Part::new(
            format!("Wave port {}", pt.name),
            "Ports",
            format!(
                "wave port {} ({}), {} × {} mm",
                pt.name,
                match pt.mode {
                    Mode::Tem { .. } => "quasi-TEM",
                    Mode::Diff { .. } => "differential",
                    Mode::Te10 => "TE10",
                },
                fmt_mm(pt.hi[0] - pt.lo[0]),
                fmt_mm(pt.hi[1] - pt.lo[1])
            ),
            [0.90, 0.15, 0.15, 0.35],
            false,
        );
        p.rect(pt.axis, at, pt.lo, pt.hi);
        p.label = Some(place(
            pt.axis,
            [(pt.lo[0] + pt.hi[0]) / 2.0, (pt.lo[1] + pt.hi[1]) / 2.0],
            at,
        ));
        out.push(p);
    }
    for l in &model.lumped {
        let mut p = Part::new(
            format!("Lumped port {}", l.name),
            "Ports",
            format!(
                "lumped port {}, {} ohm, {} × {} mm",
                l.name,
                l.r,
                fmt_mm(l.hi[0] - l.lo[0]),
                fmt_mm(l.hi[1] - l.lo[1])
            ),
            [0.90, 0.15, 0.15, 0.6],
            false,
        );
        p.rect(l.axis, l.z, l.lo, l.hi);
        p.label = Some(place(
            l.axis,
            [(l.lo[0] + l.hi[0]) / 2.0, (l.lo[1] + l.hi[1]) / 2.0],
            l.z,
        ));
        out.push(p);
    }
    // The box.
    let walls: Vec<&str> = model
        .walls
        .iter()
        .map(|w| match w {
            Wall::Pec => "PEC",
            Wall::Radiation => "radiation",
            Wall::Pml(_) => "PML",
            Wall::Magnetic => "symmetry",
        })
        .collect();
    let mut p = Part::new(
        "Solution box".into(),
        "Box",
        format!(
            "{} × {} × {} mm; walls -x {} +x {}, -y {} +y {}, -z {} +z {}; background εr {}",
            fmt_mm(model.hi[0] - model.lo[0]),
            fmt_mm(model.hi[1] - model.lo[1]),
            fmt_mm(model.hi[2] - model.lo[2]),
            walls[0],
            walls[1],
            walls[2],
            walls[3],
            walls[4],
            walls[5],
            model.er
        ),
        [0.25, 0.50, 0.90, 1.0],
        false,
    );
    p.wire_box(model.lo, model.hi);
    out.push(p);
    out
}

/// A cylinder cut by the boxes after it (later solids win): the section
/// left, when each cutting box spans the cylinder's length and what is
/// left of its section across (a castellation cut flush with the part's
/// side, a quarter at a corner). None: not cut.
#[allow(clippy::too_many_arguments)]
fn cut_cylinder(
    model: &Model,
    si: usize,
    axis: usize,
    c: [f64; 2],
    r: f64,
    lo: f64,
    hi: f64,
    tol: f64,
) -> Option<Vec<[f64; 2]>> {
    cut_planes(model, si, axis, c, r, lo, hi, tol).map(|(poly, _)| poly)
}

/// `cut_cylinder`, with the half-planes kept (axis in the section, the
/// line, keep the high side).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn cut_planes(
    model: &Model,
    si: usize,
    axis: usize,
    c: [f64; 2],
    r: f64,
    lo: f64,
    hi: f64,
    tol: f64,
) -> Option<(Vec<[f64; 2]>, Vec<(usize, f64, bool)>)> {
    let (u, v) = others(axis);
    let mut poly = capsule(c, c, r);
    let mut cut = false;
    let mut planes = Vec::new();
    for o in &model.solids[si + 1..] {
        let Shape::Box { lo: bl, hi: bh } = o.shape else {
            continue;
        };
        if bl[axis] > lo + tol || bh[axis] < hi - tol {
            continue;
        }
        let (b0, b1) = ([bl[u], bl[v]], [bh[u], bh[v]]);
        let ext = |k: usize| {
            (
                poly.iter().map(|p| p[k]).fold(f64::MAX, f64::min),
                poly.iter().map(|p| p[k]).fold(f64::MIN, f64::max),
            )
        };
        // The box covers the section across one in-plane direction: it is
        // a half-plane there; keep the side away from it.
        for k in 0..2 {
            let o_ = 1 - k;
            let (pl, ph) = ext(o_);
            if b0[o_] > pl + tol || b1[o_] < ph - tol {
                continue;
            }
            let (ql, qh) = ext(k);
            if b1[k] <= ql + tol || b0[k] >= qh - tol {
                break;
            }
            if b0[k] <= ql + tol && b1[k] >= qh - tol {
                return Some((Vec::new(), planes));
            }
            // Keep x_k >= b1 (box below) or x_k <= b0 (box above).
            let (at, keep_hi) = if b0[k] <= ql + tol {
                (b1[k], true)
            } else {
                (b0[k], false)
            };
            poly = clip_half(&poly, k, at, keep_hi);
            planes.push((k, at, keep_hi));
            cut = true;
            break;
        }
    }
    cut.then_some((poly, planes))
}

/// A dielectric box with the castellations cut into its sides (metal
/// cylinders after it, centred on its outline and cut flush by the boxes
/// after them): drawn layer by layer along their axis with the grooves
/// taken out, so the plated grooves show with the solder hidden. False
/// when there are none (draw the plain box).
fn notched_box(model: &Model, si: usize, lo: V, hi: V, tol: f64, part: &mut Part) -> bool {
    use i_overlay::core::fill_rule::FillRule;
    use i_overlay::core::overlay_rule::OverlayRule;
    use i_overlay::float::single::SingleFloatOverlay;
    let mut cuts: Vec<(usize, [f64; 2], f64, f64, f64)> = Vec::new();
    for (k, o) in model.solids.iter().enumerate().skip(si + 1) {
        if let (
            Fill::Pec { .. },
            Shape::Cyl {
                axis,
                c,
                r,
                lo: l,
                hi: h,
            },
        ) = (&o.fill, &o.shape)
        {
            let (u, v) = others(*axis);
            let on_edge = c[0] >= lo[u] - tol
                && c[0] <= hi[u] + tol
                && c[1] >= lo[v] - tol
                && c[1] <= hi[v] + tol
                && ((c[0] - lo[u]).abs() < tol
                    || (c[0] - hi[u]).abs() < tol
                    || (c[1] - lo[v]).abs() < tol
                    || (c[1] - hi[v]).abs() < tol);
            if on_edge
                && *l < hi[*axis] - tol
                && *h > lo[*axis] + tol
                && cut_cylinder(model, k, *axis, *c, *r, *l, *h, tol).is_some()
            {
                cuts.push((*axis, *c, *r, l.max(lo[*axis]), h.min(hi[*axis])));
            }
        }
    }
    let Some(axis) = cuts.first().map(|c| c.0) else {
        return false;
    };
    cuts.retain(|c| c.0 == axis);
    let (u, v) = others(axis);
    let mut zs: Vec<f64> = vec![lo[axis], hi[axis]];
    for c in &cuts {
        zs.push(c.3);
        zs.push(c.4);
    }
    zs.sort_by(f64::total_cmp);
    zs.dedup_by(|a, b| (*a - *b).abs() < tol);
    let rect: Vec<[f64; 2]> = vec![
        [lo[u], lo[v]],
        [hi[u], lo[v]],
        [hi[u], hi[v]],
        [lo[u], hi[v]],
    ];
    for w in zs.windows(2) {
        let (z0, z1) = (w[0], w[1]);
        let holes: Vec<Vec<[f64; 2]>> = cuts
            .iter()
            .filter(|c| c.3 <= z0 + tol && c.4 >= z1 - tol)
            .map(|c| capsule(c.1, c.1, c.2))
            .collect();
        if holes.is_empty() {
            let (mut a, mut b) = (lo, hi);
            a[axis] = z0;
            b[axis] = z1;
            part.cuboid(a, b);
            continue;
        }
        let subject = vec![rect.clone()];
        let shapes = subject.overlay(&holes, OverlayRule::Difference, FillRule::NonZero);
        for sh in shapes {
            let mut it = sh.into_iter();
            let Some(outer) = it.next() else { continue };
            let inner: Vec<Vec<[f64; 2]>> = it.collect();
            part.slab(axis, z0, z1, &outer, &inner);
        }
    }
    true
}

/// `outer` less `holes`: the pieces left, each an outline and its holes.
#[allow(clippy::type_complexity)]
pub(crate) fn subtract(
    outer: &[[f64; 2]],
    holes: &[Vec<[f64; 2]>],
) -> Vec<(Vec<[f64; 2]>, Vec<Vec<[f64; 2]>>)> {
    use i_overlay::core::fill_rule::FillRule;
    use i_overlay::core::overlay_rule::OverlayRule;
    use i_overlay::float::single::SingleFloatOverlay;
    if holes.is_empty() {
        return vec![(outer.to_vec(), Vec::new())];
    }
    let subject = vec![outer.to_vec()];
    let clip: Vec<Vec<[f64; 2]>> = holes.to_vec();
    subject
        .overlay(&clip, OverlayRule::Difference, FillRule::NonZero)
        .into_iter()
        .filter_map(|sh| {
            let mut it = sh.into_iter();
            let o = it.next()?;
            Some((o, it.collect()))
        })
        .collect()
}

/// Plating thickness drawn in a castellation's groove (25 um).
const PLATING: f64 = 25e-6;

/// A castellation's plating: the band between radius `r - PLATING` and
/// `r` on the part of the circle the half-planes keep.
fn groove_band(c: [f64; 2], r: f64, planes: &[(usize, f64, bool)]) -> Vec<[f64; 2]> {
    let n = 4 * SEG;
    let at = |rad: f64, i: usize| {
        let t = 2.0 * std::f64::consts::PI * i as f64 / n as f64;
        [c[0] + rad * t.cos(), c[1] + rad * t.sin()]
    };
    let kept = |p: [f64; 2]| {
        planes.iter().all(|&(k, a, hi)| {
            if hi {
                p[k] >= a - 1e-12
            } else {
                p[k] <= a + 1e-12
            }
        })
    };
    let ok: Vec<bool> = (0..n).map(|i| kept(at(r, i))).collect();
    // Start just after a gap, so the kept arc runs in one piece.
    let Some(start) = (0..n).find(|&i| ok[i] && !ok[(i + n - 1) % n]) else {
        return Vec::new();
    };
    let idx: Vec<usize> = (0..n)
        .map(|k| (start + k) % n)
        .take_while(|&i| ok[i])
        .collect();
    let mut out: Vec<[f64; 2]> = idx.iter().map(|&i| at(r, i)).collect();
    out.extend(idx.iter().rev().map(|&i| at(r - PLATING, i)));
    out
}

/// Sutherland-Hodgman against x_k >= at (keep_hi) or x_k <= at.
fn clip_half(poly: &[[f64; 2]], k: usize, at: f64, keep_hi: bool) -> Vec<[f64; 2]> {
    let ins = |p: &[f64; 2]| if keep_hi { p[k] >= at } else { p[k] <= at };
    let mut out = Vec::new();
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        let (ia, ib) = (ins(&a), ins(&b));
        if ia {
            out.push(a);
        }
        if ia != ib {
            let t = (at - a[k]) / (b[k] - a[k]);
            out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
        }
    }
    out
}

/// Where a sheet's drawn copper goes: on the side away from a dielectric
/// face it lies on (so the two do not fight), else centred.
fn sheet_span(model: &Model, s: &Sheet, tol: f64) -> (f64, f64) {
    let mut below = false;
    let mut above = false;
    for so in &model.solids {
        if let (Fill::Dielectric { .. }, Shape::Box { lo, hi }) = (&so.fill, &so.shape) {
            if (hi[s.axis] - s.at).abs() < tol {
                below = true;
            }
            if (lo[s.axis] - s.at).abs() < tol {
                above = true;
            }
        }
    }
    match (below, above) {
        (true, false) => (s.at, s.at + COPPER_T),
        (false, true) => (s.at - COPPER_T, s.at),
        _ => (s.at - COPPER_T / 2.0, s.at + COPPER_T / 2.0),
    }
}

/// The model as glTF binary (metres, z up as in the model; the viewer turns
/// it).
pub fn glb(model: &Model, title: &str) -> Vec<u8> {
    let parts = parts(model);
    let mut bin: Vec<u8> = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut materials = Vec::new();
    let mut meshes = Vec::new();
    let mut nodes = Vec::new();
    let pad4 = |b: &mut Vec<u8>| {
        while !b.len().is_multiple_of(4) {
            b.push(0);
        }
    };
    for p in &parts {
        if p.pos.is_empty() {
            continue;
        }
        // Positions.
        pad4(&mut bin);
        let off = bin.len();
        let mut mn = [f64::MAX; 3];
        let mut mx = [f64::MIN; 3];
        for q in &p.pos {
            for a in 0..3 {
                bin.extend_from_slice(&(q[a] as f32).to_le_bytes());
                mn[a] = mn[a].min(q[a] as f32 as f64);
                mx[a] = mx[a].max(q[a] as f32 as f64);
            }
        }
        views.push(
            json!({"buffer": 0, "byteOffset": off, "byteLength": bin.len() - off, "target": 34962}),
        );
        accessors.push(json!({"bufferView": views.len() - 1, "componentType": 5126, "count": p.pos.len(), "type": "VEC3", "min": mn, "max": mx}));
        let a_pos = accessors.len() - 1;
        // Normals.
        let off = bin.len();
        for q in &p.nrm {
            for c in q {
                bin.extend_from_slice(&(*c as f32).to_le_bytes());
            }
        }
        views.push(
            json!({"buffer": 0, "byteOffset": off, "byteLength": bin.len() - off, "target": 34962}),
        );
        accessors.push(json!({"bufferView": views.len() - 1, "componentType": 5126, "count": p.nrm.len(), "type": "VEC3"}));
        let a_nrm = accessors.len() - 1;
        // Indices.
        let off = bin.len();
        for i in &p.idx {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        views.push(
            json!({"buffer": 0, "byteOffset": off, "byteLength": bin.len() - off, "target": 34963}),
        );
        accessors.push(json!({"bufferView": views.len() - 1, "componentType": 5125, "count": p.idx.len(), "type": "SCALAR"}));
        let a_idx = accessors.len() - 1;
        let blend = p.colour[3] < 0.999;
        materials.push(json!({
            "name": p.name,
            "pbrMetallicRoughness": {
                "baseColorFactor": p.colour,
                "metallicFactor": if p.metal { 0.85 } else { 0.0 },
                "roughnessFactor": if p.metal { 0.35 } else { 0.8 },
            },
            "alphaMode": if blend { "BLEND" } else { "OPAQUE" },
            "doubleSided": true,
        }));
        meshes.push(json!({
            "name": p.name,
            "primitives": [{
                "attributes": {"POSITION": a_pos, "NORMAL": a_nrm},
                "indices": a_idx,
                "material": materials.len() - 1,
                "mode": if p.lines { 1 } else { 4 },
            }],
        }));
        let mut extras = json!({"group": p.group, "info": p.info, "name": p.name});
        if let Some(l) = p.label {
            extras["label"] = json!(l);
        }
        nodes.push(json!({"name": p.name, "mesh": meshes.len() - 1, "extras": extras}));
    }
    pad4(&mut bin);
    let doc = json!({
        "asset": {"version": "2.0", "generator": format!("Trace {}", env!("CARGO_PKG_VERSION"))},
        "scene": 0,
        "scenes": [{"name": title, "nodes": (0..nodes.len()).collect::<Vec<_>>()}],
        "nodes": nodes,
        "meshes": meshes,
        "materials": materials,
        "accessors": accessors,
        "bufferViews": views,
        "buffers": [{"byteLength": bin.len()}],
    });
    let mut js = serde_json::to_vec(&doc).unwrap_or_default();
    while !js.len().is_multiple_of(4) {
        js.push(b' ');
    }
    let total = 12 + 8 + js.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(js.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&js);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    out
}

/// The interactive page: the .glb inside it, three.js from its CDN.
pub fn html(model: &Model, title: &str) -> String {
    let data = base64(&glb(model, title));
    let esc = title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    // Dozens of port names hide what they name: off, to be ticked.
    let many = model.ports.len() + model.lumped.len() > 24;
    let labels = if many { "" } else { " checked" };
    VIEWER
        .replace(
            "id=\"optLabels\" checked",
            &format!("id=\"optLabels\"{labels}"),
        )
        .replace("__TITLE__", &esc)
        .replace("__GLB__", &data)
        .replace("__THREE_JS__", THREE_JS)
}

pub(crate) fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        s.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    s
}

// ---------------------------------------------------------------------
// Polygon triangulation with holes: ear clipping (after mapbox/earcut,
// ISC licence, without its z-order hash). Returns indices into `pts`;
// `holes` gives where each hole's points start (the outline first).

struct En {
    i: usize,
    x: f64,
    y: f64,
    prev: usize,
    next: usize,
    steiner: bool,
}

struct Ear {
    n: Vec<En>,
    tris: Vec<usize>,
}

impl Ear {
    fn insert(&mut self, i: usize, x: f64, y: f64, last: Option<usize>) -> usize {
        let k = self.n.len();
        self.n.push(En {
            i,
            x,
            y,
            prev: k,
            next: k,
            steiner: false,
        });
        if let Some(l) = last {
            let ln = self.n[l].next;
            self.n[k].next = ln;
            self.n[k].prev = l;
            self.n[ln].prev = k;
            self.n[l].next = k;
        }
        k
    }
    fn remove(&mut self, p: usize) {
        let (pp, pn) = (self.n[p].prev, self.n[p].next);
        self.n[pn].prev = pp;
        self.n[pp].next = pn;
    }
    fn area(&self, p: usize, q: usize, r: usize) -> f64 {
        let (p, q, r) = (&self.n[p], &self.n[q], &self.n[r]);
        (q.y - p.y) * (r.x - q.x) - (q.x - p.x) * (r.y - q.y)
    }
    fn equals(&self, a: usize, b: usize) -> bool {
        self.n[a].x == self.n[b].x && self.n[a].y == self.n[b].y
    }
    fn list(
        &mut self,
        pts: &[[f64; 2]],
        start: usize,
        end: usize,
        clockwise: bool,
    ) -> Option<usize> {
        let mut sum = 0.0;
        let mut j = end - 1;
        for i in start..end {
            sum += (pts[j][0] - pts[i][0]) * (pts[i][1] + pts[j][1]);
            j = i;
        }
        let mut last = None;
        if clockwise == (sum > 0.0) {
            for (i, p) in pts.iter().enumerate().take(end).skip(start) {
                last = Some(self.insert(i, p[0], p[1], last));
            }
        } else {
            for i in (start..end).rev() {
                last = Some(self.insert(i, pts[i][0], pts[i][1], last));
            }
        }
        if let Some(l) = last {
            if self.equals(l, self.n[l].next) {
                let nx = self.n[l].next;
                self.remove(l);
                return Some(nx);
            }
        }
        last
    }
    fn filter(&mut self, start: usize, end: Option<usize>) -> usize {
        let mut end = end.unwrap_or(start);
        let mut p = start;
        loop {
            let mut again = false;
            let (pp, pn) = (self.n[p].prev, self.n[p].next);
            if !self.n[p].steiner && (self.equals(p, pn) || self.area(pp, p, pn) == 0.0) {
                self.remove(p);
                p = pp;
                end = pp;
                if p == self.n[p].next {
                    break;
                }
                again = true;
            } else {
                p = pn;
            }
            if !(again || p != end) {
                break;
            }
        }
        end
    }
    fn point_in_tri(a: (f64, f64), b: (f64, f64), c: (f64, f64), p: (f64, f64)) -> bool {
        (c.0 - p.0) * (a.1 - p.1) >= (a.0 - p.0) * (c.1 - p.1)
            && (a.0 - p.0) * (b.1 - p.1) >= (b.0 - p.0) * (a.1 - p.1)
            && (b.0 - p.0) * (c.1 - p.1) >= (c.0 - p.0) * (b.1 - p.1)
    }
    fn xy(&self, k: usize) -> (f64, f64) {
        (self.n[k].x, self.n[k].y)
    }
    fn is_ear(&self, ear: usize) -> bool {
        let (a, b, c) = (self.n[ear].prev, ear, self.n[ear].next);
        if self.area(a, b, c) >= 0.0 {
            return false;
        }
        let (pa, pb, pc) = (self.xy(a), self.xy(b), self.xy(c));
        let x0 = pa.0.min(pb.0).min(pc.0);
        let y0 = pa.1.min(pb.1).min(pc.1);
        let x1 = pa.0.max(pb.0).max(pc.0);
        let y1 = pa.1.max(pb.1).max(pc.1);
        let mut p = self.n[c].next;
        while p != a {
            let pp = self.xy(p);
            if pp.0 >= x0
                && pp.0 <= x1
                && pp.1 >= y0
                && pp.1 <= y1
                && Self::point_in_tri(pa, pb, pc, pp)
                && self.area(self.n[p].prev, p, self.n[p].next) >= 0.0
            {
                return false;
            }
            p = self.n[p].next;
        }
        true
    }
    fn sign(x: f64) -> i32 {
        if x > 0.0 {
            1
        } else if x < 0.0 {
            -1
        } else {
            0
        }
    }
    fn on_seg(&self, p: usize, q: usize, r: usize) -> bool {
        let (p, q, r) = (self.xy(p), self.xy(q), self.xy(r));
        q.0 <= p.0.max(r.0) && q.0 >= p.0.min(r.0) && q.1 <= p.1.max(r.1) && q.1 >= p.1.min(r.1)
    }
    fn intersects(&self, p1: usize, q1: usize, p2: usize, q2: usize) -> bool {
        let o1 = Self::sign(self.area(p1, q1, p2));
        let o2 = Self::sign(self.area(p1, q1, q2));
        let o3 = Self::sign(self.area(p2, q2, p1));
        let o4 = Self::sign(self.area(p2, q2, q1));
        (o1 != o2 && o3 != o4)
            || (o1 == 0 && self.on_seg(p1, p2, q1))
            || (o2 == 0 && self.on_seg(p1, q2, q1))
            || (o3 == 0 && self.on_seg(p2, p1, q2))
            || (o4 == 0 && self.on_seg(p2, q1, q2))
    }
    fn locally_inside(&self, a: usize, b: usize) -> bool {
        let (ap, an) = (self.n[a].prev, self.n[a].next);
        if self.area(ap, a, an) < 0.0 {
            self.area(a, b, an) >= 0.0 && self.area(a, ap, b) >= 0.0
        } else {
            self.area(a, b, ap) < 0.0 || self.area(a, an, b) < 0.0
        }
    }
    fn middle_inside(&self, a: usize, b: usize) -> bool {
        let mut p = a;
        let mut inside = false;
        let px = (self.n[a].x + self.n[b].x) / 2.0;
        let py = (self.n[a].y + self.n[b].y) / 2.0;
        loop {
            let (x, y) = self.xy(p);
            let (nx, ny) = self.xy(self.n[p].next);
            if ((y > py) != (ny > py)) && ny != y && px < (nx - x) * (py - y) / (ny - y) + x {
                inside = !inside;
            }
            p = self.n[p].next;
            if p == a {
                break;
            }
        }
        inside
    }
    fn intersects_polygon(&self, a: usize, b: usize) -> bool {
        let mut p = a;
        loop {
            let pn = self.n[p].next;
            if self.n[p].i != self.n[a].i
                && self.n[pn].i != self.n[a].i
                && self.n[p].i != self.n[b].i
                && self.n[pn].i != self.n[b].i
                && self.intersects(p, pn, a, b)
            {
                return true;
            }
            p = pn;
            if p == a {
                return false;
            }
        }
    }
    fn valid_diagonal(&self, a: usize, b: usize) -> bool {
        let (an, ap) = (self.n[a].next, self.n[a].prev);
        let (bn, bp) = (self.n[b].next, self.n[b].prev);
        self.n[an].i != self.n[b].i
            && self.n[ap].i != self.n[b].i
            && !self.intersects_polygon(a, b)
            && ((self.locally_inside(a, b)
                && self.locally_inside(b, a)
                && self.middle_inside(a, b)
                && (self.area(ap, a, bp) != 0.0 || self.area(a, bp, b) != 0.0))
                || (self.equals(a, b) && self.area(ap, a, an) > 0.0 && self.area(bp, b, bn) > 0.0))
    }
    fn split(&mut self, a: usize, b: usize) -> usize {
        let (ai, ax, ay) = (self.n[a].i, self.n[a].x, self.n[a].y);
        let (bi, bx, by) = (self.n[b].i, self.n[b].x, self.n[b].y);
        let a2 = self.n.len();
        self.n.push(En {
            i: ai,
            x: ax,
            y: ay,
            prev: a2,
            next: a2,
            steiner: false,
        });
        let b2 = self.n.len();
        self.n.push(En {
            i: bi,
            x: bx,
            y: by,
            prev: b2,
            next: b2,
            steiner: false,
        });
        let an = self.n[a].next;
        let bp = self.n[b].prev;
        self.n[a].next = b;
        self.n[b].prev = a;
        self.n[a2].next = an;
        self.n[an].prev = a2;
        self.n[b2].next = a2;
        self.n[a2].prev = b2;
        self.n[bp].next = b2;
        self.n[b2].prev = bp;
        b2
    }
    fn cure(&mut self, start: usize) -> usize {
        let mut start = start;
        let mut p = start;
        loop {
            let a = self.n[p].prev;
            let pn = self.n[p].next;
            let b = self.n[pn].next;
            if !self.equals(a, b)
                && self.intersects(a, p, pn, b)
                && self.locally_inside(a, b)
                && self.locally_inside(b, a)
            {
                self.tris.extend([self.n[a].i, self.n[p].i, self.n[b].i]);
                self.remove(p);
                self.remove(pn);
                p = b;
                start = b;
            }
            p = self.n[p].next;
            if p == start {
                break;
            }
        }
        self.filter(p, None)
    }
    fn split_earcut(&mut self, start: usize, depth: usize) {
        let mut a = start;
        loop {
            let mut b = self.n[self.n[a].next].next;
            while b != self.n[a].prev {
                if self.n[a].i != self.n[b].i && self.valid_diagonal(a, b) {
                    let c = self.split(a, b);
                    let an = self.n[a].next;
                    let a = self.filter(a, Some(an));
                    let cn = self.n[c].next;
                    let c = self.filter(c, Some(cn));
                    self.linked(a, 0, depth + 1);
                    self.linked(c, 0, depth + 1);
                    return;
                }
                b = self.n[b].next;
            }
            a = self.n[a].next;
            if a == start {
                return;
            }
        }
    }
    fn linked(&mut self, ear: usize, pass: u8, depth: usize) {
        if depth > 64 {
            return;
        }
        let mut ear = ear;
        let mut stop = ear;
        while self.n[ear].prev != self.n[ear].next {
            let (prev, next) = (self.n[ear].prev, self.n[ear].next);
            if self.is_ear(ear) {
                self.tris
                    .extend([self.n[prev].i, self.n[ear].i, self.n[next].i]);
                self.remove(ear);
                ear = self.n[next].next;
                stop = ear;
                continue;
            }
            ear = next;
            if ear == stop {
                match pass {
                    0 => {
                        let e = self.filter(ear, None);
                        self.linked(e, 1, depth + 1);
                    }
                    1 => {
                        let e = self.filter(ear, None);
                        let e = self.cure(e);
                        self.linked(e, 2, depth + 1);
                    }
                    _ => self.split_earcut(ear, depth),
                }
                break;
            }
        }
    }
    fn leftmost(&self, start: usize) -> usize {
        let mut p = start;
        let mut l = start;
        loop {
            if self.n[p].x < self.n[l].x
                || (self.n[p].x == self.n[l].x && self.n[p].y < self.n[l].y)
            {
                l = p;
            }
            p = self.n[p].next;
            if p == start {
                return l;
            }
        }
    }
    fn sector_contains(&self, m: usize, p: usize) -> bool {
        self.area(self.n[m].prev, m, self.n[p].prev) < 0.0
            && self.area(self.n[p].next, m, self.n[m].next) < 0.0
    }
    fn bridge(&self, hole: usize, outer: usize) -> Option<usize> {
        let (hx, hy) = self.xy(hole);
        let mut p = outer;
        let mut qx = f64::NEG_INFINITY;
        let mut m: Option<usize> = None;
        loop {
            let pn = self.n[p].next;
            let (px, py) = self.xy(p);
            let (nx, ny) = self.xy(pn);
            if hy <= py && hy >= ny && ny != py {
                let x = px + (hy - py) * (nx - px) / (ny - py);
                if x <= hx && x > qx {
                    qx = x;
                    m = Some(if px < nx { p } else { pn });
                    if x == hx {
                        return m;
                    }
                }
            }
            p = pn;
            if p == outer {
                break;
            }
        }
        let mut m = m?;
        let stop = m;
        let (mx, my) = self.xy(m);
        let mut tan_min = f64::INFINITY;
        p = m;
        loop {
            let (px, py) = self.xy(p);
            if hx >= px
                && px >= mx
                && hx != px
                && Self::point_in_tri(
                    (if hy < my { hx } else { qx }, hy),
                    (mx, my),
                    (if hy < my { qx } else { hx }, hy),
                    (px, py),
                )
            {
                let tan = (hy - py).abs() / (hx - px);
                if self.locally_inside(p, hole)
                    && (tan < tan_min
                        || (tan == tan_min
                            && (px > self.n[m].x
                                || (px == self.n[m].x && self.sector_contains(m, p)))))
                {
                    m = p;
                    tan_min = tan;
                }
            }
            p = self.n[p].next;
            if p == stop {
                break;
            }
        }
        Some(m)
    }
}

fn earcut(pts: &[[f64; 2]], holes: &[usize]) -> Vec<usize> {
    let mut e = Ear {
        n: Vec::with_capacity(pts.len() * 2),
        tris: Vec::new(),
    };
    let outer_len = holes.first().copied().unwrap_or(pts.len());
    if outer_len < 3 {
        return Vec::new();
    }
    let Some(mut outer) = e.list(pts, 0, outer_len, true) else {
        return Vec::new();
    };
    if e.n[outer].next == e.n[outer].prev {
        return Vec::new();
    }
    let mut queue = Vec::new();
    for (k, &s) in holes.iter().enumerate() {
        let end = holes.get(k + 1).copied().unwrap_or(pts.len());
        if end - s < 3 {
            continue;
        }
        if let Some(l) = e.list(pts, s, end, false) {
            if l == e.n[l].next {
                e.n[l].steiner = true;
            }
            queue.push(e.leftmost(l));
        }
    }
    queue.sort_by(|&a, &b| e.n[a].x.total_cmp(&e.n[b].x));
    for h in queue {
        if let Some(b) = e.bridge(h, outer) {
            let br = e.split(b, h);
            let brn = e.n[br].next;
            e.filter(br, Some(brn));
            let bn = e.n[b].next;
            outer = e.filter(b, Some(bn));
        }
    }
    e.linked(outer, 0, 0);
    e.tris
}

const VIEWER: &str = include_str!("view3d.html");

/// three.js and the addons the pages use, in one script: the pages open
/// without a network (a viewer that blocks remote scripts showed them
/// blank).
pub(crate) const THREE_JS: &str = include_str!("three-0.160.0.min.js");

#[cfg(test)]
mod tests {
    use super::*;

    fn tri_area(pts: &[[f64; 2]], t: &[usize]) -> f64 {
        t.chunks(3)
            .map(|c| {
                let (a, b, d) = (pts[c[0]], pts[c[1]], pts[c[2]]);
                ((b[0] - a[0]) * (d[1] - a[1]) - (d[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
            })
            .sum()
    }

    #[test]
    fn earcut_square_with_round_hole() {
        let mut pts = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let hole = capsule([5.0, 5.0], [5.0, 5.0], 2.0);
        let start = pts.len();
        pts.extend(hole.iter().copied());
        let t = earcut(&pts, &[start]);
        let n = hole.len() as f64;
        let hole_area = 0.5 * n * 4.0 * (2.0 * std::f64::consts::PI / n).sin();
        let a = tri_area(&pts, &t);
        assert!((a - (100.0 - hole_area)).abs() < 1e-6, "area {a}");
    }

    #[test]
    fn earcut_concave_inset_patch() {
        // The inset patch outline (concave, eight corners).
        let pts = vec![
            [0.0, 0.0],
            [4.0, 0.0],
            [4.0, 3.0],
            [6.0, 3.0],
            [6.0, 0.0],
            [10.0, 0.0],
            [10.0, 8.0],
            [0.0, 8.0],
        ];
        let t = earcut(&pts, &[]);
        assert_eq!(t.len(), 6 * 3);
        assert!((tri_area(&pts, &t) - (80.0 - 6.0)).abs() < 1e-9);
    }

    #[test]
    fn glb_of_the_rhcp_patch_is_valid() {
        let m = crate::bench::patch_rhcp_waveport();
        let b = glb(&m, "rhcp");
        assert_eq!(&b[0..4], b"glTF");
        let total = u32::from_le_bytes([b[8], b[9], b[10], b[11]]) as usize;
        assert_eq!(total, b.len());
        let jl = u32::from_le_bytes([b[12], b[13], b[14], b[15]]) as usize;
        let doc: serde_json::Value = serde_json::from_slice(&b[20..20 + jl]).unwrap();
        let names: Vec<String> = doc["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["name"].as_str().unwrap().to_string())
            .collect();
        assert!(
            names.iter().any(|n| n.starts_with("Coax shield")),
            "{names:?}"
        );
        assert!(names.iter().any(|n| n.starts_with("Pin")), "{names:?}");
        assert!(names.iter().any(|n| n == "Wave port Coax"), "{names:?}");
        let h = html(&m, "rhcp");
        assert!(h.contains("three") && !h.contains("__GLB__"));
    }
}
