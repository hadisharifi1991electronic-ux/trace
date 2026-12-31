//! openEMS export of any 3D FEM model (`openems` has the via
//! transitions of Trace's own FDTD): a Python script (CSXCAD + openEMS
//! bindings) that builds the same geometry on an FDTD grid, runs it once
//! per driven port and writes the S-parameters as Touchstone, so a model
//! can be checked against a second, independent solver (FDTD against
//! Trace's FEM).
//!
//! What maps: dielectric and metal boxes and cylinders (later solids win,
//! as in Trace: rising priority), copper sheets as zero-thickness polygons
//! (holes cut in by a keyhole), lumped ports, microstrip wave ports (an
//! openEMS MSL port on the strip that meets the face), PEC and radiation
//! walls (PML, 8 cells).
//! A wave port on anything but a strip (a coax, a waveguide) is refused:
//! use the model's lumped-port variant.

use crate::fem3d::{Fill, Mode, Model, Setup, Shape, Wall};
use crate::view3d::capsule;

/// The script and what the export changed or could not carry.
pub struct Export {
    pub script: String,
    pub notes: Vec<String>,
}

fn others(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

/// mm, for the script.
fn m(x: f64) -> String {
    let v = x * 1e3;
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" {
        "0".into()
    } else {
        s.into()
    }
}

fn vec3(p: [f64; 3]) -> String {
    format!("[{}, {}, {}]", m(p[0]), m(p[1]), m(p[2]))
}

fn place(axis: usize, p: [f64; 2], z: f64) -> [f64; 3] {
    let (u, v) = others(axis);
    let mut q = [0.0; 3];
    q[u] = p[0];
    q[v] = p[1];
    q[axis] = z;
    q
}

fn signed_area(p: &[[f64; 2]]) -> f64 {
    let n = p.len();
    (0..n)
        .map(|i| {
            let (a, b) = (p[i], p[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

/// One outline with its holes cut in along zero-width slits (CSXCAD
/// polygons have no holes): each hole joined to the nearest corner.
fn keyhole(outer: &[[f64; 2]], holes: &[Vec<[f64; 2]>]) -> Vec<[f64; 2]> {
    let mut out: Vec<[f64; 2]> = outer.to_vec();
    if signed_area(&out) < 0.0 {
        out.reverse();
    }
    for h in holes {
        if h.len() < 3 {
            continue;
        }
        let mut h = h.clone();
        if signed_area(&h) > 0.0 {
            h.reverse();
        }
        let mut best = (0, 0, f64::MAX);
        for (i, a) in out.iter().enumerate() {
            for (j, b) in h.iter().enumerate() {
                let d = (a[0] - b[0]).hypot(a[1] - b[1]);
                if d < best.2 {
                    best = (i, j, d);
                }
            }
        }
        let (i, j, _) = best;
        let mut next = out[..=i].to_vec();
        next.extend_from_slice(&h[j..]);
        next.extend_from_slice(&h[..=j]);
        next.extend_from_slice(&out[i..]);
        out = next;
    }
    out
}

/// The openEMS script for `model`, solved over `setup`'s sweep (or the
/// adaptive frequency ±50%). `stem` names its outputs, next to the script.
pub fn script(model: &Model, setup: &Setup, title: &str, stem: &str) -> Result<Export, String> {
    let tol = 1e-9
        * (0..3)
            .map(|a| model.hi[a] - model.lo[a])
            .fold(0.0, f64::max);
    let mut notes = Vec::new();
    let (f_lo, f_hi, n_f) = if setup.sweep.len() >= 2 {
        let lo = setup.sweep.iter().cloned().fold(f64::MAX, f64::min);
        let hi = setup.sweep.iter().cloned().fold(f64::MIN, f64::max);
        (lo, hi, setup.sweep.len())
    } else {
        (0.5 * setup.f_adapt, 1.5 * setup.f_adapt, 101)
    };
    // openEMS takes one er and conductivity per material: a wideband
    // laminate's at the band centre (f0 in the script).
    let moved = model.at_freq(0.5 * (f_lo + f_hi));
    if model.spec_ghz.is_some_and(|g| g > 0.0) {
        notes.push(format!(
            "wideband dielectrics taken at the band centre, {:.3} GHz (openEMS has no Djordjevic-Sarkar material)",
            0.5 * (f_lo + f_hi)
        ));
    }
    let model = &*moved;
    let er_max = model
        .solids
        .iter()
        .filter_map(|s| match s.fill {
            Fill::Dielectric { er, .. } => Some(er),
            _ => None,
        })
        .fold(model.er, f64::max);
    // Grid lines every feature needs (mm in the script), and spans to fill
    // at the dielectric's resolution.
    let mut lines: [Vec<f64>; 3] = Default::default();
    let mut dense: Vec<(usize, f64, f64)> = Vec::new();
    for (a, l) in lines.iter_mut().enumerate() {
        l.push(model.lo[a]);
        l.push(model.hi[a]);
    }
    let mut body = String::new();
    let push = |b: &mut String, s: String| {
        b.push_str("    ");
        b.push_str(&s);
        b.push('\n');
    };
    push(&mut body, "pec = CSX.AddMetal('pec')".into());
    if (model.er - 1.0).abs() > 1e-9 {
        push(
            &mut body,
            format!("bg = CSX.AddMaterial('background', epsilon={})", model.er),
        );
        push(
            &mut body,
            format!(
                "bg.AddBox({}, {}, priority=0)",
                // Past the box: the PML openEMS adds outside it too.
                vec3(model.lo.map(|x| x - 1.0)),
                vec3(model.hi.map(|x| x + 1.0))
            ),
        );
    }
    for (k, s) in model.solids.iter().enumerate() {
        let pri = 10 + k;
        let prop = match s.fill {
            Fill::Dielectric { er, tand } => {
                let name = format!("d{k}");
                push(
                    &mut body,
                    format!(
                        "{name} = CSX.AddMaterial('diel{k}', epsilon={er}, kappa=2*np.pi*f0*EPS0*{er}*{tand})"
                    ),
                );
                if let Shape::Box { lo, hi } = s.shape {
                    for a in 0..3 {
                        dense.push((a, lo[a].max(model.lo[a]), hi[a].min(model.hi[a])));
                    }
                }
                name
            }
            Fill::Pec { .. } => "pec".into(),
        };
        match s.shape {
            Shape::Box { lo, hi } => {
                for a in 0..3 {
                    lines[a].push(lo[a].clamp(model.lo[a], model.hi[a]));
                    lines[a].push(hi[a].clamp(model.lo[a], model.hi[a]));
                }
                push(
                    &mut body,
                    format!("{prop}.AddBox({}, {}, priority={pri})", vec3(lo), vec3(hi)),
                );
            }
            Shape::Cyl { axis, c, r, lo, hi } => {
                let (u, v) = others(axis);
                lines[axis].push(lo.clamp(model.lo[axis], model.hi[axis]));
                lines[axis].push(hi.clamp(model.lo[axis], model.hi[axis]));
                for (k2, a) in [u, v].into_iter().enumerate() {
                    for f in [
                        -1.0,
                        -std::f64::consts::FRAC_1_SQRT_2,
                        0.0,
                        std::f64::consts::FRAC_1_SQRT_2,
                        1.0,
                    ] {
                        lines[a].push(c[k2] + f * r);
                    }
                }
                push(
                    &mut body,
                    format!(
                        "{prop}.AddCylinder({}, {}, {}, priority={pri})",
                        vec3(place(axis, c, lo)),
                        vec3(place(axis, c, hi)),
                        m(r)
                    ),
                );
            }
            Shape::Prism {
                axis,
                ref poly,
                lo,
                hi,
            } => {
                let (u, v) = others(axis);
                lines[axis].push(lo.clamp(model.lo[axis], model.hi[axis]));
                lines[axis].push(hi.clamp(model.lo[axis], model.hi[axis]));
                for p in poly {
                    lines[u].push(p[0].clamp(model.lo[u], model.hi[u]));
                    lines[v].push(p[1].clamp(model.lo[v], model.hi[v]));
                }
                // (openEMS takes the two axes in cyclic order.)
                let k = usize::from(axis == 1);
                let list = |k: usize| {
                    let v: Vec<String> = poly.iter().map(|p| m(p[k])).collect();
                    format!("[{}]", v.join(", "))
                };
                push(
                    &mut body,
                    format!(
                        "{prop}.AddLinPoly([{}, {}], {axis}, {}, {}, priority={pri})",
                        list(k),
                        list(1 - k),
                        m(lo),
                        m(hi - lo)
                    ),
                );
            }
            Shape::Loft { axis, ref rings } => {
                let (u, v) = others(axis);
                let mut all = Vec::new();
                for (z, r) in rings {
                    lines[axis].push(z.clamp(model.lo[axis], model.hi[axis]));
                    for p in r {
                        lines[u].push(p[0].clamp(model.lo[u], model.hi[u]));
                        lines[v].push(p[1].clamp(model.lo[v], model.hi[v]));
                        all.push(vec3(place(axis, *p, *z)));
                    }
                }
                let n = rings.first().map_or(0, |r| r.1.len());
                push(
                    &mut body,
                    format!("solid = {prop}.AddPolyhedron(priority={pri})"),
                );
                push(
                    &mut body,
                    format!("for p in [{}]: solid.AddVertex(*p)", all.join(", ")),
                );
                let last = n * (rings.len().max(1) - 1);
                push(
                    &mut body,
                    format!(
                        "for f in [range({}, -1, -1), range({last}, {})]: solid.AddFace(list(f))",
                        n.max(1) - 1,
                        last + n
                    ),
                );
                push(
                    &mut body,
                    format!(
                        "for a in range(0, {last}, {n}):\n        for i in range({n}): solid.AddFace([a + i, a + (i + 1) % {n}, a + {n} + (i + 1) % {n}, a + {n} + i])"
                    ),
                );
            }
        }
    }
    // Sheets: zero-thickness polygons; lines on their outlines, and either
    // side of them a sixth of the gap to the next sheet (the fringe; a
    // third read patch245 at 2.455 GHz -31 dB, a sixth and a ninth at 2.464
    // and 2.480 GHz -19.4 dB).
    for (k, s) in model.sheets.iter().enumerate() {
        let outer: Vec<[f64; 2]> = match s.disc {
            Some((c, r)) => capsule(c, c, r),
            None => s.poly.clone(),
        };
        let holes: Vec<Vec<[f64; 2]>> = s
            .holes
            .iter()
            .map(|(a, b, r)| capsule(*a, *b, *r))
            .collect();
        // Holes cut out first (a clearance reaching past the outline, as
        // round a castellation, joined as a hole made a wrong polygon).
        let pieces: Vec<Vec<[f64; 2]>> = crate::view3d::subtract(&outer, &holes)
            .into_iter()
            .map(|(o, inner)| keyhole(&o, &inner))
            .collect();
        let (u, v) = others(s.axis);
        lines[s.axis].push(s.at);
        let gap = model
            .sheets
            .iter()
            .filter(|o| o.axis == s.axis && (o.at - s.at).abs() > tol)
            .map(|o| (o.at - s.at).abs())
            .fold(f64::MAX, f64::min);
        let edge = if gap < f64::MAX { gap / 6.0 } else { 0.0 };
        for p in s.poly.iter() {
            for (k2, a) in [u, v].into_iter().enumerate() {
                lines[a].push(p[k2]);
                if edge > 0.0 && s.net != 0 {
                    lines[a].push(p[k2] - edge);
                    lines[a].push(p[k2] + edge);
                }
            }
        }
        for (c, r) in s
            .holes
            .iter()
            .flat_map(|(a, b, r)| [(*a, *r), (*b, *r)])
            .chain(s.disc.iter().copied())
        {
            for (k2, a) in [u, v].into_iter().enumerate() {
                lines[a].push(c[k2] - r);
                lines[a].push(c[k2]);
                lines[a].push(c[k2] + r);
            }
        }
        // CSXCAD takes a polygon's points in the cyclic order after its
        // normal: (y, z) for x, (z, x) for y, (x, y) for z.
        let (c0, c1) = ((s.axis + 1) % 3, (s.axis + 2) % 3);
        let pick = |p: &[f64; 2], ax: usize| if ax == u { p[0] } else { p[1] };
        for pts in &pieces {
            let xs: Vec<String> = pts.iter().map(|p| m(pick(p, c0))).collect();
            let ys: Vec<String> = pts.iter().map(|p| m(pick(p, c1))).collect();
            push(
                &mut body,
                format!(
                    "pec.AddPolygon(np.array([[{}], [{}]]), {}, {}, priority=200)  # sheet {k}, net {}",
                    xs.join(", "),
                    ys.join(", "),
                    s.axis,
                    m(s.at),
                    s.net
                ),
            );
        }
    }
    // Ports, after the mesh (an MSL port takes its probes from it).
    let mut ports = Vec::new();
    for pt in &model.ports {
        let face = if pt.high {
            model.hi[pt.axis]
        } else {
            model.lo[pt.axis]
        };
        let signal = match pt.mode {
            Mode::Tem { signal } => signal,
            _ => {
                return Err(format!(
                    "port {}: only microstrip wave ports (and lumped ports) export to openEMS",
                    pt.name
                ))
            }
        };
        // The strip of the signal net that meets the face.
        let strip = model.sheets.iter().find(|s| {
            s.net == signal
                && s.axis != pt.axis
                && s.disc.is_none()
                && s.poly.iter().any(|p| {
                    let (u, _) = others(s.axis);
                    let k = if pt.axis == u { 0 } else { 1 };
                    (p[k] - face).abs() < 1e3 * tol
                })
        });
        let Some(st) = strip else {
            return Err(format!(
                "port {}: no strip of net {signal} meets the port's face (a coax or a pin): \
                 export the model's lumped-port variant to openEMS",
                pt.name
            ));
        };
        let (u, v) = others(st.axis);
        let ka = if pt.axis == u { 0 } else { 1 };
        let wa = if ka == 0 { v } else { u };
        let kw = 1 - ka;
        let at_face: Vec<f64> = st
            .poly
            .iter()
            .filter(|p| (p[ka] - face).abs() < 1e3 * tol)
            .map(|p| p[kw])
            .collect();
        let (w0, w1) = (
            at_face.iter().cloned().fold(f64::MAX, f64::min),
            at_face.iter().cloned().fold(f64::MIN, f64::max),
        );
        let ext = {
            let lo = st.poly.iter().map(|p| p[ka]).fold(f64::MAX, f64::min);
            let hi = st.poly.iter().map(|p| p[ka]).fold(f64::MIN, f64::max);
            hi - lo
        };
        let gnd = model
            .sheets
            .iter()
            .filter(|o| o.axis == st.axis && o.net != signal && (o.at - st.at).abs() > tol)
            .map(|o| o.at)
            .min_by(|a, b| (a - st.at).abs().total_cmp(&(b - st.at).abs()));
        let Some(gnd) = gnd else {
            return Err(format!("port {}: no ground sheet under its strip", pt.name));
        };
        let len = (0.5 * ext).min(10e-3);
        let dir = if pt.high { -1.0 } else { 1.0 };
        let mut start = [0.0; 3];
        let mut stop = [0.0; 3];
        start[wa] = w0;
        stop[wa] = w1;
        start[pt.axis] = face;
        stop[pt.axis] = face + dir * len;
        start[st.axis] = st.at;
        stop[st.axis] = gnd;
        lines[pt.axis].push(face + dir * len);
        ports.push(format!(
            "FDTD.AddMSLPort({{n}}, pec, {}, {}, {}, {}, excite=(1 if {{n}} == excite else 0), \
             FeedShift={}, MeasPlaneShift={}, Feed_R=50, priority=300)  # {}",
            vec3(start),
            vec3(stop),
            pt.axis,
            st.axis,
            m(0.2 * len),
            m(0.6 * len),
            pt.name
        ));
        notes.push(format!(
            "port {}: an openEMS microstrip port on the strip's first {} mm, its reference {} mm in \
             (|S| compares; phase does not)",
            pt.name,
            m(len),
            m(0.6 * len)
        ));
    }
    for l in &model.lumped {
        let start = place(l.axis, l.lo, l.z);
        let stop = place(l.axis, l.hi, l.z);
        for a in 0..3 {
            lines[a].push(start[a]);
            lines[a].push(stop[a]);
        }
        ports.push(format!(
            "FDTD.AddLumpedPort({{n}}, {}, {}, {}, {}, excite=(1 if {{n}} == excite else 0), priority=300)  # {}",
            l.r,
            vec3(start),
            vec3(stop),
            l.current_axis(),
            l.name
        ));
    }
    if ports.is_empty() {
        return Err("the model has no ports".into());
    }
    // Open faces with nothing reaching them: the grid stops where Trace's
    // air does (inside a PML Trace puts there) and openEMS's 8 PML cells
    // go outside it, so they take none of the air (8 cells at 40 per
    // wavelength are 0.2 lambda, about all the air an antenna model has).
    let mut inner = [[0.0; 2]; 3];
    let mut out = [[false; 2]; 3];
    for a in 0..3 {
        let feat = &lines[a][2..];
        let f_lo = feat.iter().cloned().fold(f64::MAX, f64::min);
        let f_hi = feat.iter().cloned().fold(f64::MIN, f64::max);
        for side in 0..2 {
            let f = 2 * a + side;
            let face = if side == 0 { model.lo[a] } else { model.hi[a] };
            let w = model.walls[f];
            let port_face = model
                .ports
                .iter()
                .any(|p| 2 * p.axis + p.high as usize == f);
            let at = if side == 0 {
                face + w.pml()
            } else {
                face - w.pml()
            };
            let clear = if side == 0 {
                f_lo > at + tol
            } else {
                f_hi < at - tol
            };
            if w.is_open() && !port_face && clear {
                inner[a][side] = at;
                out[a][side] = true;
            } else {
                inner[a][side] = face;
            }
        }
        lines[a][0] = inner[a][0];
        lines[a][1] = inner[a][1];
    }
    if model.walls.iter().any(|w| w.pml() > 0.0) {
        notes.push(
            "Trace's PML walls: the grid ends where Trace's air does and openEMS's own PML (8 cells) lies outside it"
                .into(),
        );
    }
    // A face a wave port sits on absorbs (in Trace the port is that
    // face; a PEC wall there would short the strip).
    let bc: Vec<&str> = model
        .walls
        .iter()
        .enumerate()
        .map(|(f, w)| {
            let port_face = model
                .ports
                .iter()
                .any(|p| 2 * p.axis + p.high as usize == f);
            match w {
                Wall::Pec if port_face => "BC_RAD",
                Wall::Pec => "'PEC'",
                Wall::Magnetic => "'PMC'",
                Wall::Radiation | Wall::Pml(_) => "BC_RAD",
            }
        })
        .collect();
    let list = |v: &[f64]| -> String {
        let mut v: Vec<f64> = v.to_vec();
        v.sort_by(f64::total_cmp);
        v.iter().map(|x| m(*x)).collect::<Vec<_>>().join(", ")
    };
    let dense_txt: Vec<String> = dense
        .iter()
        .map(|(a, lo, hi)| format!("({a}, {}, {})", m(*lo), m(*hi)))
        .collect();
    let port_lines: String = ports
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let (code, name) = p.split_once("  # ").unwrap_or((p.as_str(), ""));
            format!(
                "    ports.append({})  # {name}\n",
                code.replace("{n}", &(i + 1).to_string())
            )
        })
        .collect();
    let mut s = String::new();
    s += &format!(
        "# Trace openEMS export: {title}\n\
         # Written by Trace {}. Run with Python (openEMS's CSXCAD and openEMS\n\
         # bindings): python {stem}.py. FDTD, a second opinion on Trace's FEM.\n",
        env!("CARGO_PKG_VERSION")
    );
    s += r#"import os, sys
import numpy as np
from CSXCAD import ContinuousStructure
from openEMS import openEMS
from openEMS.physical_constants import C0, EPS0

HERE = os.path.dirname(os.path.abspath(__file__))
"#;
    s += &format!(
        "STEM = '{stem}'\n\
         F_LO, F_HI, N_F = {f_lo}e9, {f_hi}e9, {n_f}\n\
         ER_MAX = {er_max}\n\
         Z_REF = {zr}\n",
        zr = setup.z_ref.unwrap_or(50.0)
    );
    s += r#"# Radiation walls: 'PML_8' (8 absorbing cells; first-order 'MUR' went
# unstable on a patch whose board meets the box).
BC_RAD = 'PML_8'
# Grid: cells per wavelength at F_HI, finest cell. (At 20, openEMS's
# usual, a 2.45 GHz patch's S11 never rose above -13 dB off its dip.)
PER_LAMBDA = 65
MIN_CELL = 0.1  # mm
END_DB = -50    # stop when the energy falls this far
unit = 1e-3
f0 = 0.5 * (F_LO + F_HI)
# A pulse wider than the sweep (a narrow one runs for tens of thousands
# of steps).
fc = max(0.6 * (F_HI - F_LO), 0.4 * f0)
freq = np.linspace(F_LO, F_HI, N_F)
res_air = C0 / F_HI / unit / PER_LAMBDA
res_diel = res_air / np.sqrt(ER_MAX)

"#;
    s += &format!(
        "LINES = [[{}],\n         [{}],\n         [{}]]\n",
        list(&lines[0]),
        list(&lines[1]),
        list(&lines[2])
    );
    s += &format!("DENSE = [{}]\n", dense_txt.join(", "));
    s += &format!("BC = [{}]\n", bc.join(", "));
    let py = |b: bool| if b { "True" } else { "False" };
    s += &format!(
        "# Faces whose PML lies outside the grid's air (8 cells of res_air added).\n\
         PML_OUT = [({}, {}), ({}, {}), ({}, {})]\n\n",
        py(out[0][0]),
        py(out[0][1]),
        py(out[1][0]),
        py(out[1][1]),
        py(out[2][0]),
        py(out[2][1])
    );
    s += r#"def grid(mesh):
    for a in range(3):
        L = sorted(LINES[a])
        lo, hi = L[0], L[-1]
        for (ax, d0, d1) in DENSE:
            if ax == a and d1 > d0:
                n = max(8, int(np.ceil((d1 - d0) / res_diel)))
                L += list(np.linspace(d0, d1, n + 1))
        L = sorted(x for x in L if lo - 1e-9 <= x <= hi + 1e-9)
        out = [L[0]]
        for x in L[1:]:
            if x - out[-1] >= MIN_CELL:
                out.append(x)
        if hi - out[-1] > 1e-9:
            out[-1] = hi
        if PML_OUT[a][0]:
            out = [lo - k * res_air for k in range(8, 0, -1)] + out
        if PML_OUT[a][1]:
            out = out + [hi + k * res_air for k in range(1, 9)]
        mesh.AddLine('xyz'[a], out)
        mesh.SmoothMeshLines('xyz'[a], res_air, 1.4)

def build(excite, path):
    FDTD = openEMS(NrTS=500000, EndCriteria=10 ** (END_DB / 10))
    FDTD.SetGaussExcite(f0, fc)
    FDTD.SetBoundaryCond(BC)
    CSX = ContinuousStructure()
    FDTD.SetCSX(CSX)
    mesh = CSX.GetGrid()
    mesh.SetDeltaUnit(unit)
"#;
    s += &body;
    s += "    grid(mesh)\n    ports = []\n";
    s += &port_lines;
    s += r#"    n = [len(mesh.GetLines(a)) for a in range(3)]
    print(f'grid {n[0]} x {n[1]} x {n[2]} = {n[0] * n[1] * n[2]} cells')
    return FDTD, ports

def main():
    nports = None
    S = None
    for excite in range(1, 1 + NPORTS):
        path = os.path.join(HERE, f'{STEM}_openems', f'exc{excite}')
        os.makedirs(path, exist_ok=True)
        FDTD, ports = build(excite, path)
        if '--geometry' in sys.argv:
            FDTD.Run(path, cleanup=True, setup_only=True)
            return
        FDTD.Run(path, cleanup=True)
        for p in ports:
            p.CalcPort(path, freq, ref_impedance=Z_REF)
        if S is None:
            S = np.zeros((NPORTS, NPORTS, len(freq)), complex)
        inc = ports[excite - 1].uf_inc
        for i, p in enumerate(ports):
            S[i, excite - 1] = p.uf_ref / inc if i == excite - 1 else p.uf_inc / inc
    out = os.path.join(HERE, f'{STEM}_openems.s{NPORTS}p')
    with open(out, 'w') as fh:
        fh.write(f'! openEMS FDTD of {STEM} (Trace export)\n# GHz S RI R {Z_REF}\n')
        for k, f in enumerate(freq):
            vals = []
            for i in range(NPORTS):
                for j in range(NPORTS):
                    # Touchstone 2-port order: S11 S21 S12 S22.
                    a, b = (j, i) if NPORTS == 2 else (i, j)
                    vals += [S[a, b, k].real, S[a, b, k].imag]
            fh.write(f'{f / 1e9:.6f} ' + ' '.join(f'{v:.6e}' for v in vals) + '\n')
    print('wrote', out)

"#;
    s += &format!("NPORTS = {}\n", ports.len());
    s += "if __name__ == '__main__':\n    main()\n";
    notes.push(format!(
        "{} ports; one FDTD run per port; S referred to {} ohm",
        ports.len(),
        setup.z_ref.unwrap_or(50.0)
    ));
    Ok(Export { script: s, notes })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyhole_cuts_a_hole_in() {
        let outer = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let hole = capsule([5.0, 5.0], [5.0, 5.0], 2.0);
        let k = keyhole(&outer, std::slice::from_ref(&hole));
        assert_eq!(k.len(), 4 + hole.len() + 2);
        let hole_area = signed_area(&hole).abs();
        assert!((signed_area(&k).abs() - (100.0 - hole_area)).abs() < 1e-9);
    }

    #[test]
    fn patch245_exports() {
        let m = crate::bench::patch245();
        let setup = Setup {
            f_adapt: 2.45,
            sweep: vec![2.3, 2.6],
            ..Setup::default()
        };
        let e = script(&m, &setup, "patch245", "patch245").unwrap();
        assert!(e.script.contains("AddMSLPort(1, pec"));
        assert!(e.script.contains("NPORTS = 1"));
        assert!(!e.script.contains("{n}"));
        let e5 = script(&crate::bench::patch5(), &setup, "patch5", "patch5").unwrap();
        assert!(e5.script.contains("AddLumpedPort(1, 50"));
        assert!(script(&crate::bench::patch_rhcp_waveport(), &setup, "rhcp", "rhcp").is_err());
    }

    #[test]
    fn pml_goes_outside_the_air() {
        let setup = Setup {
            f_adapt: 2.45,
            sweep: vec![2.2, 2.7],
            ..Setup::default()
        };
        let a = crate::antenna::Antenna::Dipole(crate::antenna::Dipole::for_freq(2.45));
        let md = a.model_with(true).unwrap();
        let e = script(&md, &setup, "dipole", "dipole").unwrap();
        // Every open face of a dipole in air gets its PML outside.
        assert!(
            e.script
                .contains("PML_OUT = [(True, True), (True, True), (True, True)]"),
            "{}",
            e.script
                .lines()
                .find(|l| l.starts_with("PML_OUT"))
                .unwrap_or("")
        );
        // The grid ends at Trace's air, not at the PML's back.
        let pml = md.walls[1].pml();
        assert!(pml > 0.0);
        let x_hi = m(md.hi[0] - pml);
        let lines = e.script.lines().find(|l| l.starts_with("LINES")).unwrap();
        assert!(lines.contains(&x_hi), "{x_hi} in {lines}");
        // patch245's wave port face keeps openEMS's PML inside.
        let p = script(&crate::bench::patch245(), &setup, "p", "p").unwrap();
        assert!(!p
            .script
            .contains("PML_OUT = [(True, True), (True, True), (True, True)]"));
    }
}
