//! 3D full-wave solver for via transitions: the finite-difference
//! time-domain (FDTD) method on a graded Yee grid.
//!
//! A signal via (or a pair) carries a trace on one copper layer to a trace
//! on another. Planes are thin perfect conductors with a round antipad
//! around each signal via; return vias join all planes; the barrel runs
//! from the top to the bottom copper (or only between the two layers when
//! backdrilled), so the stub below is kept. The dielectric slabs keep the
//! stack-up's Er (and Df, as a conductivity at mid band). The space around
//! is closed by convolutional PML, so the planes act as an endless board.
//!
//! Each trace ends in a resistor of the reference impedance to its
//! reference plane; the first is driven by a Gaussian pulse. Voltage and
//! current are sampled on both traces some way from the via, turned into
//! power waves, Fourier transformed while stepping, and the reference
//! planes are moved to the via's centre with each trace's delay from the
//! 2D field solver.

#![allow(clippy::needless_range_loop, clippy::too_many_arguments)]

use crate::impedance::LayerGeometry;
use crate::{LayerKind, Stackup};

const C0: f64 = 299_792_458.0;
const EPS0: f64 = 8.854_187_812_8e-12;
const MU0: f64 = 1.256_637_062_12e-6;
const MIL: f64 = 25.4e-6;

/// A complex number.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cx {
    pub re: f64,
    pub im: f64,
}

#[allow(clippy::should_implement_trait)]
impl Cx {
    pub fn new(re: f64, im: f64) -> Cx {
        Cx { re, im }
    }
    pub fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }
    pub fn db(self) -> f64 {
        20.0 * self.abs().max(1e-12).log10()
    }
    pub fn deg(self) -> f64 {
        self.im.atan2(self.re).to_degrees()
    }
    pub fn mul(self, o: Cx) -> Cx {
        Cx::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
    pub fn div(self, o: Cx) -> Cx {
        let d = o.re * o.re + o.im * o.im;
        Cx::new(
            (self.re * o.re + self.im * o.im) / d,
            (self.im * o.re - self.re * o.im) / d,
        )
    }
    pub fn add(self, o: Cx) -> Cx {
        Cx::new(self.re + o.re, self.im + o.im)
    }
    pub fn scale(self, k: f64) -> Cx {
        Cx::new(self.re * k, self.im * k)
    }
    pub fn expj(phi: f64) -> Cx {
        Cx::new(phi.cos(), phi.sin())
    }
}

/// The via transition to solve. Lengths in mil.
#[derive(Clone, Debug)]
pub struct ViaSetup {
    /// Copper layers (0 = top) of the incoming and outgoing traces.
    pub from: u8,
    pub to: u8,
    pub drill: f64,
    pub pad: f64,
    /// Diameter of the clearance hole in the planes.
    pub antipad: f64,
    /// For a pair, one oval clearance around both vias (the antipad's
    /// width, stretched along the pair) instead of a round one each.
    pub antipad_oval: bool,
    /// Trace widths on the two layers (None: 50 Ω from the field solver).
    pub w_from: Option<f64>,
    pub w_to: Option<f64>,
    /// A differential pair: distance between the two vias' centres.
    pub pair: Option<f64>,
    /// Return (ground) vias: how many, and their distance from the signal
    /// via's centre (for a pair, from each via, beside the pair).
    pub returns: usize,
    pub return_dist: f64,
    /// Keep the barrel only between `from` and `to` (no stub).
    pub backdrill: bool,
    /// First and last copper layer of the barrel where it is neither through
    /// nor as `backdrill` says: a blind via, or one drilled back so far.
    pub barrel: Option<(u8, u8)>,
    /// Where the ground vias really are, mil, seen from the middle of the
    /// via or pair with the pair along y: for `viafield`, which takes any
    /// pattern. The solvers put `returns` of them at `return_dist`.
    pub grounds: Vec<[f64; 2]>,
    /// Highest frequency, GHz.
    pub fmax_ghz: f64,
    pub points: usize,
    /// Smallest cell, mil (0: chosen from the drill and the dielectrics).
    pub cell: f64,
    /// Use the stack-up's Df, as a conductivity fixed at mid band (which
    /// overstates the loss at low frequencies; off by default, as the
    /// via's own dielectric loss is small beside the traces').
    pub lossy: bool,
    /// Add the barrel's copper loss (skin effect, roughness `rough_um`)
    /// and, when not `lossy`, its dielectric loss (the stack-up's Df, 0.02
    /// where none is given) along the barrel from layer to layer.
    pub metal_loss: bool,
    /// Copper roughness for that loss, µm RMS (0: smooth).
    pub rough_um: f64,
    /// Er and Df for every dielectric layer, in place of the stack-up's.
    pub er: Option<f64>,
    pub df: Option<f64>,
    /// Conformal metal (Dey-Mittra): round pads, barrels and antipads cut
    /// cells where they really are instead of in steps, so a coarse grid
    /// lands nearer the converged answer (at 25% more time steps). On
    /// by default: on a through via a 2 mil conformal grid gave what a
    /// 0.55 mil stepped one did, at a twentieth of the time.
    pub conformal: bool,
    /// Frequencies (GHz) at which to keep the fields on cut planes for
    /// field maps (`emfield`): each snapped to the nearest point of the
    /// sweep. At most four.
    pub fields: Vec<f64>,
}

impl ViaSetup {
    pub fn new(from: u8, to: u8) -> ViaSetup {
        ViaSetup {
            from,
            to,
            drill: 8.0,
            pad: 18.0,
            antipad: 30.0,
            antipad_oval: false,
            w_from: None,
            w_to: None,
            pair: None,
            returns: 2,
            return_dist: 30.0,
            backdrill: false,
            barrel: None,
            grounds: Vec::new(),
            fmax_ghz: 40.0,
            points: 400,
            cell: 0.0,
            lossy: false,
            metal_loss: true,
            rough_um: 1.0,
            er: None,
            df: None,
            conformal: true,
            fields: Vec::new(),
        }
    }
}

/// The solved transition.
#[derive(Clone, Debug)]
pub struct ViaResult {
    /// Frequencies, GHz.
    pub f: Vec<f64>,
    /// Return and insertion loss with reference planes at the via
    /// (for a pair, the differential Sdd11 and Sdd21).
    pub s11: Vec<Cx>,
    pub s21: Vec<Cx>,
    /// Reference impedance, Ω (50, or 100 for a pair).
    pub z_ref: f64,
    /// Trace widths used and their impedance (single-ended), mil and Ω.
    pub w: [f64; 2],
    pub z0: [f64; 2],
    /// Each trace's impedance as the 3D grid measures it (from its two
    /// probes, at a quarter of the band; differential for a pair), Ω.
    pub z_line: [f64; 2],
    /// Length of the stub below the outgoing layer, mil.
    pub stub: f64,
    pub cells: usize,
    pub steps: usize,
    /// The smallest cell used, mil.
    pub cell: f64,
    /// The largest |S11|² + |S21|² before the result was made passive
    /// (1 or less: it already was).
    pub power: f64,
    /// The via's own impedance, Ω (differential for a pair): that of the
    /// line that gives the same S at low frequencies, pads, planes and stub
    /// in it (a TDR would show about this).
    pub z_via: Option<f64>,
    pub notes: Vec<String>,
    /// Uncertainty of S11 and S21 at each frequency (linear magnitude),
    /// from the grid refinement of an accurate solve; empty otherwise.
    pub err11: Vec<f64>,
    pub err21: Vec<f64>,
    /// Field maps at the frequencies asked for in `ViaSetup::fields`.
    pub fields: Vec<crate::emfield::FieldMap>,
}

impl ViaResult {
    /// The deepest dip in |S21| (a stub resonance): GHz and dB, when it
    /// falls more than 3 dB below the trend around it.
    pub fn notch(&self) -> Option<(f64, f64)> {
        let db: Vec<f64> = self.s21.iter().map(|s| s.db()).collect();
        let n = db.len();
        let mut best: Option<(usize, f64)> = None;
        for i in 2..n.saturating_sub(2) {
            if db[i] <= db[i - 1] && db[i] <= db[i + 1] {
                // Depth below the higher of the shoulders within ±25 %.
                let span = (n / 8).max(3);
                let lo = db[i.saturating_sub(span)..i]
                    .iter()
                    .cloned()
                    .fold(f64::MIN, f64::max);
                let hi = db[i + 1..(i + span).min(n)]
                    .iter()
                    .cloned()
                    .fold(f64::MIN, f64::max);
                let depth = lo.min(hi) - db[i];
                if depth > 3.0 && best.is_none_or(|b| depth > b.1) {
                    best = Some((i, depth));
                }
            }
        }
        // Between samples: the vertex of a parabola through the three
        // points around the lowest.
        best.map(|(i, _)| {
            let (a, b, c) = (db[i - 1], db[i], db[i + 1]);
            let den = a - 2.0 * b + c;
            let t = if den.abs() > 1e-12 {
                (0.5 * (a - c) / den).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            let df = if t >= 0.0 {
                self.f[i + 1] - self.f[i]
            } else {
                self.f[i] - self.f[i - 1]
            };
            (self.f[i] + t * df, b - 0.25 * (a - c) * t)
        })
    }

    /// The S-parameters as a Touchstone 2-port file (magnitude and angle).
    pub fn touchstone(&self, title: &str) -> String {
        use std::fmt::Write;
        let mut o = String::new();
        let _ = writeln!(o, "! {title}");
        let _ = writeln!(
            o,
            "! Trace 3D FDTD via solver; reference planes at the via centre"
        );
        if self.z_ref > 60.0 {
            let _ = writeln!(o, "! Differential (mixed-mode Sdd) as a 2-port");
        }
        let _ = writeln!(o, "# GHz S MA R {}", self.z_ref);
        for (k, f) in self.f.iter().enumerate() {
            let (a, b) = (self.s11[k], self.s21[k]);
            let _ = writeln!(
                o,
                "{f:.6} {:.6e} {:.3} {:.6e} {:.3} {:.6e} {:.3} {:.6e} {:.3}",
                a.abs(),
                a.deg(),
                b.abs(),
                b.deg(),
                b.abs(),
                b.deg(),
                a.abs(),
                a.deg()
            );
        }
        o
    }

    /// |S11| and |S21| in dB against frequency, as SVG.
    pub fn svg(&self, title: &str) -> String {
        use std::fmt::Write;
        let (w, h, l, r, t, b) = (900.0, 520.0, 60.0, 20.0, 40.0, 50.0);
        let fmax = self.f.last().copied().unwrap_or(1.0);
        let min_db = self
            .s11
            .iter()
            .chain(&self.s21)
            .map(|s| s.db())
            .fold(0.0f64, f64::min)
            .max(-60.0);
        let lo = (min_db / 10.0).floor() * 10.0;
        let x = |f: f64| l + (w - l - r) * f / fmax;
        let y = |d: f64| t + (h - t - b) * (d.min(0.0) / lo);
        let mut o = String::new();
        let _ = writeln!(
            o,
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" font-family="Helvetica, Arial, sans-serif" font-size="12"><rect width="100%" height="100%" fill="#ffffff"/>"##
        );
        let mut d = 0.0;
        while d >= lo - 1e-9 {
            let _ = writeln!(
                o,
                r##"<line x1="{l}" x2="{}" y1="{:.1}" y2="{:.1}" stroke="#e3e6ec"/><text x="{}" y="{:.1}" text-anchor="end" fill="#555">{d:.0}</text>"##,
                w - r,
                y(d),
                y(d),
                l - 6.0,
                y(d) + 4.0
            );
            d -= 10.0;
        }
        let step = [1.0, 2.0, 5.0, 10.0, 20.0]
            .into_iter()
            .find(|s| fmax / s <= 10.0)
            .unwrap_or(50.0);
        let mut f = 0.0;
        while f <= fmax + 1e-9 {
            let _ = writeln!(
                o,
                r##"<line x1="{:.1}" x2="{:.1}" y1="{t}" y2="{}" stroke="#e3e6ec"/><text x="{:.1}" y="{}" text-anchor="middle" fill="#555">{f:.0}</text>"##,
                x(f),
                x(f),
                h - b,
                x(f),
                h - b + 16.0
            );
            f += step;
        }
        for (s, color, name) in [
            (&self.s21, "#1f6feb", "insertion |S21|"),
            (&self.s11, "#d9480f", "return |S11|"),
        ] {
            let pts: Vec<String> = self
                .f
                .iter()
                .zip(s.iter())
                .map(|(f, v)| format!("{:.1},{:.1}", x(*f), y(v.db().max(lo))))
                .collect();
            let _ = writeln!(
                o,
                r##"<polyline points="{}" fill="none" stroke="{color}" stroke-width="1.8"/>"##,
                pts.join(" ")
            );
            let ly = if name.starts_with("ins") {
                t + 14.0
            } else {
                t + 30.0
            };
            let _ = writeln!(
                o,
                r##"<line x1="{}" x2="{}" y1="{ly}" y2="{ly}" stroke="{color}" stroke-width="2"/><text x="{}" y="{}" fill="#222">{name}</text>"##,
                w - r - 170.0,
                w - r - 150.0,
                w - r - 144.0,
                ly + 4.0
            );
        }
        let _ = writeln!(
            o,
            r##"<text x="{l}" y="24" font-size="14" fill="#111">{}</text><text x="{}" y="{}" text-anchor="middle" fill="#555">GHz</text><text x="16" y="{}" fill="#555" transform="rotate(-90 16 {})">dB</text></svg>"##,
            title.replace('&', "&amp;").replace('<', "&lt;"),
            (l + w - r) / 2.0,
            h - 12.0,
            (t + h - b) / 2.0,
            (t + h - b) / 2.0
        );
        o
    }
}

/// The stack-up along z: copper sheets (z of each copper layer, mil, from
/// the top, going down) and the dielectric slabs between them.
pub(crate) struct Stack {
    /// z of each copper layer (0 at the top copper, growing downwards).
    pub(crate) sheet: Vec<f64>,
    /// Slabs: top z, bottom z, Er, Df.
    pub(crate) slabs: Vec<(f64, f64, f64, f64)>,
    pub(crate) names: Vec<String>,
}

pub(crate) fn stack(stackup: &Stackup) -> Stack {
    let mut z = 0.0;
    let mut sheet: Vec<f64> = Vec::new();
    let mut slabs: Vec<(f64, f64, f64, f64)> = Vec::new();
    let mut names = Vec::new();
    let mut last_copper = false;
    let mut pending = 0.0; // copper thickness waiting for the slab below
    for l in &stackup.layers {
        match l.kind {
            LayerKind::Copper => {
                sheet.push(z);
                names.push(l.name.clone());
                pending = l.thickness.mil().max(0.0);
                last_copper = true;
            }
            LayerKind::Dielectric if !sheet.is_empty() => {
                let t = l.thickness.mil().max(0.0);
                if t <= 0.0 {
                    continue;
                }
                let er = l.dielectric_constant.filter(|e| *e >= 1.0).unwrap_or(4.2);
                let df = l.loss_tangent.unwrap_or(0.0).max(0.0);
                if last_copper || slabs.is_empty() {
                    // A new gap: the copper's thickness joins it.
                    let t = t + pending;
                    slabs.push((z, z + t, er, df));
                    z += t;
                } else {
                    let s = slabs.last_mut().unwrap();
                    let (t0, t1) = (s.1 - s.0, t);
                    s.2 = (s.2 * t0 + er * t1) / (t0 + t1);
                    s.3 = (s.3 * t0 + df * t1) / (t0 + t1);
                    s.1 += t;
                    z += t;
                }
                pending = 0.0;
                last_copper = false;
            }
            _ => {}
        }
    }
    // Copper with no dielectric after it ends the board.
    sheet.truncate(slabs.len() + 1);
    names.truncate(sheet.len());
    Stack {
        sheet,
        slabs,
        names,
    }
}

/// Grid lines from `lo` to `hi`: uniform `d0` over [`a`, `b`] (with a line
/// at `anchor`), growing by `ratio` up to `dmax` outside it.
fn mesh_axis(
    lo: f64,
    hi: f64,
    a: f64,
    b: f64,
    anchor: f64,
    d0: f64,
    dmax: f64,
    ratio: f64,
) -> Vec<f64> {
    let n0 = ((a - anchor) / d0).floor() as i64;
    let n1 = ((b - anchor) / d0).ceil() as i64;
    let mut core: Vec<f64> = (n0..=n1).map(|n| anchor + n as f64 * d0).collect();
    let mut left = Vec::new();
    let (mut x, mut d) = (core[0], d0);
    while x > lo {
        d = (d * ratio).min(dmax);
        x -= d;
        left.push(x.max(lo));
        if x <= lo {
            break;
        }
    }
    let mut right = Vec::new();
    let (mut x, mut d) = (*core.last().unwrap(), d0);
    while x < hi {
        d = (d * ratio).min(dmax);
        x += d;
        right.push(x.min(hi));
        if x >= hi {
            break;
        }
    }
    left.reverse();
    // Drop a sliver left at an end.
    let mut v = left;
    v.append(&mut core);
    v.append(&mut right);
    v.dedup_by(|a, b| (*a - *b).abs() < d0 * 0.3);
    v
}

/// Adds `n` PML cells to both ends of an axis, each as wide as the end cell.
fn with_pml(mut v: Vec<f64>, n: usize) -> Vec<f64> {
    let d0 = v[1] - v[0];
    let d1 = v[v.len() - 1] - v[v.len() - 2];
    let first = v[0];
    let last = *v.last().unwrap();
    let mut out: Vec<f64> = (1..=n).rev().map(|k| first - k as f64 * d0).collect();
    out.append(&mut v);
    out.extend((1..=n).map(|k| last + k as f64 * d1));
    out
}

/// CPML coefficients (b, c) along one axis at `pos`.
fn cpml(
    pos: &[f64],
    inner: [f64; 2],
    outer: [f64; 2],
    dt: f64,
    d_cell: [f64; 2],
) -> (Vec<f32>, Vec<f32>) {
    let m = 3.0;
    let eta = (MU0 / EPS0).sqrt();
    let mut b = vec![0.0f32; pos.len()];
    let mut c = vec![0.0f32; pos.len()];
    for (i, &p) in pos.iter().enumerate() {
        let (rho, dcell) = if p < inner[0] {
            ((inner[0] - p) / (inner[0] - outer[0]), d_cell[0])
        } else if p > inner[1] {
            ((p - inner[1]) / (outer[1] - inner[1]), d_cell[1])
        } else {
            continue;
        };
        let rho = rho.clamp(0.0, 1.0);
        let smax = 0.8 * (m + 1.0) / (eta * dcell * MIL * 2.0f64.sqrt());
        let sigma = smax * rho.powf(m);
        let alpha = 0.05 * (1.0 - rho);
        let bb = (-(sigma + alpha) * dt / EPS0).exp();
        let cc = if sigma + alpha > 0.0 {
            sigma / (sigma + alpha) * (bb - 1.0)
        } else {
            0.0
        };
        b[i] = bb as f32;
        c[i] = cc as f32;
    }
    (b, c)
}

struct Lumped {
    /// Ez edges in series, each with (index, alpha, gamma, delta).
    edges: Vec<(usize, f32, f32, f32)>,
    /// Source voltage share per edge (0 for a load), sign included.
    drive: f64,
}

/// A trace's sampling place: Ez column under (or above) it, and the
/// current loop around it.
struct Probe {
    /// V: (index, dz in m, sign) of Ez edges from the plane to the trace.
    v: Vec<Vec<(usize, f64)>>,
    /// I: (index, length in m, sign) of H components around the trace.
    i: Vec<(usize, f64, u8)>,
}

/// `stackup` with every dielectric layer at `er` and `df` where given.
pub fn materials(stackup: &Stackup, er: Option<f64>, df: Option<f64>) -> Stackup {
    let mut s = stackup.clone();
    for l in &mut s.layers {
        if l.kind == LayerKind::Dielectric {
            if let Some(e) = er {
                l.dielectric_constant = Some(e);
            }
            if let Some(d) = df {
                l.loss_tangent = Some(d);
            }
        }
    }
    s
}

/// Length of the barrel between two copper layers, mil.
pub fn barrel_mil(stackup: &Stackup, from: u8, to: u8) -> Option<f64> {
    let st = stack(stackup);
    let (a, b) = (*st.sheet.get(from as usize)?, *st.sheet.get(to as usize)?);
    Some((a - b).abs())
}

/// The stack-up's Er and Df between two copper layers (thickness
/// weighted; Df 0.02 where none is given), as the via sees them.
pub fn materials_between(stackup: &Stackup, from: u8, to: u8) -> Option<(f64, f64)> {
    let st = stack(stackup);
    let (a, b) = (*st.sheet.get(from as usize)?, *st.sheet.get(to as usize)?);
    let (lo, hi) = (a.min(b), a.max(b));
    let (lo, hi) = if hi - lo < 1e-9 {
        (0.0, *st.sheet.last()?)
    } else {
        (lo, hi)
    };
    let (mut w, mut e, mut d) = (0.0, 0.0, 0.0);
    for sl in &st.slabs {
        let t = (sl.1.min(hi) - sl.0.max(lo)).max(0.0);
        w += t;
        e += t * sl.2;
        d += t * if sl.3 > 0.0 { sl.3 } else { 0.02 };
    }
    (w > 0.0).then(|| (e / w, d / w))
}

/// The geometry and grid of a via transition, shared by the solver and
/// the openEMS export (lengths in mil; z grows downwards from the top
/// copper, x along the traces, the via at the origin).
pub(crate) struct Model {
    pub st: Stack,
    pub nl: usize,
    pub from: usize,
    pub to: usize,
    pub thru: bool,
    pub w: [f64; 2],
    pub z0: [f64; 2],
    pub eeff: [f64; 2],
    pub r_from: (Option<usize>, Option<usize>),
    pub r_to: (Option<usize>, Option<usize>),
    pub planes: Vec<bool>,
    pub via_top: usize,
    pub via_bot: usize,
    pub stub: f64,
    pub rd: f64,
    pub rp: f64,
    pub ra: f64,
    pub sig: Vec<[f64; 2]>,
    pub ret: Vec<[f64; 2]>,
    pub d0: f64,
    pub edge: f64,
    pub dmax: f64,
    pub core: f64,
    pub half_pair: f64,
    pub probe_at: f64,
    pub port_at: f64,
    pub x: Vec<f64>,
    pub y: Vec<f64>,
    pub z: Vec<f64>,
    pub notes: Vec<String>,
    pub er_max: f64,
}

/// Builds the transition's geometry and grid (no solving).
pub(crate) fn model(stackup: &Stackup, setup: &ViaSetup) -> Result<Model, String> {
    let st = stack(stackup);
    let nl = st.sheet.len();
    if nl < 2 {
        return Err("the stack-up needs two or more copper layers".into());
    }
    let (from, to) = (setup.from as usize, setup.to as usize);
    if from >= nl || to >= nl {
        return Err(format!("layers must be in 0 to {}", nl - 1));
    }
    // The same layer twice: a plain trace, no via (to check the solver).
    let thru = from == to;
    let geo = crate::impedance::layer_geometry(stackup);
    let gfrom = geo
        .iter()
        .find(|g| g.copper as usize == from)
        .ok_or("no geometry for the first layer")?;
    let gto = geo
        .iter()
        .find(|g| g.copper as usize == to)
        .ok_or("no geometry for the second layer")?;
    let _ = (gfrom, gto);
    let w_of =
        |g: &LayerGeometry, w: Option<f64>| w.or_else(|| g.width_for_field(50.0)).unwrap_or(5.0);
    let notes = Vec::new();
    // Planes: copper layers named like planes, else every other layer.
    let plane_name = |n: &str| {
        let u = n.to_ascii_uppercase();
        [
            "GND", "GROUND", "PWR", "POWER", "VCC", "VDD", "VSS", "PLANE",
        ]
        .iter()
        .any(|k| u.contains(k))
    };
    let named: Vec<bool> = (0..nl)
        .map(|i| plane_name(&st.names[i]) && i != from && i != to)
        .collect();
    let planes: Vec<bool> = if named.iter().any(|&p| p) {
        named
    } else {
        (0..nl).map(|i| i != from && i != to).collect()
    };
    // Reference plane for each trace: nearest below, else above.
    let refs = |l: usize| -> (Option<usize>, Option<usize>) {
        (
            (l + 1..nl).find(|&k| planes[k]),
            (0..l).rev().find(|&k| planes[k]),
        )
    };
    let (r_from, r_to) = (refs(from), refs(to));
    // Each trace's cross-section against the planes the solver uses (signal
    // layers between are only dielectric to it).
    let ref_geo = |l: usize, r: (Option<usize>, Option<usize>)| -> LayerGeometry {
        let mut g = geo
            .iter()
            .find(|g| g.copper as usize == l)
            .cloned()
            .unwrap_or_else(|| geo[0].clone());
        let er_of = |m: usize, below: bool| {
            geo.iter()
                .find(|g| g.copper as usize == m)
                .and_then(|g| {
                    if below {
                        g.slabs_below.first()
                    } else {
                        g.slabs_above.first()
                    }
                    .copied()
                })
                .map_or(g.er, |s| s[1])
        };
        if let Some(p) = r.0 {
            let mut sl = Vec::new();
            for m in l..p {
                if let Some(gm) = geo.iter().find(|g| g.copper as usize == m) {
                    if m > l && gm.t > 0.0 {
                        sl.push([gm.t, er_of(m, true), -1.0]);
                    }
                    sl.extend(gm.slabs_below.iter().copied());
                }
            }
            if !sl.is_empty() {
                g.below = Some(sl.iter().map(|s| s[0]).sum());
                g.slabs_below = sl;
            }
        }
        if let Some(p) = r.1 {
            let mut sl = Vec::new();
            for m in (p + 1..=l).rev() {
                if let Some(gm) = geo.iter().find(|g| g.copper as usize == m) {
                    if m < l && gm.t > 0.0 {
                        sl.push([gm.t, er_of(m, false), -1.0]);
                    }
                    sl.extend(gm.slabs_above.iter().copied());
                }
            }
            if !sl.is_empty() {
                g.above = Some(sl.iter().map(|s| s[0]).sum());
                g.slabs_above = sl;
            }
        }
        g
    };
    let (g1, g2) = (ref_geo(from, r_from), ref_geo(to, r_to));
    let w = [w_of(&g1, setup.w_from), w_of(&g2, setup.w_to)];
    let lines = [
        crate::field::single(&g1, w[0]),
        crate::field::single(&g2, w[1]),
    ];
    let z0 = [
        lines[0].as_ref().map_or(50.0, |l| l.z0),
        lines[1].as_ref().map_or(50.0, |l| l.z0),
    ];
    let eeff = [
        lines[0].as_ref().map_or(4.0, |l| l.eeff),
        lines[1].as_ref().map_or(4.0, |l| l.eeff),
    ];
    if r_from.0.is_none() && r_from.1.is_none() || r_to.0.is_none() && r_to.1.is_none() {
        return Err("a trace layer has no plane above or below it".into());
    }
    // The barrel's extent.
    let (via_top, via_bot) = if setup.backdrill {
        (from.min(to), from.max(to))
    } else if let Some((a, b)) = setup.barrel {
        let (a, b) = (a.min(b) as usize, a.max(b) as usize);
        (a.min(from.min(to)), b.max(from.max(to)).min(nl - 1))
    } else {
        (0, nl - 1)
    };
    let stub =
        st.sheet[via_bot] - st.sheet[from.max(to)] + (st.sheet[from.min(to)] - st.sheet[via_top]);
    let (rd, rp, ra) = (
        setup.drill / 2.0,
        setup.pad.max(setup.drill) / 2.0,
        setup.antipad.max(setup.pad) / 2.0,
    );
    // Signal vias and return vias, mil.
    let sig: Vec<[f64; 2]> = match setup.pair {
        Some(p) => vec![[0.0, p / 2.0], [0.0, -p / 2.0]],
        None => vec![[0.0, 0.0]],
    };
    let rdist = setup.return_dist.max(ra + rd + 1.0);
    // Return vias stay off the traces, which leave each via along ±x on
    // their layers but which a through return via would short: first
    // straight out from the via (±y), then on each side at the shallowest
    // angle that clears the widest trace.
    let wtr = w[0].max(w[1]) / 2.0 + rp + 1.0;
    let side = (wtr / rdist).clamp(-1.0, 1.0).asin();
    let tilted = side < std::f64::consts::FRAC_PI_2 * 0.9;
    let at = |c: [f64; 2], a: f64| [c[0] + rdist * a.cos(), c[1] + rdist * a.sin()];
    let half = std::f64::consts::FRAC_PI_2;
    let mut spots: Vec<[f64; 2]> = Vec::new();
    match setup.pair {
        Some(p) => {
            let (up, dn) = ([0.0, p / 2.0], [0.0, -p / 2.0]);
            spots.push(at(up, half));
            spots.push(at(dn, -half));
            if tilted {
                // Point-symmetric pairs, so the pair stays balanced.
                spots.push(at(up, side));
                spots.push(at(dn, std::f64::consts::PI + side));
                spots.push(at(up, std::f64::consts::PI - side));
                spots.push(at(dn, -side));
            }
        }
        None => {
            let c = [0.0, 0.0];
            spots.push(at(c, half));
            spots.push(at(c, -half));
            if tilted {
                spots.push(at(c, side));
                spots.push(at(c, std::f64::consts::PI + side));
                spots.push(at(c, std::f64::consts::PI - side));
                spots.push(at(c, -side));
            }
        }
    }
    if setup.returns > spots.len() {
        return Err(format!(
            "{} return vias do not fit at {rdist:.1} mil without touching the traces; \
             at most {} (move them further out for more)",
            setup.returns,
            spots.len()
        ));
    }
    let ret: Vec<[f64; 2]> = spots.into_iter().take(setup.returns).collect();
    // Each return via must clear every signal via's antipad (or the oval
    // one) and the other returns.
    for (k, r) in ret.iter().enumerate() {
        let near_sig = sig
            .iter()
            .any(|c| (r[0] - c[0]).hypot(r[1] - c[1]) < ra + rd + 1.0 - 1e-9)
            || (setup.antipad_oval
                && sig.len() == 2
                && seg_dist(*r, sig[0], sig[1]) < ra + rd + 1.0 - 1e-9);
        let near_ret = ret[..k]
            .iter()
            .any(|q| (r[0] - q[0]).hypot(r[1] - q[1]) < 2.0 * rp);
        if near_sig || near_ret {
            return Err(format!(
                "the return vias at {rdist:.1} mil overlap the antipad or each other"
            ));
        }
    }
    // Cell sizes: fine enough for the drill, the traces and the thinnest
    // slab; coarse cells no more than a twentieth of a wavelength.
    let hmin = st.slabs.iter().map(|s| s.1 - s.0).fold(f64::MAX, f64::min);
    let er_max = st.slabs.iter().map(|s| s.2).fold(1.0, f64::max);
    let mut d0 = if setup.cell > 0.0 {
        setup.cell
    } else {
        // A quarter of the drill: a stub's notch then lands within about
        // 2% of where finer grids converge (a third gave about 7%).
        (setup.drill / 4.0)
            .min(w[0].min(w[1]) / 2.0)
            .min(hmin / 2.0)
            .clamp(0.5, 3.0)
    };
    // Make the trace widths whole numbers of cells.
    // A thin metal edge on a grid line acts as if it reached about a third
    // of a cell further (the one-third rule), so metal is drawn a third of
    // a cell inside its true edges: traces, pads and barrels shrink by
    // that, antipads grow. The narrower trace spans whole cells plus that.
    let wmin = w[0].min(w[1]);
    d0 = wmin / ((wmin / d0 - 2.0 / 3.0).round().max(1.0) + 2.0 / 3.0);
    let edge = d0 / 3.0;
    let lambda = C0 / (setup.fmax_ghz * 1e9) / er_max.sqrt() / MIL;
    let dmax = (lambda / 20.0).max(d0);
    let hbig = st.slabs.iter().map(|s| s.1 - s.0).fold(0.0, f64::max);
    let core = ra.max(rdist + rd).max(rp) + 2.0 * d0;
    let half_pair = setup.pair.map_or(0.0, |p| p / 2.0);
    // The traces' fields reach a few times their height over the plane.
    let h_ref = [(from, r_from), (to, r_to)]
        .iter()
        .flat_map(|&(l, r)| {
            let sh = &st.sheet;
            [r.0, r.1]
                .into_iter()
                .flatten()
                .map(move |p| (sh[p] - sh[l]).abs())
        })
        .fold(0.0f64, f64::max);
    let probe_at = core + (3.0 * h_ref).max(10.0);
    // The resistors' near field (and, over a microstrip, what they
    // radiate) must die down before the probes.
    let outer = [from, to].iter().any(|&l| l == 0 || l == nl - 1);
    let port_at = probe_at
        + if outer {
            (10.0 * h_ref).max(50.0)
        } else {
            (5.0 * h_ref).max(25.0)
        };
    let xspan = port_at + 3.0 * d0.max(h_ref * 0.5);
    let yspan = core + half_pair + (4.0 * h_ref).max(25.0);
    let board = st.sheet[nl - 1];
    // A microstrip's field reaches well up into the air.
    let air = if outer {
        (5.0 * h_ref).max(25.0)
    } else {
        (2.0 * h_ref).max(10.0)
    };
    let _ = hbig;
    // Along the traces, cells small enough to sample the waves finely.
    let x = with_pml(
        mesh_axis(
            -xspan,
            xspan,
            -core,
            core,
            0.0,
            d0,
            (lambda / 40.0).max(d0),
            1.25,
        ),
        8,
    );
    // Fine across the traces too (they run along x at the vias' y).
    let y = with_pml(
        mesh_axis(
            -yspan,
            yspan,
            -core - half_pair,
            core + half_pair,
            -(w[0] / 2.0 - edge) + half_pair,
            d0,
            dmax,
            1.25,
        ),
        8,
    );
    let mut zl: Vec<f64> = vec![-air];
    {
        // Air above, graded.
        let mut zz = Vec::new();
        let mut d = d0;
        let mut p = 0.0;
        while p > -air {
            p -= d;
            zz.push(p.max(-air));
            d = (d * 1.3).min(dmax);
        }
        zz.pop();
        zz.reverse();
        zl.extend(zz);
    }
    for (k, s) in st.slabs.iter().enumerate() {
        let t = s.1 - s.0;
        let n = ((t / (d0 * 1.2)).ceil() as usize).max(2);
        if k == 0 {
            zl.push(s.0);
        }
        for m in 1..=n {
            zl.push(s.0 + t * m as f64 / n as f64);
        }
    }
    {
        let mut d = d0;
        let mut p = board;
        loop {
            d = (d * 1.3).min(dmax);
            p += d;
            if p >= board + air {
                zl.push(board + air);
                break;
            }
            zl.push(p);
        }
    }
    zl.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let z = with_pml(zl, 8);
    Ok(Model {
        st,
        nl,
        from,
        to,
        thru,
        w,
        z0,
        eeff,
        r_from,
        r_to,
        planes,
        via_top,
        via_bot,
        stub,
        rd,
        rp,
        ra,
        sig,
        ret,
        d0,
        edge,
        dmax,
        core,
        half_pair,
        probe_at,
        port_at,
        x,
        y,
        z,
        notes,
        er_max,
    })
}

/// Solves a via transition on `stackup`.
pub fn solve(stackup: &Stackup, setup: &ViaSetup) -> Result<ViaResult, String> {
    solve_with(stackup, setup, &|_| {})
}

/// As `solve`, reporting progress (0 to 1).
pub fn solve_with(
    stackup: &Stackup,
    setup: &ViaSetup,
    progress: &dyn Fn(f64),
) -> Result<ViaResult, String> {
    let clock = std::time::Instant::now();
    // Materials given on the setup stand for the stack-up's.
    let own;
    let stackup = if setup.er.is_some() || setup.df.is_some() {
        own = materials(stackup, setup.er, setup.df);
        &own
    } else {
        stackup
    };
    let Model {
        st,
        nl,
        from,
        to,
        thru,
        w,
        z0,
        eeff,
        r_from,
        r_to,
        planes,
        via_top,
        via_bot,
        stub,
        rd,
        rp,
        ra,
        sig,
        ret,
        d0,
        edge,
        dmax,
        core,
        half_pair,
        probe_at,
        port_at,
        x,
        y,
        z,
        mut notes,
        er_max,
    } = model(stackup, setup)?;
    let (nx, ny, nz) = (x.len() - 1, y.len() - 1, z.len() - 1);
    let (sx, sy) = ((ny + 1) * (nz + 1), nz + 1);
    let total = (nx + 1) * sx;
    if total > 12_000_000 {
        return Err(format!(
            "the grid would have {total} cells: use a larger cell size"
        ));
    }
    let id = |i: usize, j: usize, k: usize| i * sx + j * sy + k;
    let near = |v: &[f64], p: f64| -> usize {
        let mut best = 0;
        for (i, &q) in v.iter().enumerate() {
            if (q - p).abs() < (v[best] - p).abs() {
                best = i;
            }
        }
        best
    };
    let ksheet: Vec<usize> = st.sheet.iter().map(|&s| near(&z, s)).collect();
    // Cell and dual sizes, in metres.
    let prim = |v: &[f64]| -> Vec<f64> { v.windows(2).map(|p| (p[1] - p[0]) * MIL).collect() };
    let dual = |v: &[f64]| -> Vec<f64> {
        let n = v.len();
        (0..n)
            .map(|i| {
                let a = if i > 0 { v[i] - v[i - 1] } else { v[1] - v[0] };
                let b = if i + 1 < n {
                    v[i + 1] - v[i]
                } else {
                    v[n - 1] - v[n - 2]
                };
                (a + b) / 2.0 * MIL
            })
            .collect()
    };
    let (dx, dy, dz) = (prim(&x), prim(&y), prim(&z));
    let (ddx, ddy, ddz) = (dual(&x), dual(&y), dual(&z));
    let dmin = |v: &[f64]| v.iter().cloned().fold(f64::MAX, f64::min);
    let conformal = setup.conformal && !thru;
    // Corrected faces update up to 1.5 times faster than plain ones.
    let dt = if conformal { 0.78 } else { 0.95 }
        / (C0
            * (1.0 / dmin(&dx).powi(2) + 1.0 / dmin(&dy).powi(2) + 1.0 / dmin(&dz).powi(2)).sqrt());
    // Material per cell (Er, conductivity) from the slab the cell's
    // centre is in.
    let fc = setup.fmax_ghz * 0.5e9;
    let cell_mat: Vec<(f64, f64)> = (0..nz)
        .map(|k| {
            let zc = (z[k] + z[k + 1]) / 2.0;
            st.slabs
                .iter()
                .find(|s| zc >= s.0 && zc <= s.1)
                .map_or((1.0, 0.0), |s| {
                    let sigma = if setup.lossy {
                        2.0 * std::f64::consts::PI * fc * EPS0 * s.2 * s.3
                    } else {
                        0.0
                    };
                    (s.2, sigma)
                })
        })
        .collect();
    // E-field coefficients: an edge along z sits in one cell's material; an
    // edge in the x-y plane on the boundary of two slabs takes the mean.
    let edge_mat = |k: usize, along_z: bool| -> (f64, f64) {
        if along_z {
            cell_mat[k.min(nz - 1)]
        } else {
            let a = cell_mat[k.saturating_sub(1).min(nz - 1)];
            let b = cell_mat[k.min(nz - 1)];
            ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
        }
    };
    let coef = |er: f64, sig: f64| -> (f32, f32) {
        let e = EPS0 * er;
        let q = sig * dt / (2.0 * e);
        (((1.0 - q) / (1.0 + q)) as f32, (dt / e / (1.0 + q)) as f32)
    };
    let mut cax = vec![0.0f32; total];
    let mut cbx = vec![0.0f32; total];
    let mut cay = vec![0.0f32; total];
    let mut cby = vec![0.0f32; total];
    let mut caz = vec![0.0f32; total];
    let mut cbz = vec![0.0f32; total];
    for k in 0..=nz {
        let (a, b) = coef(edge_mat(k, false).0, edge_mat(k, false).1);
        let (az, bz) = coef(edge_mat(k, true).0, edge_mat(k, true).1);
        for i in 0..=nx {
            for j in 0..=ny {
                let c = id(i, j, k);
                cax[c] = a;
                cbx[c] = b;
                cay[c] = a;
                cby[c] = b;
                caz[c] = az;
                cbz[c] = bz;
            }
        }
    }
    // Round metal sits at its true edge when conformal (an edge only
    // partly in metal stays free and its faces are corrected below).
    let edge_r = if conformal {
        std::env::var("FDTD_CONF_EDGE")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.0)
            * d0
    } else {
        edge
    };
    // Share of the segment a to b outside metal, from 16 samples.
    let free_of = |a: [f64; 2], b: [f64; 2], metal: &dyn Fn([f64; 2]) -> bool| -> f64 {
        let n = 16;
        let mut free = 0;
        for m in 0..n {
            let t = (m as f64 + 0.5) / n as f64;
            if !metal([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]) {
                free += 1;
            }
        }
        free as f64 / n as f64
    };
    // Whether an edge from a to b is metal: its middle when staircased,
    // all of it when conformal.
    let covered = |a: [f64; 2], b: [f64; 2], metal: &dyn Fn([f64; 2]) -> bool| -> bool {
        if conformal {
            free_of(a, b, metal) == 0.0
        } else {
            metal([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0])
        }
    };
    // Metal: edges set to zero coefficients.
    let pec = |v: &mut Vec<f32>, w: &mut Vec<f32>, c: usize| {
        v[c] = 0.0;
        w[c] = 0.0;
    };
    let inside = |p: [f64; 2], cs: &[[f64; 2]], r: f64| {
        cs.iter()
            .any(|c| (p[0] - c[0]).hypot(p[1] - c[1]) <= r + 1e-9)
    };
    // Planes with antipads.
    let oval = setup.antipad_oval && sig.len() == 2;
    let clear = |p: [f64; 2]| {
        if oval {
            seg_dist(p, sig[0], sig[1]) <= ra + edge_r + 1e-9
        } else {
            inside(p, &sig, ra + edge_r)
        }
    };
    let solid = |p: [f64; 2]| thru || !clear(p);
    for (l, &is_plane) in planes.iter().enumerate() {
        if !is_plane {
            continue;
        }
        let k = ksheet[l];
        for i in 0..=nx {
            for j in 0..=ny {
                if i < nx && covered([x[i], y[j]], [x[i + 1], y[j]], &solid) {
                    pec(&mut cax, &mut cbx, id(i, j, k));
                }
                if j < ny && covered([x[i], y[j]], [x[i], y[j + 1]], &solid) {
                    pec(&mut cay, &mut cby, id(i, j, k));
                }
            }
        }
    }
    // Pads on the barrel's ends and the trace layers.
    let mut pad_layers = vec![via_top, via_bot, from, to];
    pad_layers.sort();
    pad_layers.dedup();
    for &l in pad_layers.iter().filter(|_| !thru) {
        let k = ksheet[l];
        let on_pad = |p: [f64; 2]| inside(p, &sig, rp - edge_r);
        for i in 0..=nx {
            for j in 0..=ny {
                if i < nx && covered([x[i], y[j]], [x[i + 1], y[j]], &on_pad) {
                    pec(&mut cax, &mut cbx, id(i, j, k));
                }
                if j < ny && covered([x[i], y[j]], [x[i], y[j + 1]], &on_pad) {
                    pec(&mut cay, &mut cby, id(i, j, k));
                }
            }
        }
    }
    // Barrels (solid): signal vias over their extent, return vias through.
    let barrel = |cs: &[[f64; 2]],
                  k0: usize,
                  k1: usize,
                  cax: &mut Vec<f32>,
                  cbx: &mut Vec<f32>,
                  cay: &mut Vec<f32>,
                  cby: &mut Vec<f32>,
                  caz: &mut Vec<f32>,
                  cbz: &mut Vec<f32>| {
        let rd = (rd - edge_r).max(0.0);
        let metal = |p: [f64; 2]| inside(p, cs, rd);
        for i in 0..=nx {
            for j in 0..=ny {
                // Only edges near a barrel can touch it.
                if !inside([x[i], y[j]], cs, rd + 2.0 * dmax) {
                    continue;
                }
                let ex_in = i < nx && covered([x[i], y[j]], [x[i + 1], y[j]], &metal);
                let ey_in = j < ny && covered([x[i], y[j]], [x[i], y[j + 1]], &metal);
                let ez_in = metal([x[i], y[j]]);
                for k in k0..=k1 {
                    if k < k1 && ez_in {
                        pec(caz, cbz, id(i, j, k));
                    }
                    if ex_in {
                        pec(cax, cbx, id(i, j, k));
                    }
                    if ey_in {
                        pec(cay, cby, id(i, j, k));
                    }
                }
            }
        }
    };
    if !thru {
        barrel(
            &sig,
            ksheet[via_top],
            ksheet[via_bot],
            &mut cax,
            &mut cbx,
            &mut cay,
            &mut cby,
            &mut caz,
            &mut cbz,
        );
    }
    if !ret.is_empty() && !thru {
        barrel(
            &ret,
            ksheet[0],
            ksheet[nl - 1],
            &mut cax,
            &mut cbx,
            &mut cay,
            &mut cby,
            &mut caz,
            &mut cbz,
        );
    }
    // Traces: the first runs from -x to the via, the second from the via
    // to +x; each at its via's y.
    let x_port = [near(&x, -port_at), near(&x, port_at)];
    // Probes: near the via on each trace (0, 1), and further out (2, 3)
    // to measure each trace's own impedance and propagation.
    let gap = (port_at - probe_at) / 3.0;
    let x_probe = [
        near(&x, -probe_at),
        near(&x, probe_at),
        near(&x, -probe_at - gap),
        near(&x, probe_at + gap),
    ];
    let mut trace_rows: Vec<[Vec<usize>; 2]> = Vec::new(); // per signal via: j nodes of each trace
                                                           // Each trace's metal: (node level, x0, x1, y0, y1) in mil.
    let mut rects: Vec<(usize, f64, f64, f64, f64)> = Vec::new();
    for c in &sig {
        let mut rows: [Vec<usize>; 2] = [Vec::new(), Vec::new()];
        for (t, &l) in [from, to].iter().enumerate() {
            let yc = c[1];
            let js: Vec<usize> = (0..=ny)
                .filter(|&j| (y[j] - yc).abs() <= w[t] / 2.0 - edge + d0 * 0.01)
                .collect();
            let js = if js.is_empty() {
                vec![near(&y, yc)]
            } else {
                js
            };
            let k = ksheet[l];
            let (i0, i1) = if t == 0 {
                (x_port[0], near(&x, 0.0))
            } else {
                (near(&x, 0.0), x_port[1])
            };
            rects.push((k, x[i0], x[i1], y[js[0]], y[*js.last().unwrap()]));
            for i in i0..=i1 {
                for &j in &js {
                    if i < i1 {
                        pec(&mut cax, &mut cbx, id(i, j, k));
                    }
                    if j < *js.last().unwrap() {
                        pec(&mut cay, &mut cby, id(i, j, k));
                    }
                }
            }
            rows[t] = js;
        }
        trace_rows.push(rows);
    }
    // Ports: resistors from each trace's end to its reference plane(s),
    // the first driven.
    let z_ref = 50.0;
    let mut lumped: Vec<Lumped> = Vec::new();
    for (si, rows) in trace_rows.iter().enumerate() {
        for t in 0..2 {
            let l = [from, to][t];
            let r = [r_from, r_to][t];
            let refs: Vec<usize> = [r.0, r.1].into_iter().flatten().collect();
            let i = x_port[t];
            let j = rows[t][rows[t].len() / 2];
            for &p in &refs {
                let (k0, k1) = (ksheet[l].min(ksheet[p]), ksheet[l].max(ksheet[p]));
                let n = (k1 - k0).max(1);
                let r_e = z_ref * refs.len() as f64 / n as f64;
                let a = ddx[i] * ddy[j];
                let mut edges = Vec::new();
                for k in k0..k1 {
                    let c = id(i, j, k);
                    let e = EPS0 * cell_mat[k].0;
                    let beta = dt * dz[k] / (2.0 * r_e * e * a);
                    edges.push((
                        c,
                        ((1.0 - beta) / (1.0 + beta)) as f32,
                        (1.0 / (1.0 + beta)) as f32,
                        (dt / (r_e * e * a * (1.0 + beta))) as f32,
                    ));
                    caz[c] = 1.0;
                    cbz[c] = cbz[c].max((dt / e) as f32);
                }
                // The trace is above the plane when the plane is lower
                // (bigger z): the source pushes the trace up in voltage.
                let sign = if ksheet[p] > ksheet[l] { 1.0 } else { -1.0 };
                let polarity = if si == 0 { 1.0 } else { -1.0 };
                let drive = if t == 0 {
                    sign * polarity / n as f64
                } else {
                    0.0
                };
                lumped.push(Lumped { edges, drive });
            }
        }
    }
    // Probes.
    let mut probes: Vec<[Probe; 4]> = Vec::new();
    for rows in &trace_rows {
        let mk = |p: usize| -> Probe {
            let t = p % 2;
            let l = [from, to][t];
            let r = [r_from, r_to][t];
            let i = x_probe[p];
            let js = &rows[t];
            let jc = js[js.len() / 2];
            let mut v = Vec::new();
            for ii in [i, i + 1] {
                let mut col = Vec::new();
                if let Some(p) = r.0 {
                    // Plane below: V = sum of Ez dz from the trace down.
                    for k in ksheet[l]..ksheet[p] {
                        col.push((id(ii, jc, k), dz[k]));
                    }
                } else if let Some(p) = r.1 {
                    for k in ksheet[p]..ksheet[l] {
                        col.push((id(ii, jc, k), -dz[k]));
                    }
                }
                v.push(col);
            }
            // Current loop at x = i + ½ around the trace.
            let k = ksheet[l];
            let (jl, jr) = (js[0] - 1, *js.last().unwrap());
            let mut cur = Vec::new();
            for j in jl + 1..=jr {
                cur.push((id(i, j, k - 1), ddy[j], 0u8)); // Hy below, +
                cur.push((id(i, j, k), ddy[j], 1u8)); // Hy above, -
            }
            cur.push((id(i, jr, k), ddz[k], 2u8)); // Hz right, +
            cur.push((id(i, jl, k), ddz[k], 3u8)); // Hz left, -
            Probe { v, i: cur }
        };
        probes.push([mk(0), mk(1), mk(2), mk(3)]);
    }
    // CPML.
    let pml = 8;
    let cp = |v: &[f64], half: bool| -> (Vec<f32>, Vec<f32>) {
        let n = v.len();
        let pos: Vec<f64> = if half {
            v.windows(2).map(|p| (p[0] + p[1]) / 2.0).collect()
        } else {
            v.to_vec()
        };
        cpml(
            &pos,
            [v[pml], v[n - 1 - pml]],
            [v[0], v[n - 1]],
            dt,
            [v[1] - v[0], v[n - 1] - v[n - 2]],
        )
    };
    let (bex, cex) = cp(&x, false);
    let (bey, cey) = cp(&y, false);
    let (bez, cez) = cp(&z, false);
    let (bhx, chx) = cp(&x, true);
    let (bhy, chy) = cp(&y, true);
    let (bhz, chz) = cp(&z, true);
    let inv = |v: &[f64]| -> Vec<f32> { v.iter().map(|d| (1.0 / d) as f32).collect() };
    let (ipx, ipy, ipz) = (inv(&dx), inv(&dy), inv(&dz));
    let (idx, idy, idz) = (inv(&ddx), inv(&ddy), inv(&ddz));
    // Conformal faces (Dey-Mittra): a face that metal cuts sees E only on
    // the free part of its edges, over its free area. Each entry: (H
    // component 0 x, 1 y, 2 z; cell; the extra E terms as (E component,
    // cell, weight)), applied after the plain H update. Faces whose free
    // area is too small for their edges stay staircased.
    type Face = (u8, usize, Vec<(u8, usize, f32)>);
    let mut faces: Vec<Face> = Vec::new();
    let (mut kept, mut skipped) = (0usize, 0usize);
    if conformal {
        let sig_span = (ksheet[via_top], ksheet[via_bot]);
        let ret_span = (ksheet[0], ksheet[nl - 1]);
        let is_plane: Vec<bool> = (0..=nz)
            .map(|k| (0..nl).any(|l| planes[l] && ksheet[l] == k))
            .collect();
        let is_pad: Vec<bool> = (0..=nz)
            .map(|k| pad_layers.iter().any(|&l| ksheet[l] == k))
            .collect();
        let rd_c = (rd - edge_r).max(0.0);
        let rp_c = rp - edge_r;
        let has_ret = !ret.is_empty();
        let metal_v = |k: usize, p: [f64; 2]| -> bool {
            k >= sig_span.0 && k < sig_span.1 && inside(p, &sig, rd_c)
                || has_ret && k >= ret_span.0 && k < ret_span.1 && inside(p, &ret, rd_c)
        };
        let metal_h = |k: usize, p: [f64; 2]| -> bool {
            is_plane[k] && !clear(p)
                || is_pad[k] && inside(p, &sig, rp_c)
                || k >= sig_span.0 && k <= sig_span.1 && inside(p, &sig, rd_c)
                || has_ret && k >= ret_span.0 && k <= ret_span.1 && inside(p, &ret, rd_c)
                || rects.iter().any(|r| {
                    r.0 == k
                        && p[0] >= r.1 - 1e-9
                        && p[0] <= r.2 + 1e-9
                        && p[1] >= r.3 - 1e-9
                        && p[1] <= r.4 + 1e-9
                })
        };
        let level = |k: usize| {
            is_plane[k]
                || is_pad[k]
                || k >= sig_span.0 && k <= sig_span.1
                || has_ret && k >= ret_span.0 && k <= ret_span.1
        };
        let reach = core + dmax;
        let ia = x.partition_point(|&v| v < -reach).saturating_sub(1).max(1);
        let ib = x.partition_point(|&v| v <= reach).min(nx);
        let ja = y
            .partition_point(|&v| v < -reach - half_pair)
            .saturating_sub(1)
            .max(1);
        let jb = y.partition_point(|&v| v <= reach + half_pair).min(ny);
        // (E component, cell, free share, sign, plain weight 1/d).
        type Side = (u8, usize, f64, f64, f32);
        let mut push = |comp: u8, c: usize, af: f64, sides: [Side; 4]| {
            let most = sides.iter().map(|e| e.2).fold(0.0, f64::max);
            if most <= 0.0 || af >= 0.999 && sides.iter().all(|e| e.2 >= 0.999) {
                return;
            }
            // A sliver (little free area beside a long free edge) would
            // need a shorter time step: it borrows area up to the stable
            // ratio instead.
            let af = if most / af.max(1e-9) > 1.5 {
                skipped += 1;
                most / 1.5
            } else {
                af
            };
            let list: Vec<(u8, usize, f32)> = sides
                .iter()
                .filter(|e| e.2 > 0.0 && (e.2 / af - 1.0).abs() > 1e-6)
                .map(|e| (e.0, e.1, (e.3 * (e.2 / af - 1.0)) as f32 * e.4))
                .collect();
            if !list.is_empty() {
                kept += 1;
                faces.push((comp, c, list));
            }
        };
        let free_v = |k: usize, p: [f64; 2]| if metal_v(k, p) { 0.0 } else { 1.0 };
        for k in 0..=nz {
            let lk = level(k);
            let lk1 = k < nz && level(k + 1);
            for i in ia..ib {
                for j in ja..jb {
                    let (x0, x1, y0, y1) = (x[i], x[i + 1], y[j], y[j + 1]);
                    // Hz (i+½, j+½, k).
                    if lk && k >= 1 && k < nz {
                        let m = |p: [f64; 2]| metal_h(k, p);
                        let mut a = 0;
                        for u in 0..6 {
                            for v in 0..6 {
                                let px = x0 + (x1 - x0) * (u as f64 + 0.5) / 6.0;
                                let py = y0 + (y1 - y0) * (v as f64 + 0.5) / 6.0;
                                if !m([px, py]) {
                                    a += 1;
                                }
                            }
                        }
                        push(
                            2,
                            id(i, j, k),
                            a as f64 / 36.0,
                            [
                                (0, id(i, j, k), free_of([x0, y0], [x1, y0], &m), 1.0, ipy[j]),
                                (
                                    0,
                                    id(i, j + 1, k),
                                    free_of([x0, y1], [x1, y1], &m),
                                    -1.0,
                                    ipy[j],
                                ),
                                (
                                    1,
                                    id(i, j, k),
                                    free_of([x0, y0], [x0, y1], &m),
                                    -1.0,
                                    ipx[i],
                                ),
                                (
                                    1,
                                    id(i + 1, j, k),
                                    free_of([x1, y0], [x1, y1], &m),
                                    1.0,
                                    ipx[i],
                                ),
                            ],
                        );
                    }
                    if k >= nz || !(lk || lk1) {
                        continue;
                    }
                    let mh0 = |p: [f64; 2]| metal_h(k, p);
                    let mh1 = |p: [f64; 2]| metal_h(k + 1, p);
                    let mv = |p: [f64; 2]| metal_v(k, p);
                    // Hx (i, j+½, k+½).
                    push(
                        0,
                        id(i, j, k),
                        free_of([x0, y0], [x0, y1], &mv),
                        [
                            (
                                1,
                                id(i, j, k),
                                free_of([x0, y0], [x0, y1], &mh0),
                                1.0,
                                ipz[k],
                            ),
                            (
                                1,
                                id(i, j, k + 1),
                                free_of([x0, y0], [x0, y1], &mh1),
                                -1.0,
                                ipz[k],
                            ),
                            (2, id(i, j, k), free_v(k, [x0, y0]), -1.0, ipy[j]),
                            (2, id(i, j + 1, k), free_v(k, [x0, y1]), 1.0, ipy[j]),
                        ],
                    );
                    // Hy (i+½, j, k+½).
                    push(
                        1,
                        id(i, j, k),
                        free_of([x0, y0], [x1, y0], &mv),
                        [
                            (
                                0,
                                id(i, j, k),
                                free_of([x0, y0], [x1, y0], &mh0),
                                -1.0,
                                ipz[k],
                            ),
                            (
                                0,
                                id(i, j, k + 1),
                                free_of([x0, y0], [x1, y0], &mh1),
                                1.0,
                                ipz[k],
                            ),
                            (2, id(i, j, k), free_v(k, [x0, y0]), 1.0, ipx[i]),
                            (2, id(i + 1, j, k), free_v(k, [x1, y0]), -1.0, ipx[i]),
                        ],
                    );
                }
            }
        }
        notes.push(format!(
            "conformal metal: {kept} faces cut where the round shapes really are ({skipped} slivers given a little extra area)"
        ));
    }
    let ch = (dt / MU0) as f32;
    // Excitation: a Gaussian down 20 dB at fmax.
    let tau = (10.0f64.ln()).sqrt() / (std::f64::consts::PI * setup.fmax_ghz * 1e9);
    let t0 = 4.5 * tau;
    let vs = |t: f64| (-((t - t0) / tau).powi(2)).exp();
    // Frequencies and running transforms.
    let nf = setup.points.max(10);
    let freqs: Vec<f64> = (1..=nf)
        .map(|k| setup.fmax_ghz * 1e9 * k as f64 / nf as f64)
        .collect();
    // Per port side (2), per signal via: V and I transforms.
    let ns = sig.len();
    let mut fv = vec![vec![Cx::default(); nf]; 4 * ns];
    let mut fi = vec![vec![Cx::default(); nf]; 4 * ns];
    let rot: Vec<Cx> = freqs
        .iter()
        .map(|f| Cx::expj(-2.0 * std::f64::consts::PI * f * dt))
        .collect();
    let mut ph_e: Vec<Cx> = vec![Cx::new(1.0, 0.0); nf];
    let mut ph_h: Vec<Cx> = freqs
        .iter()
        .map(|f| Cx::expj(-2.0 * std::f64::consts::PI * f * dt * 0.5))
        .collect();
    // Fields.
    let mut ex = vec![0.0f32; total];
    let mut ey = vec![0.0f32; total];
    let mut ez = vec![0.0f32; total];
    let mut hx = vec![0.0f32; total];
    let mut hy = vec![0.0f32; total];
    let mut hz = vec![0.0f32; total];
    let mut pe: Vec<Vec<f32>> = (0..6).map(|_| vec![0.0f32; total]).collect();
    let mut ph: Vec<Vec<f32>> = (0..6).map(|_| vec![0.0f32; total]).collect();
    // Steps: until the fields have died away, at most enough for the
    // slowest wave to cross the board twenty times.
    let span = (x[nx] - x[0]).max(y[ny] - y[0]) * MIL * er_max.sqrt() / C0;
    let max_steps = (((t0 * 2.0 + 20.0 * span) / dt) as usize).clamp(2000, 400_000);
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(16);
    let chunk = nx.div_ceil(threads).max(1);
    let mut steps = 0;
    let mut peak = 0.0f64;
    let mut quiet = 0usize;
    let mut old: Vec<f32> = Vec::new();
    let pml_of = |c: &[f32]| -> Vec<usize> { (0..c.len()).filter(|&i| c[i] != 0.0).collect() };
    let k3 = Kernel {
        nx,
        ny,
        nz,
        sx,
        sy,
        ch,
        cax: &cax,
        cbx: &cbx,
        cay: &cay,
        cby: &cby,
        caz: &caz,
        cbz: &cbz,
        ipx: &ipx,
        ipy: &ipy,
        ipz: &ipz,
        idx: &idx,
        idy: &idy,
        idz: &idz,
        be: [&bex, &bey, &bez],
        ce: [&cex, &cey, &cez],
        bh: [&bhx, &bhy, &bhz],
        chh: [&chx, &chy, &chz],
        pml_e: [pml_of(&cex), pml_of(&cey), pml_of(&cez)],
        pml_h: [pml_of(&chx), pml_of(&chy), pml_of(&chz)],
    };
    if std::env::var("FDTD_DEBUG").is_ok() {
        eprintln!(
            "setup {:.2} s, grid {nx}x{ny}x{nz}",
            clock.elapsed().as_secs_f64()
        );
    }
    // Field maps: the cut planes' nodes, and running transforms of the
    // six components there (sampled every `every` steps, still eight or
    // more samples a cycle).
    let mut fcap = FieldCapture::new(
        setup,
        &freqs,
        dt,
        &x,
        &y,
        &z,
        nx,
        ny,
        nz,
        &ksheet,
        &st,
        from,
        to,
        via_top,
        via_bot,
        &sig,
        &|i, j, k| cbx[id(i, j, k)] == 0.0 && cby[id(i, j, k)] == 0.0,
    );
    let mut t_h = 0.0;
    let mut t_e = 0.0;
    for n in 0..max_steps {
        steps = n + 1;
        // H update.
        let tq = std::time::Instant::now();
        update_h(
            &k3, &mut hx, &mut hy, &mut hz, &mut ph, &ex, &ey, &ez, chunk,
        );
        for (comp, c, list) in &faces {
            let mut acc = 0.0f32;
            for &(ec, e, w) in list {
                acc += w * match ec {
                    0 => ex[e],
                    1 => ey[e],
                    _ => ez[e],
                };
            }
            match comp {
                0 => hx[*c] -= ch * acc,
                1 => hy[*c] -= ch * acc,
                _ => hz[*c] -= ch * acc,
            }
        }
        t_h += tq.elapsed().as_secs_f64();
        // Sample I (at time (n + ½) dt).
        for (s, pr) in probes.iter().enumerate() {
            for t in 0..4 {
                let mut cur = 0.0;
                for &(c, len, kind) in &pr[t].i {
                    cur += match kind {
                        0 => hy[c] as f64 * len,
                        1 => -(hy[c] as f64) * len,
                        2 => hz[c] as f64 * len,
                        _ => -(hz[c] as f64) * len,
                    };
                }
                // The loop as laid out runs clockwise seen from +x.
                let cur = -cur;
                let q = &mut fi[t * ns + s];
                for f in 0..nf {
                    q[f] = q[f].add(ph_h[f].scale(cur));
                }
            }
        }
        // E update.
        old.clear();
        for lp in &lumped {
            for e in &lp.edges {
                old.push(ez[e.0]);
            }
        }
        let tq = std::time::Instant::now();
        update_e(
            &k3, &mut ex, &mut ey, &mut ez, &mut pe, &hx, &hy, &hz, chunk,
        );
        t_e += tq.elapsed().as_secs_f64();
        // Resistors and the source (at time (n + ½) dt).
        let v_now = vs((n as f64 + 0.5) * dt);
        let mut q = 0;
        for lp in &lumped {
            for &(c, alpha, gamma, delta) in &lp.edges {
                let e0 = old[q];
                q += 1;
                let curl = ez[c] - e0;
                ez[c] = alpha * e0 + gamma * curl - delta * (lp.drive * v_now) as f32;
            }
        }
        // Sample V (at time (n + 1) dt).
        let mut vmax = 0.0f64;
        for (s, pr) in probes.iter().enumerate() {
            for t in 0..4 {
                let mut vv = 0.0;
                for col in &pr[t].v {
                    let mut sum = 0.0;
                    for &(c, d) in col {
                        sum += ez[c] as f64 * d;
                    }
                    vv += sum / pr[t].v.len() as f64;
                }
                // V of the trace over the plane is −∫E·dl from the plane.
                let vv = -vv;
                vmax = vmax.max(vv.abs());
                let q = &mut fv[t * ns + s];
                for f in 0..nf {
                    q[f] = q[f].add(ph_e[f].mul(rot[f]).scale(vv));
                }
            }
        }
        if let Some(c) = fcap.as_mut() {
            c.sample(n, dt, id, [&ex, &ey, &ez], [&hx, &hy, &hz]);
        }
        for f in 0..nf {
            ph_e[f] = ph_e[f].mul(rot[f]);
            ph_h[f] = ph_h[f].mul(rot[f]);
        }
        peak = peak.max(vmax);
        if (n as f64) * dt > 3.0 * t0 && vmax < peak * 1e-3 {
            quiet += 1;
            if quiet > 1000 {
                break;
            }
        } else {
            quiet = 0;
        }
        if n % 200 == 0 {
            progress(n as f64 / max_steps as f64);
            crate::cancel::check()?;
        }
    }
    if std::env::var("FDTD_DEBUG").is_ok() {
        eprintln!(
            "H {t_h:.2} s, E {t_e:.2} s, all {:.2} s",
            clock.elapsed().as_secs_f64()
        );
    }
    if steps == max_steps {
        notes.push("stopped before the fields had died away: the result may ring".into());
    }
    let xh = |i: usize| (x[i] + x[i + 1]) / 2.0 * MIL;
    let xp = [
        xh(x_probe[0]),
        xh(x_probe[1]),
        xh(x_probe[2]),
        xh(x_probe[3]),
    ];
    let slow = crate::viafield::slowing(stackup, setup);
    let Extracted {
        s11,
        s21,
        zline,
        a1_at,
        power,
        z_via,
    } = extract(
        &st, setup, from, to, &freqs, &fv, &fi, ns, z0, eeff, xp, true, slow, &mut notes,
    );
    if power > 1.005 {
        notes.push(format!(
            "the grid gave up to {:.1} % more power out than in; scaled back to passive (a finer cell would help)",
            (power - 1.0) * 100.0
        ));
    }
    if ns == 2 {
        notes.push(format!(
            "the pair's traces enter the vias at the vias' pitch (uncoupled), {:.1} Ω each",
            (z0[0] * z0[1]).sqrt()
        ));
    }
    let fields = match fcap {
        Some(c) => {
            let metal = |i: usize, j: usize, k: usize| {
                let q = id(i, j, k);
                [cbx[q], cby[q], cbz[q]]
                    .iter()
                    .filter(|&&b| b == 0.0)
                    .count()
                    >= 2
            };
            let er_at = |k: usize| {
                let a = cell_mat[k.saturating_sub(1).min(nz - 1)].0;
                let b = cell_mat[k.min(nz - 1)].0;
                ((a + b) / 2.0) as f32
            };
            c.finish(
                &a1_at, &metal, &er_at, &x, &y, &z, &sig, &ret, rd, ra, &st.names, setup,
            )
        }
        None => Vec::new(),
    };
    Ok(ViaResult {
        fields,
        f: freqs.iter().map(|f| f / 1e9).collect(),
        s11,
        s21,
        z_ref: if ns == 2 { 2.0 * z_ref } else { z_ref },
        w,
        z0,
        z_line: zline,
        stub,
        cells: nx * ny * nz,
        steps,
        cell: d0,
        power,
        z_via,
        notes,
        err11: Vec::new(),
        err21: Vec::new(),
    })
}

/// What the probes' transforms give.
pub(crate) struct Extracted {
    pub s11: Vec<Cx>,
    pub s21: Vec<Cx>,
    pub zline: [f64; 2],
    pub a1_at: Vec<Cx>,
    pub power: f64,
    pub z_via: Option<f64>,
}

/// S-parameters at the via from the probes' voltage and current
/// transforms (`fv`, `fi`: probe `t` of signal via `s` at `t * ns + s`;
/// probes 0 and 1 near the via on the two traces, 2 and 3 further out),
/// the probes' x in metres, and the barrel's loss when asked for.
/// `passive` scales back any point that gives out more power than in.
pub(crate) fn extract(
    st: &Stack,
    setup: &ViaSetup,
    from: usize,
    to: usize,
    freqs: &[f64],
    fv: &[Vec<Cx>],
    fi: &[Vec<Cx>],
    ns: usize,
    z0: [f64; 2],
    eeff: [f64; 2],
    xp: [f64; 4],
    passive: bool,
    slow: f64,
    notes: &mut Vec<String>,
) -> Extracted {
    let z_ref = 50.0;
    let nf = freqs.len();
    // Power waves, each trace normalised to its own impedance as the
    // grid sees it (from the two probes on it), then moved to the via
    // with the trace's own propagation.
    let zr = if ns == 2 { 2.0 * z_ref } else { z_ref };
    let pair_vi = |t: usize, f: usize| -> (Cx, Cx) {
        if ns == 1 {
            (fv[t][f], fi[t][f])
        } else {
            // Differential: Vd = Vp − Vn, Id = (Ip − In) / 2.
            (
                fv[t * ns][f].add(fv[t * ns + 1][f].scale(-1.0)),
                fi[t * ns][f].add(fi[t * ns + 1][f].scale(-1.0)).scale(0.5),
            )
        }
    };
    let mut s11 = Vec::with_capacity(nf);
    let mut s21 = Vec::with_capacity(nf);
    let mut zline = [0.0f64; 2];
    let mut a1_at: Vec<Cx> = Vec::with_capacity(nf);
    let z_design = (z0[0] * z0[1]).sqrt() * if ns == 2 { 2.0 } else { 1.0 };
    for f in 0..nf {
        let mut zc = [Cx::new(zr, 0.0); 2];
        let mut gam = [Cx::default(); 2];
        for t in 0..2 {
            // Far and near probe: (P, Q) in the direction of +x.
            let (p, q) = if t == 0 { (2, 0) } else { (1, 3) };
            let (v1, i1) = pair_vi(p, f);
            let (v2, i2) = pair_vi(q, f);
            let len = (xp[q] - xp[p]).abs();
            let a = v1.mul(i1).add(v2.mul(i2)).div(v1.mul(i2).add(v2.mul(i1)));
            let b = v1.add(a.mul(v2).scale(-1.0)).div(i2);
            let c = i1.add(a.mul(i2).scale(-1.0)).div(v2);
            let z = csqrt(b.div(c));
            let z = if z.re < 0.0 { z.scale(-1.0) } else { z };
            // γ·len = acosh(A).
            let g = clog(a.add(csqrt(a.mul(a).add(Cx::new(-1.0, 0.0)))));
            let g = Cx::new(g.re.abs(), g.im.abs()).scale(1.0 / len);
            if z.re.is_finite() && z.re > zr * 0.3 && z.re < zr * 3.0 {
                zc[t] = z;
            }
            if g.im.is_finite() {
                gam[t] = g;
            }
            if f == nf / 4 {
                zline[t] = zc[t].re;
            }
            if std::env::var("FDTD_DEBUG").is_ok() && f % 10 == 0 {
                eprintln!(
                    "f {:.1} line {t} Zc {:.2}{:+.2}j gamma*len {:.4}{:+.4}j len {:.1} mil",
                    freqs[f] / 1e9,
                    z.re,
                    z.im,
                    g.re * len,
                    g.im * len,
                    len / MIL
                );
            }
        }
        // The traces' own waves, moved to the via's centre, give the
        // voltage and current there on each side.
        let (d1, d2) = (xp[0].abs(), xp[1].abs());
        // Fall back on the field solver's delay where the probes could
        // not tell (very low frequencies).
        let gamma = |t: usize, e: f64| {
            if gam[t].im > 0.0 {
                gam[t]
            } else {
                Cx::new(0.0, 2.0 * std::f64::consts::PI * freqs[f] * e.sqrt() / C0)
            }
        };
        let ex = |g: Cx, d: f64| {
            let e = g.scale(d);
            Cx::expj(e.im).scale(e.re.exp())
        };
        let at_via = |t: usize, d: f64, toward: f64| -> (Cx, Cx) {
            let (v, i) = pair_vi(t, f);
            let z = zc[t];
            let fwd = v.add(i.mul(z)).scale(0.5);
            let back = v.add(i.mul(z).scale(-1.0)).scale(0.5);
            let g = gamma(t, eeff[t]);
            // Forward waves run +x: the via is +d1 from probe 0, −d2 from
            // probe 1.
            let fwd = fwd.mul(ex(g, -toward * d));
            let back = back.mul(ex(g, toward * d));
            (fwd.add(back), fwd.add(back.scale(-1.0)).div(z))
        };
        let (v1, i1) = at_via(0, d1, 1.0);
        let (v2, i2) = at_via(1, d2, -1.0);
        // Reference: the grid's own version of the design impedance.
        let zg = csqrt(zc[0].mul(zc[1])).scale(zr / z_design);
        let wave = |v: Cx, i: Cx, sgn: f64| v.add(i.mul(zg).scale(sgn)).div(csqrt(zg).scale(2.0));
        let a1 = wave(v1, i1, 1.0);
        a1_at.push(a1);
        let b1 = wave(v1, i1, -1.0);
        let b2 = wave(v2, i2, 1.0);
        // The far resistor is not quite the reference, so a little comes
        // back (a2). Taking S22 = S11 and S12 = S21 for that small wave:
        // b1 = S11 a1 + S21 a2, b2 = S21 a1 + S11 a2.
        let a2 = wave(v2, i2, -1.0);
        let det = a1.mul(a1).add(a2.mul(a2).scale(-1.0));
        let (m11, m21) = if det.abs() > 1e-30 {
            (
                b1.mul(a1).add(b2.mul(a2).scale(-1.0)).div(det),
                b2.mul(a1).add(b1.mul(a2).scale(-1.0)).div(det),
            )
        } else {
            (b1.div(a1), b2.div(a1))
        };
        s11.push(m11);
        s21.push(m21);
    }
    if std::env::var("FDTD_DEBUG").is_ok() {
        eprintln!("grid line impedance {zline:?}");
    }
    // A lossless or lossy via cannot give out more power than it takes
    // in: where the grid's small errors say otherwise, scale both back.
    let mut power = 0.0f64;
    for k in 0..s11.len() {
        let p = s11[k].abs().powi(2) + s21[k].abs().powi(2);
        power = power.max(p);
        if p > 1.0 && passive {
            let g = 1.0 / p.sqrt();
            s11[k] = s11[k].scale(g);
            s21[k] = s21[k].scale(g);
        }
    }
    // The via's own impedance, from S11 where the barrel is electrically
    // short: a line's as much slower than the barrel alone as its pads and
    // planes make it. (With the barrel's own delay a pair HFSS gives 119 ohm
    // read as 138; the grid's own phase through the via is not good enough.)
    let z_via = {
        let (za, zb) = (st.sheet[from], st.sheet[to]);
        let (lo, hi) = (za.min(zb), za.max(zb));
        let len = hi - lo;
        let (mut w, mut sum) = (0.0, 0.0);
        for sl in &st.slabs {
            let t = (sl.1.min(hi) - sl.0.max(lo)).max(0.0);
            w += t;
            sum += t * sl.2;
        }
        let er = if w > 0.0 { sum / w } else { 4.0 };
        let pts: Vec<(f64, Cx)> = freqs
            .iter()
            .zip(&s11)
            .map(|(&f, &s)| {
                (
                    std::f64::consts::TAU * f * er.sqrt() * len * slow * MIL / C0,
                    s,
                )
            })
            .filter(|(th, _)| *th > 0.02 && *th <= 0.6)
            .collect();
        (len > 1.0 && pts.len() >= 3).then(|| {
            let err = |zv: f64| -> f64 {
                pts.iter()
                    .map(|&(th, m)| {
                        let (sn, cs) = th.sin_cos();
                        let num = Cx::new(0.0, (zv - 1.0 / zv) * sn);
                        let den = Cx::new(2.0 * cs, (zv + 1.0 / zv) * sn);
                        let d = num.div(den).add(m.scale(-1.0));
                        d.abs().powi(2)
                    })
                    .sum()
            };
            // Log-spaced scan, then golden-section refinement.
            let mut best = (f64::MAX, 1.0);
            for k in 0..=200 {
                let zv = 10f64.powf(-1.0 + 2.0 * k as f64 / 200.0);
                let e = err(zv);
                if e < best.0 {
                    best = (e, zv);
                }
            }
            let (mut a, mut b) = (best.1 / 1.03, best.1 * 1.03);
            for _ in 0..40 {
                let m1 = a + 0.382 * (b - a);
                let m2 = a + 0.618 * (b - a);
                if err(m1) < err(m2) {
                    b = m2;
                } else {
                    a = m1;
                }
            }
            (a + b) / 2.0 * zr
        })
    };
    // Loss along the barrel, which the grid's perfect copper leaves out:
    // a coaxial line of the barrel's length, the drill inside the antipad,
    // at the via's own impedance (each leg's, Zdiff/2, for a pair).
    if setup.metal_loss {
        let (za, zb) = (st.sheet[from], st.sheet[to]);
        let (lo, hi) = (za.min(zb), za.max(zb));
        let (mut w, mut er_sum, mut df_sum) = (0.0, 0.0, 0.0);
        for sl in &st.slabs {
            let t = (sl.1.min(hi) - sl.0.max(lo)).max(0.0);
            w += t;
            er_sum += t * sl.2;
            df_sum += t * if sl.3 > 0.0 { sl.3 } else { 0.02 };
        }
        if w > 0.0 {
            let (er, df) = (er_sum / w, df_sum / w);
            let len = (hi - lo) * MIL;
            let a = setup.drill / 2.0 * MIL;
            let b = (setup.antipad / 2.0 * MIL).max(a * 1.05);
            let z_leg = z_via
                .map(|z| if ns == 2 { z / 2.0 } else { z })
                .filter(|z| *z > 1.0)
                .unwrap_or(60.0 / er.sqrt() * (b / a).ln());
            const RHO: f64 = 1.72e-8;
            let mut at_mid = (0.0, 0.0);
            for (k, &f) in freqs.iter().enumerate() {
                let rs = (std::f64::consts::PI * f * MU0 * RHO).sqrt()
                    * crate::sim::loss::rough(f, setup.rough_um);
                let ac = rs / (2.0 * z_leg) * (1.0 / a + 1.0 / b) / std::f64::consts::TAU;
                let ad = if setup.lossy {
                    0.0
                } else {
                    std::f64::consts::PI * f * er.sqrt() * df / C0
                };
                s21[k] = s21[k].scale((-(ac + ad) * len).exp());
                if f <= setup.fmax_ghz * 0.5e9 {
                    at_mid = (ac * len * 8.686, ad * len * 8.686);
                }
            }
            notes.push(format!(
                "barrel loss added (copper {:.1} um rough, Df {:.4}): {:.3} dB copper + {:.3} dB dielectric at {:.0} GHz",
                setup.rough_um,
                df,
                at_mid.0,
                at_mid.1,
                setup.fmax_ghz / 2.0
            ));
        }
    }
    Extracted {
        s11,
        s21,
        zline,
        a1_at,
        power,
        z_via,
    }
}

/// How much a result moves when the grid is refined.
#[derive(Clone, Debug)]
pub struct MeshCheck {
    pub coarse: ViaResult,
    pub fine: ViaResult,
    /// Largest change in |S11| where it is above −40 dB, and in |S21|, dB.
    pub d_s11_db: f64,
    pub d_s21_db: f64,
}

impl MeshCheck {
    /// Plain words on whether the grid was fine enough.
    pub fn verdict(&self) -> String {
        let ok = self.d_s11_db < 2.0 && self.d_s21_db < 0.2;
        format!(
            "cell {:.2} -> {:.2} mil: |S11| moves up to {:.1} dB, |S21| up to {:.2} dB; {}",
            self.coarse.cell,
            self.fine.cell,
            self.d_s11_db,
            self.d_s21_db,
            if ok {
                "converged"
            } else {
                "not converged: use the finer cell (--cell) for this via"
            }
        )
    }
}

/// Solves `setup` on its own grid and on one 0.7 times as fine, and
/// compares them.
pub fn check_mesh(
    stackup: &Stackup,
    setup: &ViaSetup,
    progress: &dyn Fn(f64),
) -> Result<MeshCheck, String> {
    let coarse = solve_with(stackup, setup, &|p| progress(p * 0.3))?;
    let mut f = setup.clone();
    f.cell = coarse.cell * 0.7;
    let fine = solve_with(stackup, &f, &|p| progress(0.3 + p * 0.7))?;
    let (mut d11, mut d21) = (0.0f64, 0.0f64);
    for k in 0..coarse.f.len().min(fine.f.len()) {
        let (a, b) = (coarse.s11[k].db(), fine.s11[k].db());
        if a.max(b) > -40.0 {
            d11 = d11.max((a - b).abs());
        }
        d21 = d21.max((coarse.s21[k].db() - fine.s21[k].db()).abs());
    }
    Ok(MeshCheck {
        coarse,
        fine,
        d_s11_db: d11,
        d_s21_db: d21,
    })
}

/// How close an accurate solve must get.
#[derive(Clone, Copy, Debug)]
pub struct Tolerance {
    /// Largest change in |S11| between the last two grids, dB (where
    /// |S11| is above -40 dB).
    pub s11_db: f64,
    /// Largest change in |S21|, dB.
    pub s21_db: f64,
    /// Most cells the finest grid may have.
    pub max_cells: usize,
    /// Most grids to solve.
    pub max_runs: usize,
}

impl Default for Tolerance {
    fn default() -> Self {
        Tolerance {
            s11_db: 1.0,
            s21_db: 0.05,
            max_cells: 9_000_000,
            max_runs: 4,
        }
    }
}

/// An accurate solve: the grids solved, and the result extrapolated to
/// a zero cell size with its uncertainty.
#[derive(Clone, Debug)]
pub struct Converged {
    pub runs: Vec<ViaResult>,
    pub best: ViaResult,
    /// The convergence order seen on the last three grids, if steady.
    pub order: Option<f64>,
    pub converged: bool,
    /// Changes between the last two grids, dB.
    pub d_s11_db: f64,
    pub d_s21_db: f64,
}

impl Converged {
    pub fn verdict(&self) -> String {
        let mut out = String::new();
        for r in &self.runs {
            let n = r.f.len();
            let worst = r.s11.iter().map(|s| s.db()).fold(f64::MIN, f64::max);
            out.push_str(&format!(
                "  grid {:.2} mil, {:.2} M cells: worst S11 {:.1} dB, S21 {:.3} dB at {:.1} GHz{}\n",
                r.cell,
                r.cells as f64 / 1e6,
                worst,
                r.s21[n - 1].db(),
                r.f[n - 1],
                r.z_via.map_or(String::new(), |z| format!(", via {z:.1} ohm"))
            ));
        }
        out.push_str(&format!(
            "  |S11| moved {:.2} dB and |S21| {:.3} dB between the last two; {}; {}",
            self.d_s11_db,
            self.d_s21_db,
            if self.converged {
                "converged"
            } else {
                "NOT converged within the limits, so the error bars are wide"
            },
            match self.order {
                Some(p) => format!("extrapolated to zero cell size (order {p:.1})"),
                None =>
                    "the finest grid is kept (the changes are not yet shrinking steadily)".into(),
            }
        ));
        out
    }
}

/// Largest change in |S11| (where above -40 dB) and |S21| between two
/// results, dB.
fn moved(a: &ViaResult, b: &ViaResult) -> (f64, f64) {
    let (mut d11, mut d21) = (0.0f64, 0.0f64);
    for k in 0..a.f.len().min(b.f.len()) {
        let (x, y) = (a.s11[k].db(), b.s11[k].db());
        if x.max(y) > -40.0 {
            d11 = d11.max((x - y).abs());
        }
        d21 = d21.max((a.s21[k].db() - b.s21[k].db()).abs());
    }
    (d11, d21)
}

/// The convergence order p from three grids h1 > h2 > h3, solving
/// (h1^p - h2^p) / (h2^p - h3^p) = e12 / e23; None when the changes do
/// not shrink like a power of the cell (the grids are not yet in the
/// asymptotic range).
fn order(h: [f64; 3], e12: f64, e23: f64) -> Option<f64> {
    if e23 <= 1e-12 || e12 <= 1e-12 {
        return None;
    }
    let want = e12 / e23;
    let f = |p: f64| (h[0].powf(p) - h[1].powf(p)) / (h[1].powf(p) - h[2].powf(p)) - want;
    let (mut a, mut b) = (0.5, 3.0);
    if f(a) * f(b) > 0.0 {
        return None;
    }
    for _ in 0..60 {
        let m = (a + b) / 2.0;
        if f(a) * f(m) <= 0.0 {
            b = m;
        } else {
            a = m;
        }
    }
    Some((a + b) / 2.0)
}

/// Solves on finer and finer grids (0.7 times each step) until S11 and
/// S21 stop moving by more than `tol`, then extrapolates the last ones
/// to a zero cell size (Richardson) and gives each frequency an error
/// bar: how far the finest grid is from that limit.
pub fn converge(
    stackup: &Stackup,
    setup: &ViaSetup,
    tol: &Tolerance,
    progress: &dyn Fn(f64),
) -> Result<Converged, String> {
    let mut runs: Vec<ViaResult> = Vec::new();
    let mut s = setup.clone();
    let mut converged = false;
    let (mut d11, mut d21) = (f64::MAX, f64::MAX);
    // Each grid costs about 2.9 times the last (and steps 1.4 times).
    let weights = [1.0, 4.0, 12.0, 35.0, 100.0, 290.0];
    let total: f64 = weights[..tol.max_runs.min(6)].iter().sum();
    let mut done = 0.0;
    while runs.len() < tol.max_runs.max(2) {
        let w = weights[runs.len().min(5)] / total;
        let r = solve_with(stackup, &s, &|p| progress((done + w * p).min(1.0)))?;
        done += w;
        if let Some(prev) = runs.last() {
            if prev.f.len() != r.f.len() {
                return Err("the grids gave different frequency points".into());
            }
            let (a, b) = moved(prev, &r);
            d11 = a;
            d21 = b;
        }
        let next_cells = (r.cells as f64 * 2.9) as usize;
        let cell = r.cell;
        runs.push(r);
        if runs.len() >= 2 && d11 <= tol.s11_db && d21 <= tol.s21_db {
            converged = true;
            if runs.len() >= 3 {
                break;
            }
        }
        if next_cells > tol.max_cells || cell * 0.7 < 0.2 {
            break;
        }
        s.cell = cell * 0.7;
    }
    progress(1.0);
    let n = runs.len();
    let last = runs[n - 1].clone();
    if n < 2 {
        return Ok(Converged {
            best: last,
            runs,
            order: None,
            converged: false,
            d_s11_db: f64::NAN,
            d_s21_db: f64::NAN,
        });
    }
    let (a2, a3) = (&runs[n - 2], &runs[n - 1]);
    let rms = |x: &ViaResult, y: &ViaResult| -> f64 {
        let m = x.f.len();
        let mut sum = 0.0;
        for k in 0..m {
            sum += x.s11[k].add(y.s11[k].scale(-1.0)).abs().powi(2)
                + x.s21[k].add(y.s21[k].scale(-1.0)).abs().powi(2);
        }
        (sum / m.max(1) as f64).sqrt()
    };
    let fitted = if n >= 3 {
        let a1 = &runs[n - 3];
        order([a1.cell, a2.cell, a3.cell], rms(a1, a2), rms(a2, a3))
    } else {
        None
    };
    // Roache's grid convergence index: with an order seen on three grids
    // extrapolate (S(0) = S3 + (S3 - S2) / (r^p - 1)) and take 1.25 times
    // the step to the limit as the error; otherwise keep the finest grid
    // and take 3 times its first-order distance to the limit.
    let r = a2.cell / a3.cell;
    let (p, fs, extrapolate) = match fitted {
        Some(p) => (p, 1.25, true),
        None => (1.0, 3.0, false),
    };
    let g = 1.0 / (r.powf(p) - 1.0);
    let mut best = last.clone();
    let ext = |x: Cx, y: Cx| {
        if extrapolate {
            y.add(y.add(x.scale(-1.0)).scale(g))
        } else {
            y
        }
    };
    best.err11 = Vec::with_capacity(best.f.len());
    best.err21 = Vec::with_capacity(best.f.len());
    let mut power = 0.0f64;
    for k in 0..best.f.len() {
        let s11 = ext(a2.s11[k], a3.s11[k]);
        let s21 = ext(a2.s21[k], a3.s21[k]);
        let e11 = fs * g * a3.s11[k].add(a2.s11[k].scale(-1.0)).abs();
        let e21 = fs * g * a3.s21[k].add(a2.s21[k].scale(-1.0)).abs();
        best.err11.push(e11);
        best.err21.push(e21);
        power = power.max(s11.abs().powi(2) + s21.abs().powi(2));
        best.s11[k] = s11;
        best.s21[k] = s21;
    }
    if power > 1.0 {
        let sc = 1.0 / power.sqrt();
        for k in 0..best.f.len() {
            best.s11[k] = best.s11[k].scale(sc);
            best.s21[k] = best.s21[k].scale(sc);
        }
    }
    // The via's impedance goes to the same limit as the S-parameters.
    if let (true, Some(z2), Some(z3)) = (extrapolate, a2.z_via, a3.z_via) {
        best.z_via = Some(z3 + (z3 - z2) * g);
    }
    best.notes.retain(|n| !n.starts_with("the grid gave up to"));
    best.notes.push(format!(
        "accurate solve: {} grids down to {:.2} mil, {}{}",
        n,
        a3.cell,
        match fitted {
            Some(p) => format!("extrapolated to zero cell size (order {p:.1})"),
            None => "finest grid kept (changes not yet shrinking steadily)".into(),
        },
        if converged {
            ""
        } else {
            "; not converged within the limits"
        }
    ));
    Ok(Converged {
        runs,
        best,
        order: fitted,
        converged,
        d_s11_db: d11,
        d_s21_db: d21,
    })
}

/// A dB value and its range from an uncertainty in the linear magnitude.
pub fn db_range(s: Cx, err: f64) -> (f64, f64, f64) {
    let m = s.abs();
    let db = |x: f64| 20.0 * x.max(1e-9).log10();
    (db(m), db((m - err).max(m * 1e-3)), db(m + err))
}

/// How well an S-parameter set behaves physically.
#[derive(Clone, Debug)]
pub struct Quality {
    /// Largest |S11|^2 + |S21|^2 (a passive two-port stays at or below 1).
    pub max_power: f64,
    /// Share of the impulse response's energy before t = 0 (a causal
    /// network has none; a few percent comes from the band limit).
    pub noncausal: f64,
}

impl Quality {
    pub fn passive(&self) -> bool {
        self.max_power <= 1.001
    }

    pub fn causal(&self) -> bool {
        self.noncausal <= 0.02
    }

    pub fn summary(&self) -> String {
        format!(
            "passivity: max |S11|^2+|S21|^2 = {:.4} ({}); causality: {:.2} % of the impulse response before t = 0 ({})",
            self.max_power,
            if self.passive() { "passive" } else { "NOT passive" },
            self.noncausal * 100.0,
            if self.causal() { "causal" } else { "NOT causal" }
        )
    }
}

/// Energy of a band-limited response well before t = 0: the response on a
/// uniform grid from DC (extrapolated) to fmax, windowed, transformed to
/// time over twice the record (so a causal response's tail and its
/// non-causal part are apart).
pub fn noncausal_share(f_ghz: &[f64], s: &[Cx]) -> f64 {
    let n = f_ghz.len();
    if n < 8 {
        return 0.0;
    }
    let fmax = f_ghz[n - 1];
    let m = 4 * n;
    // Uniform samples k * fmax / n, k = 0..n, by linear interpolation.
    let at = |f: f64| -> Cx {
        if f <= f_ghz[0] {
            // Towards DC the response turns real.
            let t = (f / f_ghz[0]).clamp(0.0, 1.0);
            let s0 = Cx::new(s[0].re, 0.0);
            return s0.add(s[0].add(s0.scale(-1.0)).scale(t));
        }
        let i = f_ghz.partition_point(|&x| x < f).min(n - 1).max(1);
        let (fa, fb) = (f_ghz[i - 1], f_ghz[i]);
        let t = ((f - fa) / (fb - fa).max(1e-12)).clamp(0.0, 1.0);
        s[i - 1].add(s[i].add(s[i - 1].scale(-1.0)).scale(t))
    };
    let samples: Vec<Cx> = (0..=n)
        .map(|k| {
            let f = fmax * k as f64 / n as f64;
            // Half-Hann taper to zero at fmax.
            let w = 0.5 * (1.0 + (std::f64::consts::PI * k as f64 / n as f64).cos());
            at(f).scale(w)
        })
        .collect();
    // h(t_j) = Re sum_k c_k S_k e^{j 2 pi k j / m}, Hermitian spectrum.
    let mut before = 0.0;
    let mut all = 0.0;
    for j in 0..m {
        let mut v = samples[0].re;
        for (k, sk) in samples.iter().enumerate().skip(1) {
            let ph = std::f64::consts::TAU * (k * j) as f64 / m as f64;
            v += 2.0 * (sk.re * ph.cos() - sk.im * ph.sin());
        }
        let e = v * v;
        all += e;
        // The last quarter of the record is t < 0; the band limit smears
        // a response by about 1/fmax each way, so only what is more than
        // 4/fmax early counts.
        let early = (m - j) as f64 * n as f64 / (m as f64 * fmax);
        if j >= m * 3 / 4 && early >= 4.0 / fmax {
            before += e;
        }
    }
    if all <= 0.0 {
        0.0
    } else {
        before / all
    }
}

/// Passivity and causality of a two-port's S11 and S21.
pub fn quality(r: &ViaResult) -> Quality {
    let max_power = r
        .s11
        .iter()
        .zip(&r.s21)
        .map(|(a, b)| a.abs().powi(2) + b.abs().powi(2))
        .fold(0.0, f64::max);
    let noncausal = noncausal_share(&r.f, &r.s21).max(noncausal_share(&r.f, &r.s11));
    Quality {
        max_power,
        noncausal,
    }
}

/// Grid sizes and update coefficients for the field updates.
struct Kernel<'a> {
    nx: usize,
    ny: usize,
    nz: usize,
    sx: usize,
    sy: usize,
    ch: f32,
    cax: &'a [f32],
    cbx: &'a [f32],
    cay: &'a [f32],
    cby: &'a [f32],
    caz: &'a [f32],
    cbz: &'a [f32],
    ipx: &'a [f32],
    ipy: &'a [f32],
    ipz: &'a [f32],
    idx: &'a [f32],
    idy: &'a [f32],
    idz: &'a [f32],
    /// CPML b and c per axis, at nodes (E) and half nodes (H).
    be: [&'a [f32]; 3],
    ce: [&'a [f32]; 3],
    bh: [&'a [f32]; 3],
    chh: [&'a [f32]; 3],
    /// Indices along each axis that lie in the PML.
    pml_e: [Vec<usize>; 3],
    pml_h: [Vec<usize>; 3],
}

/// Runs `f(i0, i1, parts)` on chunks of i-planes in parallel, `parts`
/// holding the chunk of each array in `arrays`.
fn par_chunks<F>(arrays: Vec<&mut [f32]>, sx: usize, chunk: usize, f: F)
where
    F: Fn(usize, Vec<&mut [f32]>) + Sync,
{
    let mut per: Vec<Vec<&mut [f32]>> = Vec::new();
    for arr in arrays {
        for (ci, part) in arr.chunks_mut(sx * chunk).enumerate() {
            if per.len() <= ci {
                per.push(Vec::new());
            }
            per[ci].push(part);
        }
    }
    let f = &f;
    std::thread::scope(|s| {
        for (ci, parts) in per.into_iter().enumerate() {
            s.spawn(move || f(ci * chunk, parts));
        }
    });
}

/// H from the curl of E (Faraday), with CPML.
fn update_h(
    k: &Kernel,
    hx: &mut [f32],
    hy: &mut [f32],
    hz: &mut [f32],
    ph: &mut [Vec<f32>],
    ex: &[f32],
    ey: &[f32],
    ez: &[f32],
    chunk: usize,
) {
    let (nx, ny, nz, sx, sy, ch) = (k.nx, k.ny, k.nz, k.sx, k.sy, k.ch);
    let mut arrays: Vec<&mut [f32]> = vec![hx, hy, hz];
    for p in ph.iter_mut() {
        arrays.push(p);
    }
    par_chunks(arrays, sx, chunk, |i0, mut p| {
        let i1 = (i0 + chunk).min(nx + 1);
        let (hx, rest) = p.split_at_mut(1);
        let (hy, rest) = rest.split_at_mut(1);
        let (hz, ps) = rest.split_at_mut(1);
        let (hx, hy, hz) = (&mut *hx[0], &mut *hy[0], &mut *hz[0]);
        for i in i0..i1 {
            let li = (i - i0) * sx;
            for j in 0..=ny {
                let c0 = i * sx + j * sy;
                let l0 = li + j * sy;
                // Hx (i, j+½, k+½)
                if i > 0 && i < nx && j < ny {
                    let h = &mut hx[l0..l0 + nz];
                    let (ez0, ez1) = (&ez[c0..c0 + nz], &ez[c0 + sy..c0 + sy + nz]);
                    let (ey0, ey1) = (&ey[c0..c0 + nz], &ey[c0 + 1..c0 + 1 + nz]);
                    let iy = k.ipy[j];
                    let ipz = &k.ipz[..nz];
                    for q in 0..nz {
                        h[q] -= ch * ((ez1[q] - ez0[q]) * iy - (ey1[q] - ey0[q]) * ipz[q]);
                    }
                }
                // Hy (i+½, j, k+½)
                if i < nx && j > 0 && j < ny {
                    let h = &mut hy[l0..l0 + nz];
                    let (ex0, ex1) = (&ex[c0..c0 + nz], &ex[c0 + 1..c0 + 1 + nz]);
                    let (ez0, ez1) = (&ez[c0..c0 + nz], &ez[c0 + sx..c0 + sx + nz]);
                    let ix = k.ipx[i];
                    let ipz = &k.ipz[..nz];
                    for q in 0..nz {
                        h[q] -= ch * ((ex1[q] - ex0[q]) * ipz[q] - (ez1[q] - ez0[q]) * ix);
                    }
                }
                // Hz (i+½, j+½, k), k in 1..nz
                if i < nx && j < ny {
                    let h = &mut hz[l0 + 1..l0 + nz];
                    let (ey0, ey1) = (&ey[c0 + 1..c0 + nz], &ey[c0 + sx + 1..c0 + sx + nz]);
                    let (ex0, ex1) = (&ex[c0 + 1..c0 + nz], &ex[c0 + sy + 1..c0 + sy + nz]);
                    let (ix, iy) = (k.ipx[i], k.ipy[j]);
                    for q in 0..nz - 1 {
                        h[q] -= ch * ((ey1[q] - ey0[q]) * ix - (ex1[q] - ex0[q]) * iy);
                    }
                }
            }
        }
        // CPML: the extra terms where an axis is in the PML.
        // ps: 0 Hx·y, 1 Hx·z, 2 Hy·z, 3 Hy·x, 4 Hz·x, 5 Hz·y.
        let (b, c) = (&k.bh, &k.chh);
        let (px, py, pz) = (&k.pml_h[0], &k.pml_h[1], &k.pml_h[2]);
        let chunk_i = |lo: usize, hi: usize| (i0.max(lo))..(i1.min(hi));
        let in_chunk = |i: &&usize| **i >= i0 && **i < i1;
        let mut run = |which: usize,
                       is: &mut dyn Iterator<Item = usize>,
                       js: &[usize],
                       ks: &[usize],
                       f: &dyn Fn(usize, usize, usize) -> (f32, usize, f32)| {
            let mut v: Vec<usize> = Vec::new();
            v.extend(is);
            for &i in &v {
                for &j in js {
                    for &q in ks {
                        let c0 = i * sx + j * sy + q;
                        let l = c0 - i0 * sx;
                        let (d, ax_at, sign) = f(i, j, q);
                        let ax = ax_at >> 32;
                        let at = ax_at & 0xffff_ffff;
                        let val = b[ax][at] * ps[which][l] + c[ax][at] * d;
                        ps[which][l] = val;
                        match which {
                            0 | 1 => hx[l] -= ch * sign * val,
                            2 | 3 => hy[l] -= ch * sign * val,
                            _ => hz[l] -= ch * sign * val,
                        }
                    }
                }
            }
        };
        let all_j: Vec<usize> = (0..ny).collect();
        let inner_j: Vec<usize> = (1..ny).collect();
        let all_k: Vec<usize> = (0..nz).collect();
        let inner_k: Vec<usize> = (1..nz).collect();
        let py_n: Vec<usize> = py.iter().copied().filter(|&j| j < ny).collect();
        let py_in: Vec<usize> = py.iter().copied().filter(|&j| j > 0 && j < ny).collect();
        let pz_n: Vec<usize> = pz.iter().copied().filter(|&q| q < nz).collect();
        let at = |ax: usize, n: usize| (ax << 32) | n;
        run(0, &mut chunk_i(1, nx), &py_n, &all_k, &|i, j, q| {
            let c0 = i * sx + j * sy + q;
            ((ez[c0 + sy] - ez[c0]) * k.ipy[j], at(1, j), 1.0)
        });
        run(1, &mut chunk_i(1, nx), &all_j, &pz_n, &|i, j, q| {
            let c0 = i * sx + j * sy + q;
            ((ey[c0 + 1] - ey[c0]) * k.ipz[q], at(2, q), -1.0)
        });
        run(2, &mut chunk_i(0, nx), &inner_j, &pz_n, &|i, j, q| {
            let c0 = i * sx + j * sy + q;
            ((ex[c0 + 1] - ex[c0]) * k.ipz[q], at(2, q), 1.0)
        });
        run(
            3,
            &mut px.iter().filter(in_chunk).copied().filter(|&i| i < nx),
            &inner_j,
            &all_k,
            &|i, j, q| {
                let c0 = i * sx + j * sy + q;
                ((ez[c0 + sx] - ez[c0]) * k.ipx[i], at(0, i), -1.0)
            },
        );
        run(
            4,
            &mut px.iter().filter(in_chunk).copied().filter(|&i| i < nx),
            &all_j,
            &inner_k,
            &|i, j, q| {
                let c0 = i * sx + j * sy + q;
                ((ey[c0 + sx] - ey[c0]) * k.ipx[i], at(0, i), 1.0)
            },
        );
        run(5, &mut chunk_i(0, nx), &py_n, &inner_k, &|i, j, q| {
            let c0 = i * sx + j * sy + q;
            ((ex[c0 + sy] - ex[c0]) * k.ipy[j], at(1, j), -1.0)
        });
        let _ = &py_in;
    });
}

/// E from the curl of H (Ampère), with CPML.
fn update_e(
    k: &Kernel,
    ex: &mut [f32],
    ey: &mut [f32],
    ez: &mut [f32],
    pe: &mut [Vec<f32>],
    hx: &[f32],
    hy: &[f32],
    hz: &[f32],
    chunk: usize,
) {
    let (nx, ny, nz, sx, sy) = (k.nx, k.ny, k.nz, k.sx, k.sy);
    let mut arrays: Vec<&mut [f32]> = vec![ex, ey, ez];
    for p in pe.iter_mut() {
        arrays.push(p);
    }
    par_chunks(arrays, sx, chunk, |i0, mut p| {
        let i1 = (i0 + chunk).min(nx + 1);
        let (ex, rest) = p.split_at_mut(1);
        let (ey, rest) = rest.split_at_mut(1);
        let (ez, ps) = rest.split_at_mut(1);
        let (ex, ey, ez) = (&mut *ex[0], &mut *ey[0], &mut *ez[0]);
        for i in i0..i1 {
            let li = (i - i0) * sx;
            for j in 0..=ny {
                let c0 = i * sx + j * sy;
                let l0 = li + j * sy;
                // Ex (i+½, j, k), k in 1..nz
                if i < nx && j > 0 && j < ny {
                    let e = &mut ex[l0 + 1..l0 + nz];
                    let (ca, cb) = (&k.cax[c0 + 1..c0 + nz], &k.cbx[c0 + 1..c0 + nz]);
                    let (hz0, hzm) = (&hz[c0 + 1..c0 + nz], &hz[c0 - sy + 1..c0 - sy + nz]);
                    let (hy0, hym) = (&hy[c0 + 1..c0 + nz], &hy[c0..c0 + nz - 1]);
                    let iy = k.idy[j];
                    let idz = &k.idz[1..nz];
                    for q in 0..nz - 1 {
                        e[q] = ca[q] * e[q]
                            + cb[q] * ((hz0[q] - hzm[q]) * iy - (hy0[q] - hym[q]) * idz[q]);
                    }
                }
                // Ey (i, j+½, k), k in 1..nz
                if i > 0 && i < nx && j < ny {
                    let e = &mut ey[l0 + 1..l0 + nz];
                    let (ca, cb) = (&k.cay[c0 + 1..c0 + nz], &k.cby[c0 + 1..c0 + nz]);
                    let (hx0, hxm) = (&hx[c0 + 1..c0 + nz], &hx[c0..c0 + nz - 1]);
                    let (hz0, hzm) = (&hz[c0 + 1..c0 + nz], &hz[c0 - sx + 1..c0 - sx + nz]);
                    let ix = k.idx[i];
                    let idz = &k.idz[1..nz];
                    for q in 0..nz - 1 {
                        e[q] = ca[q] * e[q]
                            + cb[q] * ((hx0[q] - hxm[q]) * idz[q] - (hz0[q] - hzm[q]) * ix);
                    }
                }
                // Ez (i, j, k+½), k in 0..nz
                if i > 0 && i < nx && j > 0 && j < ny {
                    let e = &mut ez[l0..l0 + nz];
                    let (ca, cb) = (&k.caz[c0..c0 + nz], &k.cbz[c0..c0 + nz]);
                    let (hy0, hym) = (&hy[c0..c0 + nz], &hy[c0 - sx..c0 - sx + nz]);
                    let (hx0, hxm) = (&hx[c0..c0 + nz], &hx[c0 - sy..c0 - sy + nz]);
                    let (ix, iy) = (k.idx[i], k.idy[j]);
                    for q in 0..nz {
                        e[q] = ca[q] * e[q]
                            + cb[q] * ((hy0[q] - hym[q]) * ix - (hx0[q] - hxm[q]) * iy);
                    }
                }
            }
        }
        // CPML terms. ps: 0 Ex·y, 1 Ex·z, 2 Ey·z, 3 Ey·x, 4 Ez·x, 5 Ez·y.
        let (b, c) = (&k.be, &k.ce);
        let (px, py, pz) = (&k.pml_e[0], &k.pml_e[1], &k.pml_e[2]);
        let chunk_i = |lo: usize, hi: usize| (i0.max(lo))..(i1.min(hi));
        let in_chunk = |i: &&usize| **i >= i0 && **i < i1;
        let mut run = |which: usize,
                       is: &mut dyn Iterator<Item = usize>,
                       js: &[usize],
                       ks: &[usize],
                       f: &dyn Fn(usize, usize, usize) -> (f32, usize, f32)| {
            let mut v: Vec<usize> = Vec::new();
            v.extend(is);
            for &i in &v {
                for &j in js {
                    for &q in ks {
                        let c0 = i * sx + j * sy + q;
                        let l = c0 - i0 * sx;
                        let (d, ax_at, sign) = f(i, j, q);
                        let ax = ax_at >> 32;
                        let at = ax_at & 0xffff_ffff;
                        let val = b[ax][at] * ps[which][l] + c[ax][at] * d;
                        ps[which][l] = val;
                        match which {
                            0 | 1 => ex[l] += k.cbx[c0] * sign * val,
                            2 | 3 => ey[l] += k.cby[c0] * sign * val,
                            _ => ez[l] += k.cbz[c0] * sign * val,
                        }
                    }
                }
            }
        };
        let all_j: Vec<usize> = (0..ny).collect();
        let inner_j: Vec<usize> = (1..ny).collect();
        let all_k: Vec<usize> = (0..nz).collect();
        let inner_k: Vec<usize> = (1..nz).collect();
        let py_n: Vec<usize> = py.iter().copied().filter(|&j| j < ny).collect();
        let py_in: Vec<usize> = py.iter().copied().filter(|&j| j > 0 && j < ny).collect();
        let pz_in: Vec<usize> = pz.iter().copied().filter(|&q| q > 0 && q < nz).collect();
        let at = |ax: usize, n: usize| (ax << 32) | n;
        run(0, &mut chunk_i(0, nx), &py_in, &inner_k, &|i, j, q| {
            let c0 = i * sx + j * sy + q;
            ((hz[c0] - hz[c0 - sy]) * k.idy[j], at(1, j), 1.0)
        });
        run(1, &mut chunk_i(0, nx), &inner_j, &pz_in, &|i, j, q| {
            let c0 = i * sx + j * sy + q;
            ((hy[c0] - hy[c0 - 1]) * k.idz[q], at(2, q), -1.0)
        });
        run(2, &mut chunk_i(1, nx), &all_j, &pz_in, &|i, j, q| {
            let c0 = i * sx + j * sy + q;
            ((hx[c0] - hx[c0 - 1]) * k.idz[q], at(2, q), 1.0)
        });
        run(
            3,
            &mut px
                .iter()
                .filter(in_chunk)
                .copied()
                .filter(|&i| i > 0 && i < nx),
            &all_j,
            &inner_k,
            &|i, j, q| {
                let c0 = i * sx + j * sy + q;
                ((hz[c0] - hz[c0 - sx]) * k.idx[i], at(0, i), -1.0)
            },
        );
        run(
            4,
            &mut px
                .iter()
                .filter(in_chunk)
                .copied()
                .filter(|&i| i > 0 && i < nx),
            &inner_j,
            &all_k,
            &|i, j, q| {
                let c0 = i * sx + j * sy + q;
                ((hy[c0] - hy[c0 - sx]) * k.idx[i], at(0, i), 1.0)
            },
        );
        run(5, &mut chunk_i(1, nx), &py_in, &all_k, &|i, j, q| {
            let c0 = i * sx + j * sy + q;
            ((hx[c0] - hx[c0 - sy]) * k.idy[j], at(1, j), -1.0)
        });
        let _ = &py_n;
    });
}

fn csqrt(z: Cx) -> Cx {
    let r = z.abs().sqrt();
    let a = z.im.atan2(z.re) / 2.0;
    Cx::new(r * a.cos(), r * a.sin())
}

fn clog(z: Cx) -> Cx {
    Cx::new(z.abs().ln(), z.im.atan2(z.re))
}

/// The board's commonest through via, as (drill, pad, antipad) in mil;
/// the antipad measured from the plane clearances around such vias where
/// the board has pours, else the pad plus 12 mil.
pub fn board_via(board: &crate::Board) -> Option<(f64, f64, f64)> {
    use std::collections::HashMap;
    let g = &board.geometry;
    let key = |v: &crate::Via| {
        (
            (v.hole.mil() * 10.0).round() as i64,
            (v.diameter.mil() * 10.0).round() as i64,
        )
    };
    let mut count: HashMap<(i64, i64), usize> = HashMap::new();
    for v in &g.vias {
        *count.entry(key(v)).or_default() += 1;
    }
    let (&(h, d), _) = count.iter().max_by_key(|(k, n)| (**n, k.0))?;
    let (drill, pad) = (h as f64 / 10.0, d as f64 / 10.0);
    // Clearance holes: a hole in another net's poured copper that holds
    // the via's centre; its nearest edge gives the radius.
    let mut radii: Vec<f64> = Vec::new();
    for v in g.vias.iter().filter(|v| key(v) == (h, d)).take(200) {
        let c = [v.at.x.mil(), v.at.y.mil()];
        for p in g
            .polygons
            .iter()
            .filter(|p| p.net.is_some() && p.net != v.net)
        {
            for hole in &p.holes {
                let pts: Vec<[f64; 2]> = hole.iter().map(|q| [q.x.mil(), q.y.mil()]).collect();
                if pts.len() < 3 || !point_in(&pts, c) {
                    continue;
                }
                let r = pts
                    .iter()
                    .zip(pts.iter().cycle().skip(1))
                    .map(|(a, b)| seg_dist(c, *a, *b))
                    .fold(f64::MAX, f64::min);
                if r > pad / 2.0 && r < pad * 3.0 {
                    radii.push(r);
                }
            }
        }
        if radii.len() > 50 {
            break;
        }
    }
    radii.sort_by(f64::total_cmp);
    let antipad = radii.get(radii.len() / 2).map_or(pad + 12.0, |r| 2.0 * r);
    Some((drill, pad, antipad))
}

pub(crate) fn point_in(v: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut inside = false;
    let mut j = v.len() - 1;
    for i in 0..v.len() {
        let (a, b) = (v[i], v[j]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

pub(crate) fn seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

/// Quarter-wave resonance of a via stub of `len` mil in Er `er`, GHz.
pub fn stub_resonance_ghz(len: f64, er: f64) -> f64 {
    C0 / (4.0 * len * MIL * er.sqrt()) / 1e9
}

/// The fields kept on cut planes for field maps.
struct FieldCapture {
    /// Sweep index of each field frequency, and ω.
    fidx: Vec<usize>,
    omega: Vec<f64>,
    every: usize,
    planes: Vec<CapPlane>,
}

struct CapPlane {
    name: String,
    cut: crate::emfield::Cut,
    /// Grid indices along u and v, and the fixed index.
    iu: Vec<usize>,
    iv: Vec<usize>,
    fixed: usize,
    /// Per node: grid (i, j, k), and whether it is on a horizontal copper
    /// sheet (then H holds the jump across it, the total surface current,
    /// and Ez the field just below).
    nodes: Vec<[usize; 3]>,
    sheet: Vec<bool>,
    /// Per frequency: six components' running transforms per node.
    acc: Vec<Vec<[[f64; 2]; 6]>>,
}

impl FieldCapture {
    #[allow(clippy::too_many_arguments)]
    fn new(
        setup: &ViaSetup,
        freqs: &[f64],
        dt: f64,
        x: &[f64],
        y: &[f64],
        z: &[f64],
        nx: usize,
        ny: usize,
        nz: usize,
        ksheet: &[usize],
        st: &Stack,
        from: usize,
        to: usize,
        via_top: usize,
        via_bot: usize,
        sig: &[[f64; 2]],
        sheet_at: &dyn Fn(usize, usize, usize) -> bool,
    ) -> Option<FieldCapture> {
        use crate::emfield::Cut;
        if setup.fields.is_empty() {
            return None;
        }
        let nf = freqs.len();
        let mut fidx: Vec<usize> = setup
            .fields
            .iter()
            .take(4)
            .map(|&g| {
                (0..nf)
                    .min_by(|&a, &b| {
                        (freqs[a] - g * 1e9)
                            .abs()
                            .total_cmp(&(freqs[b] - g * 1e9).abs())
                    })
                    .unwrap_or(0)
            })
            .collect();
        fidx.dedup();
        let omega: Vec<f64> = fidx
            .iter()
            .map(|&k| std::f64::consts::TAU * freqs[k])
            .collect();
        let fhi = fidx.iter().map(|&k| freqs[k]).fold(0.0, f64::max);
        let every = ((1.0 / (12.0 * fhi * dt)).floor() as usize).max(1);
        let near = |v: &[f64], p: f64| -> usize {
            (0..v.len())
                .min_by(|&a, &b| (v[a] - p).abs().total_cmp(&(v[b] - p).abs()))
                .unwrap_or(0)
        };
        // Leave out the absorbing layers (8 cells each side).
        let pml = 8;
        let ri = (pml + 1..=nx - pml - 1).collect::<Vec<_>>();
        let rj = (pml + 1..=ny - pml - 1).collect::<Vec<_>>();
        // Depth: from a little above the top copper (air) to a little
        // below the bottom, whatever the PML.
        let top_z = -(st.sheet[st.sheet.len() - 1] * 0.15).max(5.0);
        let bot_z = st.sheet[st.sheet.len() - 1] - top_z;
        let rk = (pml + 1..=nz - pml - 1)
            .filter(|&k| z[k] >= top_z && z[k] <= bot_z)
            .collect::<Vec<_>>();
        let lname = |l: usize| {
            let n = &st.names[l];
            if n.eq_ignore_ascii_case(&format!("L{}", l + 1)) {
                n.clone()
            } else {
                format!("L{} {n}", l + 1)
            }
        };
        let mut planes = Vec::new();
        let mut xy = |name: String, k: usize| {
            planes.push((name, Cut::Xy { z: z[k] }, ri.clone(), rj.clone(), k));
        };
        let mut layers = vec![from, to];
        layers.dedup();
        for &l in &layers {
            xy(format!("on {} (trace layer)", lname(l)), ksheet[l]);
        }
        // Mid-way through each dielectric the barrel crosses: where the
        // via launches waves between the planes.
        let gaps: Vec<usize> = (via_top..via_bot).collect();
        let step = gaps.len().div_ceil(8).max(1);
        for &l in gaps.iter().step_by(step) {
            let zm = (st.sheet[l] + st.sheet[l + 1]) / 2.0;
            let k = near(z, zm);
            if k != ksheet[l] && k != ksheet[l + 1] {
                xy(format!("between {} and {}", lname(l), lname(l + 1)), k);
            }
        }
        let yv = sig[0][1];
        let jv = near(y, yv);
        planes.push((
            format!("side view along the traces, y = {yv:.1} mil"),
            Cut::Xz { y: y[jv] },
            ri.clone(),
            rk.clone(),
            jv,
        ));
        let iv = near(x, 0.0);
        planes.push((
            "side view across, through the via".into(),
            Cut::Yz { x: x[iv] },
            rj.clone(),
            rk.clone(),
            iv,
        ));
        let planes = planes
            .into_iter()
            .map(|(name, cut, iu, iv, fixed)| {
                let mut nodes = Vec::with_capacity(iu.len() * iv.len());
                for &b in &iv {
                    for &a in &iu {
                        nodes.push(match cut {
                            Cut::Xy { .. } => [a, b, fixed],
                            Cut::Xz { .. } => [a, fixed, b],
                            Cut::Yz { .. } => [fixed, a, b],
                        });
                    }
                }
                let acc = vec![vec![[[0.0; 2]; 6]; nodes.len()]; omega.len()];
                let sheet = nodes.iter().map(|&[i, j, k]| sheet_at(i, j, k)).collect();
                CapPlane {
                    sheet,
                    name,
                    cut,
                    iu,
                    iv,
                    fixed,
                    nodes,
                    acc,
                }
            })
            .collect();
        Some(FieldCapture {
            fidx,
            omega,
            every,
            planes,
        })
    }

    /// After step `n`: E is at (n + 1) dt, H at (n + ½) dt.
    fn sample(
        &mut self,
        n: usize,
        dt: f64,
        id: impl Fn(usize, usize, usize) -> usize + Sync,
        e: [&[f32]; 3],
        h: [&[f32]; 3],
    ) {
        if !n.is_multiple_of(self.every) {
            return;
        }
        let w = self.every as f64;
        let rot: Vec<([f64; 2], [f64; 2])> = self
            .omega
            .iter()
            .map(|&om| {
                let te = (n as f64 + 1.0) * dt;
                let th = (n as f64 + 0.5) * dt;
                (
                    [(om * te).cos() * w, -(om * te).sin() * w],
                    [(om * th).cos() * w, -(om * th).sin() * w],
                )
            })
            .collect();
        let id = &id;
        let rot = &rot;
        for p in &mut self.planes {
            let nodes = &p.nodes;
            let sheet = &p.sheet;
            let mut accs: Vec<&mut [[[f64; 2]; 6]]> =
                p.acc.iter_mut().map(|a| a.as_mut_slice()).collect();
            // Split the nodes across threads.
            let threads = std::thread::available_parallelism()
                .map_or(1, |n| n.get())
                .min(8);
            let chunk = nodes.len().div_ceil(threads).max(1);
            let mut parts: Vec<Vec<&mut [[[f64; 2]; 6]]>> = (0..nodes.len().div_ceil(chunk))
                .map(|_| Vec::new())
                .collect();
            for a in accs.drain(..) {
                for (q, c) in a.chunks_mut(chunk).enumerate() {
                    parts[q].push(c);
                }
            }
            std::thread::scope(|sc| {
                for (q, mut part) in parts.into_iter().enumerate() {
                    let lo = q * chunk;
                    let nodes = &nodes[lo..((q + 1) * chunk).min(nodes.len())];
                    sc.spawn(move || {
                        for (m, &[i, j, k]) in nodes.iter().enumerate() {
                            let v = node_fields(id, e, h, i, j, k, sheet[lo + m]);
                            for (f, a) in part.iter_mut().enumerate() {
                                let (re, rh) = rot[f];
                                let slot = &mut a[m];
                                for c in 0..6 {
                                    let r = if c < 3 { re } else { rh };
                                    slot[c][0] += v[c] * r[0];
                                    slot[c][1] += v[c] * r[1];
                                }
                            }
                        }
                    });
                }
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish(
        self,
        a1: &[Cx],
        metal: &dyn Fn(usize, usize, usize) -> bool,
        er_at: &dyn Fn(usize) -> f32,
        x: &[f64],
        y: &[f64],
        z: &[f64],
        sig: &[[f64; 2]],
        ret: &[[f64; 2]],
        rd: f64,
        ra: f64,
        names: &[String],
        setup: &ViaSetup,
    ) -> Vec<crate::emfield::FieldMap> {
        use crate::emfield::{Cut, FieldMap, Plane};
        let _ = names;
        let circle = |c: [f64; 2], r: f64| -> Vec<[f64; 2]> {
            (0..=48)
                .map(|k| {
                    let a = std::f64::consts::TAU * k as f64 / 48.0;
                    [c[0] + r * a.cos(), c[1] + r * a.sin()]
                })
                .collect()
        };
        let mut maps = Vec::new();
        for (fi, &k) in self.fidx.iter().enumerate() {
            // Per 1 W incident: the wave a1 has |a1|²/2 = P for peak phasors.
            let a = a1.get(k).copied().unwrap_or(Cx::new(1.0, 0.0));
            let scale = Cx::new(std::f64::consts::SQRT_2, 0.0).div(if a.abs() > 0.0 {
                a
            } else {
                Cx::new(1.0, 0.0)
            });
            let mut planes = Vec::new();
            let mut outlines = Vec::new();
            for p in &self.planes {
                let (u, v): (Vec<f64>, Vec<f64>) = match p.cut {
                    Cut::Xy { .. } => (
                        p.iu.iter().map(|&i| x[i]).collect(),
                        p.iv.iter().map(|&j| y[j]).collect(),
                    ),
                    Cut::Xz { .. } => (
                        p.iu.iter().map(|&i| x[i]).collect(),
                        p.iv.iter().map(|&k| z[k]).collect(),
                    ),
                    Cut::Yz { .. } => (
                        p.iu.iter().map(|&j| y[j]).collect(),
                        p.iv.iter().map(|&k| z[k]).collect(),
                    ),
                };
                let n = p.nodes.len();
                let mut e: [Vec<[f32; 2]>; 3] =
                    [vec![[0.0; 2]; n], vec![[0.0; 2]; n], vec![[0.0; 2]; n]];
                let mut h = e.clone();
                for (m, slot) in p.acc[fi].iter().enumerate() {
                    for c in 0..6 {
                        let v = Cx::new(slot[c][0], slot[c][1]).mul(scale);
                        let q = [v.re as f32, v.im as f32];
                        if c < 3 {
                            e[c][m] = q;
                        } else {
                            h[c - 3][m] = q;
                        }
                    }
                }
                let metal_v: Vec<bool> = p.nodes.iter().map(|&[i, j, k]| metal(i, j, k)).collect();
                let er: Vec<f32> = p.nodes.iter().map(|&[_, _, k]| er_at(k)).collect();
                let mut lines = Vec::new();
                if matches!(p.cut, Cut::Xy { .. }) && setup.from != setup.to {
                    for &c in sig {
                        lines.push(circle(c, ra));
                    }
                    for &c in ret {
                        lines.push(circle(c, rd));
                    }
                }
                let _ = p.fixed;
                planes.push(Plane {
                    name: p.name.clone(),
                    cut: p.cut,
                    u,
                    v,
                    e,
                    h,
                    er,
                    metal: metal_v,
                    over: false,
                });
                outlines.push(lines);
            }
            maps.push(FieldMap {
                f_ghz: setup.fmax_ghz * (k + 1) as f64 / setup.points.max(10) as f64,
                title: format!(
                    "{} L{} to L{}, drill {:.1} mil, antipad {:.1} mil",
                    if sig.len() == 2 { "Pair via" } else { "Via" },
                    setup.from + 1,
                    setup.to + 1,
                    setup.drill,
                    setup.antipad
                ),
                planes,
                outlines,
                reference: None,
            });
        }
        maps
    }
}

/// The six field components averaged onto node (i, j, k).
#[inline]
fn node_fields(
    id: &impl Fn(usize, usize, usize) -> usize,
    e: [&[f32]; 3],
    h: [&[f32]; 3],
    i: usize,
    j: usize,
    k: usize,
    sheet: bool,
) -> [f64; 6] {
    let g = |a: &[f32], q: usize| a[q] as f64;
    if sheet {
        // On copper: H's jump across the sheet (k + ½ less k − ½) is the
        // surface current of both faces; Ez just below.
        return [
            0.0,
            0.0,
            g(e[2], id(i, j, k)),
            0.5 * (g(h[0], id(i, j - 1, k)) + g(h[0], id(i, j, k))
                - g(h[0], id(i, j - 1, k - 1))
                - g(h[0], id(i, j, k - 1))),
            0.5 * (g(h[1], id(i - 1, j, k)) + g(h[1], id(i, j, k))
                - g(h[1], id(i - 1, j, k - 1))
                - g(h[1], id(i, j, k - 1))),
            0.0,
        ];
    }
    [
        0.5 * (g(e[0], id(i - 1, j, k)) + g(e[0], id(i, j, k))),
        0.5 * (g(e[1], id(i, j - 1, k)) + g(e[1], id(i, j, k))),
        0.5 * (g(e[2], id(i, j, k - 1)) + g(e[2], id(i, j, k))),
        0.25 * (g(h[0], id(i, j - 1, k - 1))
            + g(h[0], id(i, j, k - 1))
            + g(h[0], id(i, j - 1, k))
            + g(h[0], id(i, j, k))),
        0.25 * (g(h[1], id(i - 1, j, k - 1))
            + g(h[1], id(i, j, k - 1))
            + g(h[1], id(i - 1, j, k))
            + g(h[1], id(i, j, k))),
        0.25 * (g(h[2], id(i - 1, j - 1, k))
            + g(h[2], id(i, j - 1, k))
            + g(h[2], id(i - 1, j, k))
            + g(h[2], id(i, j, k))),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Length, StackLayer};

    #[test]
    fn delay_is_causal_and_advance_is_not() {
        let f: Vec<f64> = (1..=200).map(|k| k as f64 * 0.1).collect();
        let tau = 1.0; // ns
        let ph = |f: f64, sign: f64| {
            let a = sign * std::f64::consts::TAU * f * tau;
            Cx::new(0.9 * a.cos(), 0.9 * a.sin())
        };
        let delay: Vec<Cx> = f.iter().map(|&x| ph(x, -1.0)).collect();
        let advance: Vec<Cx> = f.iter().map(|&x| ph(x, 1.0)).collect();
        let d = noncausal_share(&f, &delay);
        let a = noncausal_share(&f, &advance);
        assert!(d < 0.01, "delay {d}");
        assert!(a > 0.5, "advance {a}");
    }

    #[test]
    fn order_is_found() {
        let h: [f64; 3] = [2.0, 1.4, 0.98];
        for p in [1.0, 2.0] {
            let e12 = h[0].powf(p) - h[1].powf(p);
            let e23 = h[1].powf(p) - h[2].powf(p);
            assert!((order(h, e12, e23).unwrap() - p).abs() < 1e-6);
        }
        // Not shrinking like a power of the cell.
        assert_eq!(order(h, 100.0, 1.0), None);
        assert_eq!(order(h, 1.0, 1.0), None);
    }

    /// A board of equal cores, Er 3.6, no loss; `kinds` names each copper
    /// layer: 'S' signal, 'G' plane.
    fn board_of(kinds: &str, core_mil: f64) -> Stackup {
        let mut s = Stackup::default();
        for (i, k) in kinds.chars().enumerate() {
            if i > 0 {
                s.layers.push(StackLayer {
                    name: format!("D{i}"),
                    altium_id: None,
                    kind: LayerKind::Dielectric,
                    thickness: Length::from_mil(core_mil),
                    dielectric_constant: Some(3.6),
                    loss_tangent: None,
                    roughness_um: None,
                    material: None,
                    spec_ghz: None,
                    etch_factor: None,
                });
            }
            s.layers.push(StackLayer {
                name: if k == 'G' {
                    format!("GND{i}")
                } else {
                    format!("SIG{i}")
                },
                altium_id: None,
                kind: LayerKind::Copper,
                thickness: Length::from_mil(0.0),
                dielectric_constant: None,
                loss_tangent: None,
                roughness_um: None,
                material: None,
                spec_ghz: None,
                etch_factor: None,
            });
        }
        s
    }

    fn board(n: usize, core_mil: f64) -> Stackup {
        let kinds: String = (0..n).map(|i| if i % 2 == 1 { 'G' } else { 'S' }).collect();
        board_of(&kinds, core_mil)
    }

    fn quick(from: u8, to: u8, fmax: f64) -> ViaSetup {
        let mut v = ViaSetup::new(from, to);
        v.fmax_ghz = fmax;
        v.points = 40;
        v
    }

    #[test]
    fn field_map_carries_one_watt() {
        // A 50 ohm stripline with no via, 1 W in: the wave is 10 V and
        // 0.2 A. The field between trace and plane is near V/h, and the
        // surface current across the trace adds up to I.
        let mut v = quick(1, 1, 20.0);
        v.fields = vec![10.0];
        let r = solve(&board_of("GSG", 5.0), &v).unwrap();
        let m = &r.fields[0];
        let p = m
            .planes
            .iter()
            .find(|p| matches!(p.cut, crate::emfield::Cut::Yz { .. }))
            .unwrap();
        let (nu, nv) = (p.u.len(), p.v.len());
        let a0 = (0..nu)
            .min_by(|&a, &b| p.u[a].abs().total_cmp(&p.u[b].abs()))
            .unwrap();
        let c = |q: [f32; 2]| Cx::new(q[0] as f64, q[1] as f64);
        // Mid-way between the top plane (z 0) and the trace (z 5).
        let bm = (0..nv)
            .min_by(|&a, &b| (p.v[a] - 2.5).abs().total_cmp(&(p.v[b] - 2.5).abs()))
            .unwrap();
        let ez = c(p.e[2][bm * nu + a0]).abs();
        let want = 10.0 / (5.0 * MIL);
        assert!((ez / want - 1.0).abs() < 0.15, "Ez {ez} V/m, V/h {want}");
        // Current: Ampère's law round the trace, along rows mid-way
        // above and below it (the field has died away at the sides).
        let row = |zz: f64| {
            let b = (0..nv)
                .min_by(|&a, &b| (p.v[a] - zz).abs().total_cmp(&(p.v[b] - zz).abs()))
                .unwrap();
            let mut s = Cx::default();
            for a in 0..nu - 1 {
                s = s.add(c(p.h[1][b * nu + a]).scale((p.u[a + 1] - p.u[a]) * MIL));
            }
            s
        };
        let cur = row(2.5).add(row(7.5).scale(-1.0));
        assert!((cur.abs() / 0.2 - 1.0).abs() < 0.15, "I {} A", cur.abs());
        // The pictures encode.
        let svg = m.svg(&crate::emfield::Quantity::ALL, 40.0);
        assert!(svg.contains("data:image/png;base64,"));
        let g = m.gif(0, crate::emfield::Quantity::E, 40.0, 4);
        assert_eq!(&g[..6], b"GIF89a");
        std::fs::write(std::env::temp_dir().join("trace-field-test.svg"), svg).unwrap();
        std::fs::write(std::env::temp_dir().join("trace-field-test.gif"), g).unwrap();
    }

    #[test]
    fn plain_trace_passes_everything() {
        // The same layer twice: no via, the probes and the de-embedding
        // alone. It should be a perfect line.
        let r = solve(&board_of("SGGS", 5.0), &quick(0, 0, 20.0)).unwrap();
        for k in 0..r.f.len() {
            assert!(
                r.s11[k].db() < -35.0,
                "{} GHz S11 {}",
                r.f[k],
                r.s11[k].db()
            );
            assert!(
                r.s21[k].db().abs() < 0.1,
                "{} GHz S21 {}",
                r.f[k],
                r.s21[k].db()
            );
            assert!(
                r.s21[k].deg().abs() < 2.0,
                "{} GHz S21 phase {}",
                r.f[k],
                r.s21[k].deg()
            );
        }
    }

    #[test]
    fn via_is_passive_and_short_at_low_frequency() {
        let r = solve(&board_of("SGGS", 5.0), &quick(0, 3, 20.0)).unwrap();
        for k in 0..r.f.len() {
            let p = r.s11[k].abs().powi(2) + r.s21[k].abs().powi(2);
            assert!(p < 1.05 && p > 0.9, "{} GHz |S|² {p}", r.f[k]);
        }
        // A short through-via is nearly transparent at 1 GHz and its
        // reflection grows with frequency.
        let k1 = r.f.iter().position(|f| *f >= 1.0).unwrap();
        assert!(r.s11[k1].db() < -30.0, "S11 at 1 GHz {}", r.s11[k1].db());
        assert!(r.s11[r.f.len() - 1].db() > r.s11[k1].db() + 10.0);
        assert!((r.stub).abs() < 1e-9);
    }

    #[test]
    fn stub_resonates_and_backdrill_removes_it() {
        // Top to layer 2 with the barrel left down to layer 7: a 60 mil
        // stub. A quarter-wave stub notches |S21|; the planes the stub
        // passes load it, so the notch falls below the bare
        // c / (4 L √Er), but not by half.
        let b = board_of("SGSGGGGS", 12.0);
        let big = |v: &mut ViaSetup| {
            v.drill = 12.0;
            v.pad = 24.0;
            v.antipad = 40.0;
            v.return_dist = 45.0;
            v.cell = 4.0;
        };
        let mut v = quick(0, 2, 30.0);
        big(&mut v);
        let t = std::time::Instant::now();
        let r = solve(&b, &v).unwrap();
        eprintln!(
            "stub: {} cells, {} steps, {:.1} s",
            r.cells,
            r.steps,
            t.elapsed().as_secs_f64()
        );
        assert!((r.stub - 60.0).abs() < 1e-6, "stub {}", r.stub);
        let bare = stub_resonance_ghz(60.0, 3.6);
        let (f, db) = r.notch().expect("a stub notch");
        assert!(
            f < bare && f > 0.5 * bare,
            "notch {f} GHz, bare quarter wave {bare}"
        );
        assert!(db < -6.0, "notch only {db} dB");
        v.backdrill = true;
        let r = solve(&b, &v).unwrap();
        assert!(r.notch().is_none(), "{:?}", r.notch());
        let k = r.f.iter().position(|x| *x >= f).unwrap();
        assert!(
            r.s21[k].db() > -1.5,
            "backdrilled S21 at {f} GHz {}",
            r.s21[k].db()
        );
    }

    #[test]
    fn stack_positions() {
        let s = stack(&board(4, 10.0));
        assert_eq!(s.sheet.len(), 4);
        assert!((s.sheet[3] - 30.0).abs() < 1e-9, "{:?}", s.sheet);
        assert_eq!(s.slabs.len(), 3);
    }

    #[test]
    fn mesh_is_graded() {
        let m = mesh_axis(-100.0, 100.0, -10.0, 10.0, 0.0, 1.0, 8.0, 1.25);
        assert!(m.contains(&0.0));
        assert!(m.windows(2).all(|p| p[1] > p[0]));
        let d: Vec<f64> = m.windows(2).map(|p| p[1] - p[0]).collect();
        assert!(d.iter().all(|&x| x <= 8.0 + 1e-9));
        assert!((m[0] + 100.0).abs() < 1e-9 && (m[m.len() - 1] - 100.0).abs() < 1e-9);
    }
}
