//! Field maps of the 3D FEM on fine cut planes, and their comparison with
//! HFSS: which planes to keep for a model, the files HFSS's field
//! calculator exports (`PLANE_E_0.fld`: a vector at one phase), how closely
//! two maps agree, pictures of both side by side through the cycle, and a
//! file to keep a map in (`.tracefield`).

use crate::emfield::{self, Cut, FieldMap, Plane, Quantity, Raster};
use crate::fem3d::{Model, PlaneAsk, Shape, Wall};
use std::collections::BTreeMap;
use std::io::{Read, Write};

/// Metres in a mil.
const MIL: f64 = 25.4e-6;
const MM: f64 = 1e-3;

fn steps(lo: f64, hi: f64, n: usize) -> Vec<f64> {
    (0..=n)
        .map(|k| lo + (hi - lo) * k as f64 / n as f64)
        .collect()
}

/// The planes worth looking at in a model: just over each level of driven
/// copper (its current), midway between the levels, and two side views
/// through the middle of the uppermost copper. Half a model gives planes
/// over both halves.
pub fn planes_for(model: &Model) -> Vec<PlaneAsk> {
    // The box without its absorbing layers, both halves of it.
    let mut lo: [f64; 3] = std::array::from_fn(|a| model.lo[a] + model.walls[2 * a].pml());
    let mut hi: [f64; 3] = std::array::from_fn(|a| model.hi[a] - model.walls[2 * a + 1].pml());
    for a in 0..3 {
        if model.walls[2 * a] == Wall::Magnetic {
            lo[a] = 2.0 * model.lo[a] - hi[a];
        } else if model.walls[2 * a + 1] == Wall::Magnetic {
            hi[a] = 2.0 * model.hi[a] - lo[a];
        }
    }
    let flat: Vec<_> = (model.sheets.iter())
        .filter(|s| s.axis == 2 && (s.poly.len() > 2 || s.disc.is_some()))
        .collect();
    let bounds = |s: &crate::fem3d::Sheet| -> [f64; 4] {
        if let Some((c, r)) = s.disc {
            return [c[0] - r, c[1] - r, c[0] + r, c[1] + r];
        }
        (s.poly.iter()).fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
            [
                b[0].min(p[0]),
                b[1].min(p[1]),
                b[2].max(p[0]),
                b[3].max(p[1]),
            ]
        })
    };
    let mut out = Vec::new();
    let mid: [f64; 3] = std::array::from_fn(|a| (lo[a] + hi[a]) / 2.0);
    let mut at = mid;
    let mut window = [lo, hi];
    if !flat.is_empty() {
        let pad = 5.0 * MM;
        let all = flat.iter().map(|s| bounds(s)).fold(
            [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
            |b, q| {
                [
                    b[0].min(q[0]),
                    b[1].min(q[1]),
                    b[2].max(q[2]),
                    b[3].max(q[3]),
                ]
            },
        );
        for a in 0..2 {
            let (mut l, mut h) = (all[a], all[a + 2]);
            if model.walls[2 * a] == Wall::Magnetic {
                l = 2.0 * model.lo[a] - h;
            } else if model.walls[2 * a + 1] == Wall::Magnetic {
                h = 2.0 * model.hi[a] - l;
            }
            window[0][a] = (l - pad).max(lo[a]);
            window[1][a] = (h + pad).min(hi[a]);
        }
        let mut levels: Vec<(f64, bool)> = Vec::new();
        for s in &flat {
            match levels.iter_mut().find(|l| (l.0 - s.at).abs() < 1e-6) {
                Some(l) => l.1 |= s.net != 0,
                None => levels.push((s.at, s.net != 0)),
            }
        }
        levels.sort_by(|a, b| b.0.total_cmp(&a.0));
        let top = levels[0].0;
        let low = levels[levels.len() - 1].0;
        window[0][2] = (low - 5.0 * MM).max(lo[2]);
        window[1][2] = (top + 15.0 * MM).min(hi[2]);
        // The uppermost driven copper's middle, its largest piece.
        let area = |b: [f64; 4]| (b[2] - b[0]) * (b[3] - b[1]);
        if let Some(b) = (flat.iter())
            .filter(|s| s.net != 0)
            .map(|s| (s.at, bounds(s)))
            .max_by(|a, b| (a.0.total_cmp(&b.0)).then(area(a.1).total_cmp(&area(b.1))))
        {
            at = [(b.1[0] + b.1[2]) / 2.0, (b.1[1] + b.1[3]) / 2.0, b.0];
        }
        let grid = |a: usize| {
            let long = (window[1][0] - window[0][0]).max(window[1][1] - window[0][1]);
            let len = window[1][a] - window[0][a];
            steps(
                window[0][a],
                window[1][a],
                ((len / long * 240.0) as usize).max(8),
            )
        };
        for (i, &(z, driven)) in levels.iter().enumerate() {
            let below = levels.get(i + 1).map(|l| z - l.0);
            if driven {
                let gap = i.checked_sub(1).map_or(1.0, |j| levels[j].0 - z);
                let up = (0.1 * MM).min(gap / 4.0);
                out.push(PlaneAsk {
                    name: format!("Just over the copper at {:.2} mm", z / MM),
                    axis: 2,
                    at: z + up,
                    u: grid(0),
                    v: grid(1),
                });
            }
            if let Some(d) = below {
                out.push(PlaneAsk {
                    name: format!("Between the copper, at {:.2} mm", (z - d * 0.45) / MM),
                    axis: 2,
                    at: z - d * 0.45,
                    u: grid(0),
                    v: grid(1),
                });
            }
        }
    }
    let across = |a: usize, n: usize| steps(window[0][a], window[1][a], n);
    out.push(PlaneAsk {
        name: format!("Side view at x {:.2} mm", at[0] / MM),
        axis: 0,
        at: at[0],
        u: across(1, 240),
        v: across(2, 100),
    });
    out.push(PlaneAsk {
        name: format!("Side view at y {:.2} mm", at[1] / MM),
        axis: 1,
        at: at[1],
        u: across(0, 240),
        v: across(2, 100),
    });
    if flat.is_empty() {
        out.push(PlaneAsk {
            name: format!("From above, at z {:.2} mm", at[2] / MM),
            axis: 2,
            at: at[2],
            u: across(0, 200),
            v: across(1, 200),
        });
    }
    out
}

/// The planes of a map (one read from HFSS), to have Trace keep the same.
pub fn same_planes(m: &FieldMap) -> Vec<PlaneAsk> {
    (m.planes.iter())
        .map(|p| {
            let (axis, at) = match p.cut {
                Cut::Yz { x } => (0, x),
                Cut::Xz { y } => (1, y),
                Cut::Xy { z } => (2, -z),
            };
            PlaneAsk {
                name: p.name.clone(),
                axis,
                at: at * MIL,
                u: p.u.iter().map(|u| u * MIL).collect(),
                v: p.v.iter().rev().map(|v| -v * MIL).collect(),
            }
        })
        .collect()
}

/// An empty plane at an asked one's nodes: values not known yet (NaN).
pub fn blank(a: &PlaneAsk) -> Plane {
    let n = a.u.len() * a.v.len();
    let none = || vec![[f32::NAN; 2]; n];
    let at = a.at / MIL;
    Plane {
        name: a.name.clone(),
        cut: match a.axis {
            0 => Cut::Yz { x: at },
            1 => Cut::Xz { y: at },
            _ => Cut::Xy { z: -at },
        },
        u: a.u.iter().map(|u| u / MIL).collect(),
        // Down the picture: from the top.
        v: a.v.iter().rev().map(|v| -v / MIL).collect(),
        e: std::array::from_fn(|_| none()),
        h: std::array::from_fn(|_| none()),
        er: vec![1.0; n],
        metal: vec![false; n],
        over: true,
    }
}

/// The copper's outlines on a plane, both halves: sheets near a horizontal
/// one, the lines sheets make in a side view (mil, as the plane's nodes).
pub fn outlines(model: &Model, a: &PlaneAsk) -> Vec<Vec<[f64; 2]>> {
    let mut out: Vec<Vec<[f64; 2]>> = Vec::new();
    let (cu, cv) = match a.axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let mirror = |ax: usize| {
        [(0, model.lo[ax]), (1, model.hi[ax])]
            .into_iter()
            .find(|(s, _)| model.walls[2 * ax + s] == Wall::Magnetic)
            .map(|(_, w)| w)
    };
    // The plane's place in the half that is modelled.
    let at = match mirror(a.axis) {
        Some(w) if a.at < model.lo[a.axis] || a.at > model.hi[a.axis] => 2.0 * w - a.at,
        _ => a.at,
    };
    let mut put = |l: Vec<[f64; 2]>| {
        for (fu, fv) in [(false, false), (true, false), (false, true), (true, true)] {
            let (mu, mv) = (mirror(cu), mirror(cv));
            if (fu && mu.is_none()) || (fv && mv.is_none()) {
                continue;
            }
            out.push(
                l.iter()
                    .map(|p| {
                        let u = if fu {
                            2.0 * mu.unwrap_or(0.0) - p[0]
                        } else {
                            p[0]
                        };
                        let v = if fv {
                            2.0 * mv.unwrap_or(0.0) - p[1]
                        } else {
                            p[1]
                        };
                        [u / MIL, -v / MIL]
                    })
                    .collect(),
            );
        }
    };
    for s in model.sheets.iter().filter(|s| s.axis == 2) {
        let ring: Vec<[f64; 2]> = match s.disc {
            Some((c, r)) => (0..=48)
                .map(|k| {
                    let t = std::f64::consts::TAU * k as f64 / 48.0;
                    [c[0] + r * t.cos(), c[1] + r * t.sin()]
                })
                .collect(),
            None => s.poly.iter().chain(s.poly.first()).copied().collect(),
        };
        if a.axis == 2 {
            if s.net != 0 {
                put(ring);
            }
            continue;
        }
        // Where the outline crosses the plane.
        let (along, cross) = if a.axis == 0 { (1, 0) } else { (0, 1) };
        // A hair inside, where the plane runs along an edge.
        let mut cuts: Vec<f64> = (ring.windows(2))
            .filter_map(|w| {
                let (p, q) = (w[0][cross] - at - 1e-7, w[1][cross] - at - 1e-7);
                ((p < 0.0) != (q < 0.0))
                    .then(|| w[0][along] + (w[1][along] - w[0][along]) * p / (p - q))
            })
            .collect();
        cuts.sort_by(f64::total_cmp);
        for c in cuts.chunks_exact(2) {
            put(vec![[c[0], s.at], [c[1], s.at]]);
        }
    }
    // The dielectrics' edges in a side view.
    if a.axis != 2 {
        for s in &model.solids {
            if let (Shape::Box { lo, hi }, crate::fem3d::Fill::Dielectric { er, .. }) =
                (&s.shape, s.fill)
            {
                if er > 1.01 && lo[a.axis] <= at + 1e-9 && hi[a.axis] >= at - 1e-9 {
                    put(vec![
                        [lo[cu], lo[cv]],
                        [hi[cu], lo[cv]],
                        [hi[cu], hi[cv]],
                        [lo[cu], hi[cv]],
                        [lo[cu], lo[cv]],
                    ]);
                }
            }
        }
    }
    out
}

/// One exported file: its points (m) and vectors.
fn read_fld(text: &str) -> Vec<([f64; 3], [f64; 3])> {
    let mut rows: Vec<([f64; 3], [f64; 3])> = Vec::new();
    for l in text.lines() {
        let mut n = [0.0f64; 6];
        let mut k = 0;
        for t in l.split(|c: char| c.is_whitespace() || c == ',') {
            if t.is_empty() {
                continue;
            }
            match t.parse::<f64>() {
                Ok(v) if k < 6 => {
                    n[k] = v;
                    k += 1;
                }
                _ => {
                    k = 0;
                    break;
                }
            }
        }
        if k == 6 && n[..3].iter().all(|v| v.is_finite()) {
            rows.push(([n[0], n[1], n[2]], [n[3], n[4], n[5]]));
        }
    }
    // Points in the model's units (mm) rather than metres: no board or
    // antenna here is metres across, none under a thousandth.
    let far = (rows.iter())
        .flat_map(|r| r.0)
        .fold(0.0f64, |a, v| a.max(v.abs()));
    if far > 1.0 {
        for r in &mut rows {
            r.0 = r.0.map(|v| v * MM);
        }
    }
    rows
}

/// The distinct values among sorted ones (within a micron).
fn distinct(mut v: Vec<f64>) -> Vec<f64> {
    v.sort_by(f64::total_cmp);
    v.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    v
}

/// A map from HFSS's exports, by file name: `PLANE_E_0.fld` and
/// `PLANE_E_90.fld` (E at phase 0 and 90 degrees), H likewise. From the two
/// come the field's real and imaginary parts, and so every phase.
pub fn from_hfss(files: &[(String, String)], f_ghz: f64) -> Result<FieldMap, String> {
    type Pair = [Option<Vec<([f64; 3], [f64; 3])>>; 4];
    let mut by: BTreeMap<String, (usize, Pair)> = BTreeMap::new();
    for (i, (name, text)) in files.iter().enumerate() {
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let Some(stem) = base.strip_suffix(".fld") else {
            continue;
        };
        let slot = [("_E_0", 0), ("_E_90", 1), ("_H_0", 2), ("_H_90", 3)]
            .into_iter()
            .find_map(|(e, k)| stem.strip_suffix(e).map(|p| (p, k)));
        let Some((plane, k)) = slot else { continue };
        by.entry(plane.to_string())
            .or_insert((i, Default::default()))
            .1[k] = Some(read_fld(text));
    }
    let mut planes = Vec::new();
    for (name, (_, sets)) in by {
        let Some(first) = sets.iter().flatten().find(|r| !r.is_empty()) else {
            continue;
        };
        let ax: [Vec<f64>; 3] =
            std::array::from_fn(|a| distinct(first.iter().map(|r| r.0[a]).collect()));
        let Some(axis) = (0..3).find(|&a| ax[a].len() == 1) else {
            return Err(format!("{name}: its points do not lie in one plane"));
        };
        let (cu, cv) = match axis {
            0 => (1, 2),
            1 => (0, 2),
            _ => (0, 1),
        };
        let ask = PlaneAsk {
            name: name.replace('_', " "),
            axis,
            at: ax[axis][0],
            u: ax[cu].clone(),
            v: ax[cv].clone(),
        };
        let mut p = blank(&ask);
        let (nu, nv) = (ask.u.len(), ask.v.len());
        let near = |v: &[f64], x: f64| -> Option<usize> {
            let k = v.partition_point(|&a| a < x - 1e-6);
            (k < v.len() && (v[k] - x).abs() < 2e-6).then_some(k)
        };
        for (k, rows) in sets.iter().enumerate() {
            let field = if k < 2 { &mut p.e } else { &mut p.h };
            for (at, val) in rows.iter().flatten() {
                let (Some(i), Some(j)) = (near(&ask.u, at[cu]), near(&ask.v, at[cv])) else {
                    continue;
                };
                let n = (nv - 1 - j) * nu + i;
                for c in 0..3 {
                    // Re{F e^{jwt}} at 90 degrees is minus the imaginary part.
                    field[c][n][k % 2] = if k % 2 == 0 { val[c] } else { -val[c] } as f32;
                }
            }
        }
        // Inside metal HFSS writes zeros.
        for n in 0..nu * nv {
            for field in [&mut p.e, &mut p.h] {
                if (0..3).all(|c| field[c][n] == [0.0, 0.0]) {
                    for part in field.iter_mut() {
                        part[n] = [f32::NAN; 2];
                    }
                }
            }
        }
        planes.push(p);
    }
    if planes.is_empty() {
        return Err("no field files (PLANE_E_0.fld and so on) in it".into());
    }
    // Horizontal planes first, from the top, then the side views.
    planes.sort_by(|a, b| {
        let key = |p: &Plane| match p.cut {
            Cut::Xy { z } => (0, z),
            Cut::Yz { x } => (1, x),
            Cut::Xz { y } => (2, y),
        };
        let (x, y) = (key(a), key(b));
        x.0.cmp(&y.0).then(x.1.total_cmp(&y.1))
    });
    let n = planes.len();
    Ok(FieldMap {
        f_ghz,
        title: "HFSS".into(),
        planes,
        outlines: vec![Vec::new(); n],
        reference: None,
    })
}

/// How two maps agree on one plane.
#[derive(Clone, Debug, PartialEq)]
pub struct Agreement {
    pub plane: String,
    /// E, then H: the likeness of the two patterns, amplitude, direction
    /// and phase together (1: the same but for level and one common phase).
    pub like: [f64; 2],
    /// This map's level over the reference's, dB (rms over the plane).
    pub level_db: [f64; 2],
    /// This map's common phase ahead of the reference's, degrees.
    pub ahead: [f64; 2],
    /// Points both have.
    pub points: usize,
}

fn overlap(a: &[Vec<[f32; 2]>; 3], b: &[Vec<[f32; 2]>; 3]) -> ([f64; 4], usize) {
    // Σ a* b (re, im), Σ|a|², Σ|b|².
    let mut s = [0.0f64; 4];
    let mut n = 0;
    for i in 0..a[0].len().min(b[0].len()) {
        let val = |f: &[Vec<[f32; 2]>; 3]| -> [[f64; 2]; 3] {
            std::array::from_fn(|c| f[c][i].map(f64::from))
        };
        let (x, y) = (val(a), val(b));
        if x.iter().chain(&y).flatten().any(|v| !v.is_finite()) {
            continue;
        }
        n += 1;
        for c in 0..3 {
            s[0] += x[c][0] * y[c][0] + x[c][1] * y[c][1];
            s[1] += x[c][0] * y[c][1] - x[c][1] * y[c][0];
            s[2] += x[c][0].powi(2) + x[c][1].powi(2);
            s[3] += y[c][0].powi(2) + y[c][1].powi(2);
        }
    }
    (s, n)
}

impl FieldMap {
    /// Puts `other` beside this map, plane by plane on the same nodes, its
    /// phase turned by the one common angle that fits best (the two need
    /// not start their phase at the same place in the feed). Returns that
    /// angle, degrees.
    pub fn set_reference(&mut self, mut other: FieldMap) -> Result<f64, String> {
        let mut order = Vec::new();
        for p in &self.planes {
            let k = (other.planes.iter())
                .position(|o| {
                    let same = |a: &[f64], b: &[f64]| {
                        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.2)
                    };
                    o.name == p.name && same(&o.u, &p.u) && same(&o.v, &p.v)
                })
                .ok_or(format!("{}: not on the same points in both", p.name))?;
            order.push(other.planes[k].clone());
        }
        other.planes = order;
        other.outlines = self.outlines.clone();
        let (mut re, mut im) = (0.0, 0.0);
        for (a, b) in self.planes.iter().zip(&mut other.planes) {
            b.er.clone_from(&a.er);
            b.metal.clone_from(&a.metal);
            let (s, _) = overlap(&a.e, &b.e);
            let k = 1.0 / (s[2] * s[3]).sqrt().max(1e-300);
            re += s[0] * k;
            im += s[1] * k;
        }
        // Σ a* b has the reference's phase over ours: turn it back.
        let turn = im.atan2(re);
        let (sn, cs) = (-turn).sin_cos();
        for p in &mut other.planes {
            for part in p.e.iter_mut().chain(p.h.iter_mut()) {
                for v in part.iter_mut() {
                    let (a, b) = (v[0] as f64, v[1] as f64);
                    *v = [(a * cs - b * sn) as f32, (a * sn + b * cs) as f32];
                }
            }
        }
        self.reference = Some(Box::new(other));
        Ok(turn.to_degrees())
    }

    /// How closely the map and its reference agree, plane by plane.
    pub fn agreement(&self) -> Vec<Agreement> {
        let Some(r) = &self.reference else {
            return Vec::new();
        };
        (self.planes.iter().zip(&r.planes))
            .map(|(a, b)| {
                let (e, n) = overlap(&a.e, &b.e);
                let (h, _) = overlap(&a.h, &b.h);
                let two = [e, h];
                Agreement {
                    plane: a.name.clone(),
                    like: two.map(|s| s[0].hypot(s[1]) / (s[2] * s[3]).sqrt().max(1e-300)),
                    level_db: two.map(|s| 10.0 * (s[2] / s[3].max(1e-300)).log10()),
                    ahead: two.map(|s| -s[1].atan2(s[0]).to_degrees()),
                    points: n,
                }
            })
            .collect()
    }

    /// The map and its reference side by side at each of `phases` (degrees),
    /// one row each, on one scale.
    pub fn sheet(&self, plane: usize, q: Quantity, range: f64, phases: &[f64]) -> Raster {
        let rows: Vec<Raster> = phases
            .iter()
            .map(|&ph| self.pair(plane, q, range, Some(ph), 460))
            .collect();
        let w = rows.iter().map(|r| r.w).max().unwrap_or(1);
        let h = rows.iter().map(|r| r.h).sum::<usize>().max(1);
        let mut page = Raster::new(w, h, [255; 3]);
        let mut y = 0;
        for r in &rows {
            page.blit(r, 0, y);
            y += r.h;
        }
        page
    }

    /// The value at the top of a plane's scale, over the map and its
    /// reference: the largest but for one node in 500, so that an edge's
    /// singular peak does not darken the rest.
    pub fn plane_top(&self, plane: usize, q: Quantity) -> f64 {
        let one = |p: &Plane| {
            let mut v: Vec<f64> = (p.values(q, None).into_iter())
                .filter(|v| v.is_finite())
                .collect();
            v.sort_by(f64::total_cmp);
            let k = v.len().saturating_sub(1 + v.len() / 500);
            v.get(k).copied().unwrap_or(0.0)
        };
        let a = one(&self.planes[plane]);
        let b = (self.reference.as_ref())
            .and_then(|r| r.planes.get(plane))
            .map_or(0.0, one);
        a.max(b) * if q == Quantity::Energy { 2.0 } else { 1.0 }
    }

    /// One plane at one phase (None: the peak over the cycle), with its
    /// reference beside it when there is one, and the scale.
    pub fn pair(
        &self,
        plane: usize,
        q: Quantity,
        range: f64,
        phase: Option<f64>,
        width: usize,
    ) -> Raster {
        let top = self.plane_top(plane, q)
            / if q == Quantity::Energy && phase.is_none() {
                2.0
            } else {
                1.0
            };
        let p = &self.planes[plane];
        let fr = p.frame(width, width / 3);
        let bar = emfield::scale_bar(q, top, range, fr.h.max(160));
        let mut both = vec![("Trace", p)];
        if let Some(r) = &self.reference {
            both.push(("HFSS", &r.planes[plane]));
        }
        let n = both.len();
        let mut page = Raster::new(
            n * (fr.w + 10) + bar.w,
            fr.h.max(bar.h) + 34,
            [255, 255, 255],
        );
        for (k, (who, p)) in both.into_iter().enumerate() {
            let vals = p.values(q, phase.map(f64::to_radians));
            let img = p.draw(q, &vals, top, range, fr, &self.outlines[plane]);
            let x = k * (fr.w + 10);
            let when = phase.map_or("peak".to_string(), |d| format!("{d:.0} deg"));
            let label = if k == 0 {
                format!(
                    "{who}: {}  {:.2} GHz  {when}  {}",
                    q.short(),
                    self.f_ghz,
                    p.name
                )
            } else {
                format!("{who}  {when}")
            };
            page.text([x as f64 + 6.0, 20.0], 10.0, &label, [0, 0, 0]);
            page.blit(&img, x, 30);
        }
        page.blit(&bar, n * (fr.w + 10), 30);
        page
    }

    /// The pair through a cycle, as an animated GIF.
    pub fn pair_gif(&self, plane: usize, q: Quantity, range: f64, frames: usize) -> Vec<u8> {
        let n = frames.max(2);
        let pics: Vec<Raster> = (0..n)
            .map(|k| self.pair(plane, q, range, Some(360.0 * k as f64 / n as f64), 460))
            .collect();
        emfield::gif(&pics, 8)
    }

    /// The map (and its reference) as a file.
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        let mut head = Vec::new();
        let mut data: Vec<u8> = Vec::new();
        for m in std::iter::once(self).chain(self.reference.as_deref()) {
            let mut ps = Vec::new();
            for p in &m.planes {
                let (axis, at) = match p.cut {
                    Cut::Yz { x } => (0, x),
                    Cut::Xz { y } => (1, y),
                    Cut::Xy { z } => (2, z),
                };
                ps.push(serde_json::json!({
                    "name": p.name, "axis": axis, "at": at, "u": p.u, "v": p.v, "over": p.over,
                }));
                for part in p.e.iter().chain(&p.h) {
                    for v in part.iter().flatten() {
                        data.extend(v.to_le_bytes());
                    }
                }
                for v in &p.er {
                    data.extend(v.to_le_bytes());
                }
                data.extend(p.metal.iter().map(|&b| b as u8));
            }
            head.push(serde_json::json!({
                "f_ghz": m.f_ghz, "title": m.title, "planes": ps, "outlines": m.outlines,
            }));
        }
        let head = serde_json::to_vec(&head).map_err(|e| e.to_string())?;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        (z.write_all(&(head.len() as u32).to_le_bytes()))
            .and_then(|()| z.write_all(&head))
            .and_then(|()| z.write_all(&data))
            .map_err(|e| e.to_string())?;
        let mut out = MAGIC.to_vec();
        out.extend(z.finish().map_err(|e| e.to_string())?);
        Ok(out)
    }

    pub fn from_bytes(b: &[u8]) -> Result<FieldMap, String> {
        const BAD: &str = "not a Trace field map, or a damaged one";
        let b = b.strip_prefix(MAGIC).ok_or(BAD)?;
        let mut raw = Vec::new();
        // (No map is near a gigabyte: a damaged file must not fill the memory.)
        flate2::read::ZlibDecoder::new(b)
            .take(1 << 30)
            .read_to_end(&mut raw)
            .map_err(|_| BAD)?;
        let n = u32::from_le_bytes(raw.get(..4).and_then(|x| x.try_into().ok()).ok_or(BAD)?);
        let n = n as usize;
        let head: Vec<serde_json::Value> =
            serde_json::from_slice(raw.get(4..4 + n).ok_or(BAD)?).map_err(|_| BAD)?;
        let mut rest = &raw[4 + n..];
        let mut take = |k: usize| -> Option<&[u8]> {
            let (a, b) = rest.split_at_checked(k)?;
            rest = b;
            Some(a)
        };
        let nums = |v: &serde_json::Value| -> Option<Vec<f64>> {
            v.as_array()?.iter().map(|x| x.as_f64()).collect()
        };
        let mut maps = Vec::new();
        for m in &head {
            let mut read = || -> Option<FieldMap> {
                let mut planes = Vec::new();
                for p in m["planes"].as_array()? {
                    let (u, v) = (nums(&p["u"])?, nums(&p["v"])?);
                    if u.len() < 2 || v.len() < 2 {
                        return None;
                    }
                    let k = u.len().checked_mul(v.len())?;
                    let at = p["at"].as_f64()?;
                    let mut parts: Vec<Vec<[f32; 2]>> = Vec::new();
                    for _ in 0..6 {
                        parts.push(
                            (take(k.checked_mul(8)?)?.chunks_exact(8))
                                .map(|c| {
                                    [0, 4].map(|i| {
                                        f32::from_le_bytes([c[i], c[i + 1], c[i + 2], c[i + 3]])
                                    })
                                })
                                .collect(),
                        );
                    }
                    let er = (take(k * 4)?.chunks_exact(4))
                        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                        .collect();
                    let metal = take(k)?.iter().map(|&b| b != 0).collect();
                    let h = parts.split_off(3);
                    planes.push(Plane {
                        name: p["name"].as_str()?.into(),
                        cut: match p["axis"].as_u64()? {
                            0 => Cut::Yz { x: at },
                            1 => Cut::Xz { y: at },
                            _ => Cut::Xy { z: at },
                        },
                        u,
                        v,
                        e: parts.try_into().ok()?,
                        h: h.try_into().ok()?,
                        er,
                        metal,
                        over: p["over"].as_bool()?,
                    });
                }
                let outlines: Vec<Vec<Vec<[f64; 2]>>> =
                    serde_json::from_value(m["outlines"].clone()).ok()?;
                (!planes.is_empty() && outlines.len() == planes.len()).then_some(FieldMap {
                    f_ghz: m["f_ghz"].as_f64()?,
                    title: m["title"].as_str()?.into(),
                    planes,
                    outlines,
                    reference: None,
                })
            };
            maps.push(read().ok_or(BAD)?);
        }
        let mut maps = maps.into_iter();
        let mut first = maps.next().ok_or(BAD)?;
        if let Some(r) = maps.next() {
            let same = r.planes.len() == first.planes.len()
                && (r.planes.iter().zip(&first.planes))
                    .all(|(a, b)| a.u.len() == b.u.len() && a.v.len() == b.v.len());
            if !same {
                return Err(BAD.into());
            }
            first.reference = Some(Box::new(r));
        }
        Ok(first)
    }
}

const MAGIC: &[u8] = b"TRFIELD1";

#[cfg(test)]
mod tests {
    use super::*;

    /// A plane wave along x, Ez and Hy, as HFSS would write it.
    fn files(turn: f64) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (field, amp, axis) in [("E", 3.0, 2), ("H", 0.01, 1)] {
            for ph in [0.0f64, 90.0] {
                let mut t = String::from(
                    "Grid Output Min: [-5mm -4mm 1mm] Max: [5mm 4mm 1mm] Grid Size: [1mm 1mm 0mm]\nX, Y, Z, Vector data \"Vector_E\"\n",
                );
                for i in -5..=5 {
                    for j in -4..=4 {
                        let v = amp * (ph.to_radians() - 0.3 * i as f64 + turn).cos();
                        let mut q = [0.0; 3];
                        q[axis] = v;
                        t += &format!(
                            "{:e} {:e} 1.0e-03 {} {} {}\n",
                            i as f64 * 1e-3,
                            j as f64 * 1e-3,
                            q[0],
                            q[1],
                            q[2]
                        );
                    }
                }
                t += "9.0e-3 0 1e-3 Nan Nan Nan\n";
                out.push((format!("x/my_plane_{field}_{ph:.0}.fld"), t));
            }
        }
        out
    }

    #[test]
    fn an_hfss_export_gives_every_phase() {
        let f = files(0.0);
        let m = from_hfss(&f[..], 4.0).unwrap();
        let p = &m.planes[0];
        assert_eq!((p.name.as_str(), p.v.len()), ("my plane", 9));
        // (The stray point makes a column of its own, unknown but in name.)
        assert_eq!(p.u.len(), 12);
        for ph in [0.0f64, 30.0, 135.0, 250.0] {
            let v = p.values(Quantity::E, Some(ph.to_radians()));
            for i in 0..11 {
                let want = 3.0 * (ph.to_radians() - 0.3 * (i as f64 - 5.0)).cos().abs();
                assert!((v[4 * 12 + i] - want).abs() < 1e-5, "{ph} {i}");
            }
        }
        // Down the picture is down in y.
        assert!(p.v[0] < p.v[1] && (p.v[0] + 4.0 / 0.0254).abs() < 1e-6);
    }

    #[test]
    fn a_common_phase_and_level_are_found() {
        let mut a = from_hfss(&files(0.7)[..], 4.0).unwrap();
        for part in a.planes[0].e.iter_mut() {
            part.iter_mut().for_each(|v| *v = v.map(|x| x * 2.0));
        }
        let b = from_hfss(&files(0.0)[..], 4.0).unwrap();
        let turn = a.set_reference(b).unwrap();
        assert!((turn + 0.7f64.to_degrees()).abs() < 1e-3, "{turn}");
        let g = &a.agreement()[0];
        assert!(g.like[0] > 0.999_999 && g.like[1] > 0.999_999, "{g:?}");
        assert!((g.level_db[0] - 6.0206).abs() < 1e-3 && g.level_db[1].abs() < 1e-3);
        assert!(g.ahead[0].abs() < 1e-3 && g.ahead[1].abs() < 1e-3);
        // Kept in a file, reference and all.
        let back = FieldMap::from_bytes(&a.to_bytes().unwrap()).unwrap();
        assert_eq!(back.agreement(), a.agreement());
        assert!(FieldMap::from_bytes(&a.to_bytes().unwrap()[..200]).is_err());
        let pic = a.pair(0, Quantity::E, 30.0, Some(45.0), 300);
        assert!(pic.w > 600);
    }
}
