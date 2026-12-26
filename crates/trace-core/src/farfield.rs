//! Far field of a 3D FEM solution: a near-to-far-field transform over a
//! Huygens surface (as HFSS does over its radiation boundary): the
//! radiation walls of the model's box, stepped in a little and less the
//! port openings. The equivalent currents J = n × H and M = -n × E there
//! give the radiation intensity in every direction; with the radiated
//! power and the dielectric loss inside, directivity, gain, realised gain
//! and radiation efficiency, by total and by polarisation (θ, φ, RHCP,
//! LHCP).
//!
//! Phasors are peak values with e^{jωt}; U = k² (|L_φ + η N_θ|² +
//! |L_θ - η N_φ|²) / (32 π² η), N = ∫ J e^{jk r̂·r'} dS, L likewise with M
//! (Balanis, ch. 12).

use crate::fem3d::{FieldGrid, Model, Wall, C3};
use faer::c64;

const C0: f64 = 299_792_458.0;
const ETA0: f64 = 376.730_313_668;

/// A pattern over (θ, φ) and the antenna's figures.
#[derive(Clone, Debug)]
pub struct FarField {
    pub f_ghz: f64,
    /// Angles (degrees), θ outer, φ inner: `u[i * phi.len() + j]`.
    pub theta: Vec<f64>,
    pub phi: Vec<f64>,
    /// Radiation intensity (W/sr) per direction, and E_θ, E_φ (r e^{jkr} E,
    /// volts).
    pub u: Vec<f64>,
    pub e_theta: Vec<c64>,
    pub e_phi: Vec<c64>,
    /// Radiated power from the pattern, and the Poynting flux out through
    /// the Huygens surface (they agree when the surface samples well).
    pub p_rad: f64,
    pub p_flux: f64,
    /// Dielectric loss inside the surface.
    pub p_diel: f64,
    /// |S11| at this frequency (realised gain), if given.
    pub s11: Option<f64>,
    /// Surface points used.
    pub points: usize,
}

impl FarField {
    pub fn n_dirs(&self) -> usize {
        self.u.len()
    }

    /// Power the antenna accepts: radiated plus lost in its dielectric.
    pub fn p_acc(&self) -> f64 {
        self.p_flux + self.p_diel
    }

    /// Radiation efficiency.
    pub fn efficiency(&self) -> f64 {
        if self.p_acc() > 0.0 {
            self.p_flux / self.p_acc()
        } else {
            0.0
        }
    }

    /// Directivity (linear) in direction k.
    pub fn directivity(&self, k: usize) -> f64 {
        4.0 * std::f64::consts::PI * self.u[k] / self.p_rad.max(1e-300)
    }

    /// Gain (IEEE, linear): directivity times radiation efficiency.
    pub fn gain(&self, k: usize) -> f64 {
        self.directivity(k) * self.efficiency()
    }

    /// Realised gain: gain times (1 - |S11|²).
    pub fn realised_gain(&self, k: usize) -> f64 {
        let m = self.s11.map_or(1.0, |s| 1.0 - s * s);
        self.gain(k) * m
    }

    /// The share of the intensity in one polarisation (0 θ, 1 φ, 2 RHCP,
    /// 3 LHCP) in direction k.
    pub fn pol_share(&self, k: usize, pol: usize) -> f64 {
        let (t, p) = (self.e_theta[k], self.e_phi[k]);
        let tot = t.norm_sqr() + p.norm_sqr();
        if tot <= 0.0 {
            return 0.0;
        }
        let j = c64::new(0.0, 1.0);
        let part = match pol {
            0 => t.norm_sqr(),
            1 => p.norm_sqr(),
            // e^{jωt}: RHCP toward r̂ is (θ̂ - j φ̂)/√2.
            2 => ((t + j * p) / 2f64.sqrt()).norm_sqr(),
            _ => ((t - j * p) / 2f64.sqrt()).norm_sqr(),
        };
        part / tot
    }

    /// The direction of the largest intensity.
    pub fn peak(&self) -> usize {
        (0..self.u.len())
            .max_by(|&a, &b| self.u[a].total_cmp(&self.u[b]))
            .unwrap_or(0)
    }

    /// Axial ratio (dB) in direction k.
    pub fn axial_ratio_db(&self, k: usize) -> f64 {
        let r = self.pol_share(k, 2).sqrt();
        let l = self.pol_share(k, 3).sqrt();
        let (a, b) = (r + l, (r - l).abs());
        if b <= 1e-12 {
            return 99.0;
        }
        20.0 * (a / b).log10()
    }

    /// Half-power beamwidth (degrees) in the plane `phi` (and phi + 180)
    /// round its own peak; None when the cut has no half-power edges.
    pub fn beamwidth(&self, phi: f64) -> Option<f64> {
        let n = self.phi.len();
        let j = self.phi.iter().position(|&p| (p - phi).abs() < 1e-6)?;
        let jb = self
            .phi
            .iter()
            .position(|&p| (p - (phi + 180.0) % 360.0).abs() < 1e-6);
        let mut line: Vec<(f64, f64)> = Vec::new();
        if let Some(jb) = jb {
            for (i, t) in self.theta.iter().enumerate().rev() {
                line.push((-t, self.u[i * n + jb]));
            }
        }
        for (i, t) in self.theta.iter().enumerate() {
            line.push((*t, self.u[i * n + j]));
        }
        let (im, um) = line
            .iter()
            .enumerate()
            .max_by(|a, b| a.1 .1.total_cmp(&b.1 .1))
            .map(|(i, p)| (i, p.1))?;
        let lo = (0..im).rev().find(|&i| line[i].1 < um / 2.0)?;
        let hi = (im..line.len()).find(|&i| line[i].1 < um / 2.0)?;
        Some(line[hi].0 - line[lo].0)
    }

    /// One plane's gain (dBi) round 360 degrees: (angle from +z, degrees,
    /// -180..180; negative on the phi + 180 side), for a polar cut.
    pub fn cut(&self, phi: f64) -> Vec<(f64, f64)> {
        let n = self.phi.len();
        let find = |p: f64| {
            self.phi
                .iter()
                .position(|&q| ((q - p).rem_euclid(360.0)).min((p - q).rem_euclid(360.0)) < 1e-6)
        };
        let mut line = Vec::new();
        if let Some(jb) = find(phi + 180.0) {
            for (i, t) in self.theta.iter().enumerate().rev() {
                if *t > 0.0 {
                    line.push((-t, db(self.gain(i * n + jb))));
                }
            }
        }
        if let Some(j) = find(phi) {
            for (i, t) in self.theta.iter().enumerate() {
                line.push((*t, db(self.gain(i * n + j))));
            }
        }
        line
    }

    /// The phi = 0 and phi = 90 planes' gain as two polar plots (SVG):
    /// 0 degrees (+z) up, rings every 10 dB down to 40 dB below the peak.
    pub fn cuts_svg(&self, title: &str) -> String {
        use std::fmt::Write as _;
        let peak = (0..self.u.len())
            .map(|k| db(self.gain(k)))
            .fold(f64::MIN, f64::max);
        let top = (peak / 5.0).ceil() * 5.0;
        let span = 40.0;
        let (w, h, r) = (760.0, 430.0, 160.0);
        let mut s = String::new();
        let _ = write!(
            s,
            "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}' viewBox='0 0 {w} {h}' font-family='Helvetica,Arial,sans-serif' font-size='11'>\n\
             <rect width='100%' height='100%' fill='white'/>\n\
             <text x='{}' y='20' text-anchor='middle' font-size='14'>{} at {:.3} GHz, gain (dBi), peak {:.2} dBi</text>\n",
            w / 2.0,
            xml(title),
            self.f_ghz,
            peak
        );
        for (pi, phi) in [0.0, 90.0].into_iter().enumerate() {
            let (cx, cy) = (190.0 + 380.0 * pi as f64, 230.0);
            let rad = |g: f64| r * ((g - (top - span)) / span).clamp(0.0, 1.0);
            for k in 0..=4 {
                let g = top - 10.0 * k as f64;
                let _ = writeln!(
                    s,
                    "<circle cx='{cx}' cy='{cy}' r='{:.1}' fill='none' stroke='#ccc'/><text x='{:.1}' y='{:.1}' fill='#888' font-size='9'>{g:.0}</text>",
                    rad(g),
                    cx + 3.0,
                    cy - rad(g) - 2.0
                );
            }
            for a in (0..360).step_by(30) {
                let t = (a as f64).to_radians();
                let (x, y) = (cx + r * t.sin(), cy - r * t.cos());
                let lab = if a > 180 { a - 360 } else { a };
                let _ = writeln!(
                    s,
                    "<line x1='{cx}' y1='{cy}' x2='{x:.1}' y2='{y:.1}' stroke='#e4e4e4'/><text x='{:.1}' y='{:.1}' text-anchor='middle' fill='#666'>{lab}°</text>",
                    cx + (r + 14.0) * t.sin(),
                    cy - (r + 14.0) * t.cos() + 4.0
                );
            }
            let pts: Vec<String> = self
                .cut(phi)
                .iter()
                .map(|&(t, g)| {
                    let a = t.to_radians();
                    format!("{:.1},{:.1}", cx + rad(g) * a.sin(), cy - rad(g) * a.cos())
                })
                .collect();
            let _ = writeln!(
                s,
                "<polyline points='{}' fill='none' stroke='#c0392b' stroke-width='2'/>\n\
                 <text x='{cx}' y='{}' text-anchor='middle' font-size='12'>phi = {phi:.0}° plane{}</text>",
                pts.join(" "),
                cy + r + 34.0,
                self.beamwidth(phi)
                    .map(|b| format!(", beamwidth {b:.0}°"))
                    .unwrap_or_default()
            );
        }
        s.push_str("</svg>\n");
        s
    }

    /// The interactive far-field page: the 3D pattern (round `model`'s
    /// geometry when given), two polar cuts, the antenna's figures; gain,
    /// realised gain, directivity and the θ, φ, RHCP and LHCP parts.
    pub fn html(&self, title: &str, model: Option<&crate::fem3d::Model>) -> String {
        let n = self.u.len();
        let series = |f: &dyn Fn(usize) -> f64| -> String {
            let v: Vec<String> = (0..n).map(|k| format!("{:.3}", db(f(k)))).collect();
            format!("[{}]", v.join(","))
        };
        let values = [
            ("Gain (dBi)", series(&|k| self.gain(k))),
            ("Realised gain (dBi)", series(&|k| self.realised_gain(k))),
            ("Directivity (dBi)", series(&|k| self.directivity(k))),
            (
                "Gain, theta part (dBi)",
                series(&|k| self.gain(k) * self.pol_share(k, 0)),
            ),
            (
                "Gain, phi part (dBi)",
                series(&|k| self.gain(k) * self.pol_share(k, 1)),
            ),
            (
                "Realised gain, RHCP (dBic)",
                series(&|k| self.realised_gain(k) * self.pol_share(k, 2)),
            ),
            (
                "Realised gain, LHCP (dBic)",
                series(&|k| self.realised_gain(k) * self.pol_share(k, 3)),
            ),
        ];
        let k = self.peak();
        let np = self.phi.len();
        let mut summary = vec![
            (
                "Peak direction".to_string(),
                format!("theta {} phi {}", self.theta[k / np], self.phi[k % np]),
            ),
            (
                "Directivity".into(),
                format!("{:.2} dBi", db(self.directivity(k))),
            ),
            ("Gain".into(), format!("{:.2} dBi", db(self.gain(k)))),
            (
                "Realised gain".into(),
                format!("{:.2} dBi", db(self.realised_gain(k))),
            ),
            (
                "Radiation efficiency".into(),
                format!("{:.1}%", 100.0 * self.efficiency()),
            ),
            (
                "Axial ratio at the peak".into(),
                format!("{:.1} dB", self.axial_ratio_db(k).min(99.0)),
            ),
        ];
        if let Some(s) = self.s11 {
            summary.push((
                "|S11| here".into(),
                format!("{:.1} dB", 20.0 * s.max(1e-9).log10()),
            ));
        }
        for cut in [0.0, 90.0] {
            summary.push((
                format!("Beamwidth, phi {cut} plane"),
                self.beamwidth(cut)
                    .map_or("-".into(), |b| format!("{b:.0} deg")),
            ));
        }
        let num = |v: &[f64]| {
            v.iter()
                .map(|x| format!("{x}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let data = format!(
            "{{\"f_ghz\":{},\"theta\":[{}],\"phi\":[{}],\"values\":{{{}}},\"summary\":[{}]}}",
            self.f_ghz,
            num(&self.theta),
            num(&self.phi),
            values
                .iter()
                .map(|(k, v)| format!("\"{}\":{}", esc(k), v))
                .collect::<Vec<_>>()
                .join(","),
            summary
                .iter()
                .map(|(a, b)| format!("[\"{}\",\"{}\"]", esc(a), esc(b)))
                .collect::<Vec<_>>()
                .join(",")
        );
        let glb = model.map_or(String::new(), |m| {
            crate::view3d::base64(&crate::view3d::glb(m, title))
        });
        let t = title
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        include_str!("farfield.html")
            .replace("__TITLE__", &t)
            .replace("__DATA__", &data)
            .replace("__GLB__", &glb)
            .replace("__THREE_JS__", crate::view3d::THREE_JS)
    }

    /// HFSS's export layout: Phi[deg],Theta[deg],Gain (dBi), one row per
    /// direction; `kind` 0 gain, 1 realised gain, 2 directivity, 3 RHCP
    /// realised gain, 4 LHCP realised gain.
    pub fn csv(&self, kind: usize) -> String {
        let head = [
            "GainTotal",
            "RealizedGainTotal",
            "DirTotal",
            "RealizedGainRHCP",
            "RealizedGainLHCP",
        ];
        let mut s = format!("Phi[deg],Theta[deg],{}\n", head[kind.min(4)]);
        for (j, ph) in self.phi.iter().enumerate() {
            for (i, th) in self.theta.iter().enumerate() {
                let k = i * self.phi.len() + j;
                let v = match kind {
                    0 => self.gain(k),
                    1 => self.realised_gain(k),
                    2 => self.directivity(k),
                    3 => self.realised_gain(k) * self.pol_share(k, 2),
                    _ => self.realised_gain(k) * self.pol_share(k, 3),
                };
                s += &format!("{ph},{th},{:.5}\n", db(v));
            }
        }
        s
    }

    /// The pattern of a planar array of this element (pattern
    /// multiplication: the element's field times the array factor; the
    /// isolated element, so mutual coupling is left out). Each element's
    /// accepted power scales with its excitation's |w|², so the
    /// efficiency stays the element's.
    pub fn array(&self, a: &ArraySpec) -> FarField {
        let k0 = 2.0 * std::f64::consts::PI * self.f_ghz * 1e9 / C0;
        let w = a.weights(k0);
        let pw: f64 = w.iter().map(|e| e.2.norm_sqr()).sum();
        let n = self.phi.len();
        let mut out = self.clone();
        for (i, th) in self.theta.iter().enumerate() {
            let st = th.to_radians().sin();
            for (j, ph) in self.phi.iter().enumerate() {
                let (u, v) = (st * ph.to_radians().cos(), st * ph.to_radians().sin());
                let af: c64 = w
                    .iter()
                    .map(|&(x, y, c)| c * c64::from_polar(1.0, k0 * (x * u + y * v)))
                    .sum();
                let k = i * n + j;
                out.u[k] = self.u[k] * af.norm_sqr();
                out.e_theta[k] = self.e_theta[k] * af;
                out.e_phi[k] = self.e_phi[k] * af;
            }
        }
        let (dt, dp) = (
            (self.theta[1] - self.theta[0]).to_radians(),
            (360.0 / n as f64).to_radians(),
        );
        let nt = self.theta.len();
        out.p_rad = 0.0;
        for (i, th) in self.theta.iter().enumerate() {
            let wt = if i == 0 || i == nt - 1 { 0.5 } else { 1.0 };
            for j in 0..n {
                out.p_rad += out.u[i * n + j] * th.to_radians().sin() * wt * dt * dp;
            }
        }
        out.p_flux = self.p_flux * pw;
        out.p_diel = self.p_diel * pw;
        out
    }
}

/// Amplitude taper across an array (per axis).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Taper {
    Uniform,
    /// Cosine on a pedestal: 0.5 + 0.5 cos (about -23 dB side lobes).
    Cosine,
    /// Cosine squared on a pedestal of 0.1 (lower lobes, wider beam).
    Cosine2,
}

/// A planar array in the xy plane, centred on the element's origin.
#[derive(Clone, Debug)]
pub struct ArraySpec {
    pub nx: usize,
    pub ny: usize,
    /// Element spacing (m).
    pub dx: f64,
    pub dy: f64,
    /// Main beam toward (θ, φ) degrees, by progressive phase.
    pub steer: (f64, f64),
    pub taper: Taper,
}

/// A coupled array steered after the solve: the ports' own far fields
/// (`fem3d::Solution::embedded`, each with every other port matched, so
/// the coupling is in them) summed with the incident waves `w`. `s` is
/// the S-matrix at that frequency, for the power accepted (Σ|a|² − Σ|b|²)
/// and the realised gain; the radiation efficiency is the elements'
/// own, weighted by |w|².
pub fn combine(each: &[FarField], s: &[c64], w: &[c64]) -> Option<FarField> {
    let first = each.first()?;
    let n = each.len();
    if w.len() != n || s.len() != n * n || each.iter().any(|f| f.u.len() != first.u.len()) {
        return None;
    }
    let mut out = first.clone();
    for k in 0..first.u.len() {
        let (mut t, mut p) = (czero(), czero());
        for (f, a) in each.iter().zip(w) {
            t += *a * f.e_theta[k];
            p += *a * f.e_phi[k];
        }
        out.e_theta[k] = t;
        out.e_phi[k] = p;
        out.u[k] = (t.norm_sqr() + p.norm_sqr()) / (2.0 * ETA0);
    }
    let nt = first.theta.len();
    let np = first.phi.len();
    let (dt, dp) = (
        (first.theta[1.min(nt - 1)] - first.theta[0]).to_radians(),
        (360.0 / np.max(1) as f64).to_radians(),
    );
    out.p_rad = 0.0;
    for (i, th) in first.theta.iter().enumerate() {
        let wt = if i == 0 || i == nt - 1 { 0.5 } else { 1.0 };
        for j in 0..np {
            out.p_rad += out.u[i * np + j] * th.to_radians().sin() * wt * dt * dp;
        }
    }
    // Each port's accepted power per unit incident power is
    // 1 − Σm |Smn|²; their patterns' own p_acc give the unit's watts.
    let units: Vec<f64> = (0..n)
        .filter_map(|j| {
            let kept = 1.0 - (0..n).map(|m| s[m * n + j].norm_sqr()).sum::<f64>();
            (kept > 0.05).then(|| each[j].p_acc() / kept)
        })
        .collect();
    let unit = units.iter().sum::<f64>() / units.len().max(1) as f64;
    let wt: f64 = w.iter().map(|a| a.norm_sqr()).sum();
    let eff = if wt > 0.0 {
        each.iter()
            .zip(w)
            .map(|(f, a)| f.efficiency() * a.norm_sqr())
            .sum::<f64>()
            / wt
    } else {
        0.0
    };
    let mis = array_mismatch(s, w);
    let acc = unit * wt * (1.0 - mis * mis).max(0.0);
    out.p_flux = acc * eff;
    out.p_diel = acc * (1.0 - eff);
    out.s11 = Some(mis);
    Some(out)
}

/// The whole array's reflection when all ports are driven with waves
/// `w`: √(Σ|b|² / Σ|a|²), b = S a. As |S11| for one port: the power
/// accepted is 1 minus its square (realised gain).
pub fn array_mismatch(s: &[c64], w: &[c64]) -> f64 {
    let n = w.len();
    let pa: f64 = w.iter().map(|a| a.norm_sqr()).sum();
    let pb: f64 = (0..n)
        .map(|m| (0..n).map(|j| s[m * n + j] * w[j]).sum::<c64>().norm_sqr())
        .sum();
    if pa > 0.0 {
        (pb / pa).sqrt()
    } else {
        0.0
    }
}

/// Active reflection against scan angle: for each θ0 in `thetas`
/// (degrees, in the plane φ0 of `spec.steer`), the array steered there:
/// (θ0, worst element's |Γ|, rms |Γ|, whole array), all in dB. Scan
/// blindness shows as a worst element near 0 dB.
pub fn scan_reflection(
    s: &[c64],
    spec: &ArraySpec,
    f_ghz: f64,
    thetas: &[f64],
) -> Vec<(f64, f64, f64, f64)> {
    let k0 = 2.0 * std::f64::consts::PI * f_ghz * 1e9 / C0;
    let db = |x: f64| 20.0 * x.max(1e-9).log10();
    thetas
        .iter()
        .map(|&t| {
            let mut sp = spec.clone();
            sp.steer.0 = t;
            let w: Vec<c64> = sp.weights(k0).iter().map(|e| e.2).collect();
            let g = active_reflection(s, &w);
            let worst = g.iter().map(|x| x.norm()).fold(0.0, f64::max);
            let rms = (g.iter().map(|x| x.norm_sqr()).sum::<f64>() / g.len().max(1) as f64).sqrt();
            (t, db(worst), db(rms), db(array_mismatch(s, &w)))
        })
        .collect()
}

/// Each port's active reflection coefficient when all are driven with
/// waves `w`: Γm = Σn Smn wn / wm (S row-major, n x n).
pub fn active_reflection(s: &[c64], w: &[c64]) -> Vec<c64> {
    let n = w.len();
    (0..n)
        .map(|m| {
            let b: c64 = (0..n).map(|j| s[m * n + j] * w[j]).sum();
            if w[m].norm() > 1e-30 {
                b / w[m]
            } else {
                c64::new(0.0, 0.0)
            }
        })
        .collect()
}

impl ArraySpec {
    /// Each element's position (m) and excitation.
    pub fn weights(&self, k0: f64) -> Vec<(f64, f64, c64)> {
        let amp = |i: usize, n: usize| -> f64 {
            if n < 2 {
                return 1.0;
            }
            // -1..1 across the aperture.
            let t = 2.0 * i as f64 / (n - 1) as f64 - 1.0;
            let c = (std::f64::consts::FRAC_PI_2 * t).cos();
            match self.taper {
                Taper::Uniform => 1.0,
                Taper::Cosine => 0.5 + 0.5 * c,
                Taper::Cosine2 => 0.1 + 0.9 * c * c,
            }
        };
        let (st, sp) = (self.steer.0.to_radians(), self.steer.1.to_radians());
        let (u0, v0) = (st.sin() * sp.cos(), st.sin() * sp.sin());
        let mut w = Vec::with_capacity(self.nx * self.ny);
        for ix in 0..self.nx {
            for iy in 0..self.ny {
                let x = (ix as f64 - (self.nx - 1) as f64 / 2.0) * self.dx;
                let y = (iy as f64 - (self.ny - 1) as f64 / 2.0) * self.dy;
                let a = amp(ix, self.nx) * amp(iy, self.ny);
                w.push((x, y, c64::from_polar(a, -k0 * (x * u0 + y * v0))));
            }
        }
        w
    }

    /// Does a grating lobe come into real space (spacing over
    /// λ / (1 + sin θ0) along an axis with more than one element)?
    pub fn grating_lobe(&self, f_ghz: f64) -> bool {
        let lam = C0 / (f_ghz * 1e9);
        let lim = lam / (1.0 + self.steer.0.to_radians().sin().abs());
        (self.nx > 1 && self.dx > lim + 1e-12) || (self.ny > 1 && self.dy > lim + 1e-12)
    }
}

fn xml(t: &str) -> String {
    t.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn db(v: f64) -> f64 {
    10.0 * v.max(1e-30).log10()
}

/// One Huygens point: position, outward normal, area.
struct Pt {
    r: [f64; 3],
    n: [f64; 3],
    da: f64,
}

fn cross(a: C3, b: C3) -> C3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The far field of `g` (one solved excitation of `model`), every `step`
/// degrees in θ (0-180) and φ (0-360).
pub fn compute(
    model: &Model,
    g: &FieldGrid,
    s11: Option<f64>,
    step: f64,
) -> Result<FarField, String> {
    let h = g.h;
    let k0 = 2.0 * std::f64::consts::PI * g.f_ghz * 1e9 / C0;
    // The Huygens box: the model box two grid steps in on every side.
    let inset = 2.0 * h;
    // (Inside a PML: on its inner face.)
    // (Up to a symmetry plane, where the other half's goes on.)
    let off = |w: Wall| match w {
        Wall::Magnetic => 0.0,
        w => inset + w.pml(),
    };
    let lo: [f64; 3] = std::array::from_fn(|a| model.lo[a] + off(model.walls[2 * a]));
    let hi: [f64; 3] = std::array::from_fn(|a| model.hi[a] - off(model.walls[2 * a + 1]));
    if (0..3).any(|a| hi[a] <= lo[a]) {
        return Err("the model box is too small for a Huygens surface".into());
    }
    let mut pts: Vec<Pt> = Vec::new();
    for a in 0..3 {
        for side in 0..2 {
            if !model.walls[2 * a + side].is_open() {
                continue;
            }
            let (u, v) = match a {
                0 => (1, 2),
                1 => (0, 2),
                _ => (0, 1),
            };
            let at = if side == 0 { lo[a] } else { hi[a] };
            let sign = if side == 0 { -1.0 } else { 1.0 };
            let nu = ((hi[u] - lo[u]) / h).ceil().max(1.0) as usize;
            let nv = ((hi[v] - lo[v]) / h).ceil().max(1.0) as usize;
            let (du, dv) = ((hi[u] - lo[u]) / nu as f64, (hi[v] - lo[v]) / nv as f64);
            for i in 0..nu {
                for j in 0..nv {
                    let mut r = [0.0; 3];
                    r[a] = at;
                    r[u] = lo[u] + (i as f64 + 0.5) * du;
                    r[v] = lo[v] + (j as f64 + 0.5) * dv;
                    // Not across a port's opening on this face (its line
                    // carries the feed's power, not radiation).
                    let on_port = model.ports.iter().any(|p| {
                        p.axis == a && (p.high == (side == 1)) && {
                            let (pu, pv) = (r[u], r[v]);
                            pu > p.lo[0] - 2.0 * h
                                && pu < p.hi[0] + 2.0 * h
                                && pv > p.lo[1] - 2.0 * h
                                && pv < p.hi[1] + 2.0 * h
                        }
                    });
                    if on_port {
                        continue;
                    }
                    let mut n = [0.0; 3];
                    n[a] = sign;
                    pts.push(Pt { r, n, da: du * dv });
                }
            }
        }
    }
    if pts.is_empty() {
        return Err("the model has no radiation walls to take the far field over".into());
    }
    // Equivalent currents and the Poynting flux.
    let mut jm: Vec<(C3, C3)> = Vec::with_capacity(pts.len());
    let mut p_flux = 0.0;
    for p in &pts {
        let (e, hh) = g.at(p.r);
        let n: C3 = [
            c64::new(p.n[0], 0.0),
            c64::new(p.n[1], 0.0),
            c64::new(p.n[2], 0.0),
        ];
        let j = cross(n, hh);
        let mut m = cross(n, e);
        for x in m.iter_mut() {
            *x = -*x;
        }
        let s = cross(e, [hh[0].conj(), hh[1].conj(), hh[2].conj()]);
        p_flux += 0.5 * (0..3).map(|a| s[a].re * p.n[a]).sum::<f64>() * p.da;
        jm.push((
            [j[0] * p.da, j[1] * p.da, j[2] * p.da],
            [m[0] * p.da, m[1] * p.da, m[2] * p.da],
        ));
    }
    // Dielectric loss inside the surface: ½ ω ε0 |ε''| |E|² over the grid.
    let w = 2.0 * std::f64::consts::PI * g.f_ghz * 1e9;
    let eps0 = 8.854_187_812_8e-12;
    let mut p_diel = 0.0;
    for iz in 0..g.n[2] {
        for iy in 0..g.n[1] {
            for ix in 0..g.n[0] {
                let r = [
                    g.lo[0] + ix as f64 * h,
                    g.lo[1] + iy as f64 * h,
                    g.lo[2] + iz as f64 * h,
                ];
                if (0..3).any(|a| r[a] < lo[a] || r[a] > hi[a]) {
                    continue;
                }
                let eps = model.eps_at(r);
                if eps.im == 0.0 {
                    continue;
                }
                let k = (iz * g.n[1] + iy) * g.n[0] + ix;
                let e2: f64 = (0..3)
                    .map(|a| (g.e[k][2 * a] as f64).powi(2) + (g.e[k][2 * a + 1] as f64).powi(2))
                    .sum();
                p_diel += 0.5 * w * eps0 * eps.im.abs() * e2 * h * h * h;
            }
        }
    }
    // The half behind a symmetry plane (a perfect magnetic wall): electric
    // currents keep their tangential part and turn the normal one, magnetic
    // currents the other way round.
    for w in 0..6 {
        if model.walls[w] != Wall::Magnetic {
            continue;
        }
        let (a, at) = (
            w / 2,
            if w % 2 == 0 {
                model.lo[w / 2]
            } else {
                model.hi[w / 2]
            },
        );
        for k in 0..pts.len() {
            let (mut r, mut n) = (pts[k].r, pts[k].n);
            r[a] = 2.0 * at - r[a];
            n[a] = -n[a];
            let (mut j, mut m) = jm[k];
            for b in 0..3 {
                if b == a {
                    j[b] = -j[b];
                } else {
                    m[b] = -m[b];
                }
            }
            let da = pts[k].da;
            pts.push(Pt { r, n, da });
            jm.push((j, m));
        }
        p_flux *= 2.0;
        p_diel *= 2.0;
    }
    // Directions.
    let nt = (180.0 / step).round() as usize + 1;
    let np = (360.0 / step).round() as usize;
    let theta: Vec<f64> = (0..nt).map(|i| i as f64 * step).collect();
    let phi: Vec<f64> = (0..np).map(|j| j as f64 * step).collect();
    let dirs: Vec<(usize, usize)> = (0..nt).flat_map(|i| (0..np).map(move |j| (i, j))).collect();
    let threads = std::thread::available_parallelism().map_or(4, |t| t.get());
    let chunk = dirs.len().div_ceil(threads).max(1);
    let mut res = vec![(0.0, czero(), czero()); dirs.len()];
    std::thread::scope(|sc| {
        for (part, out) in dirs.chunks(chunk).zip(res.chunks_mut(chunk)) {
            let (pts, jm, theta, phi) = (&pts, &jm, &theta, &phi);
            sc.spawn(move || {
                for (&(i, j), o) in part.iter().zip(out.iter_mut()) {
                    let (t, f) = (theta[i].to_radians(), phi[j].to_radians());
                    let rh = [t.sin() * f.cos(), t.sin() * f.sin(), t.cos()];
                    let th = [t.cos() * f.cos(), t.cos() * f.sin(), -t.sin()];
                    let ph = [-f.sin(), f.cos(), 0.0];
                    let mut nv = [czero(); 3];
                    let mut lv = [czero(); 3];
                    for (p, (jj, mm)) in pts.iter().zip(jm) {
                        let ph_ = k0 * (rh[0] * p.r[0] + rh[1] * p.r[1] + rh[2] * p.r[2]);
                        let e = c64::new(ph_.cos(), ph_.sin());
                        for a in 0..3 {
                            nv[a] += jj[a] * e;
                            lv[a] += mm[a] * e;
                        }
                    }
                    let dot = |v: &C3, u: &[f64; 3]| v[0] * u[0] + v[1] * u[1] + v[2] * u[2];
                    let (nt_, np_) = (dot(&nv, &th), dot(&nv, &ph));
                    let (lt, lp) = (dot(&lv, &th), dot(&lv, &ph));
                    let a = lp + nt_ * ETA0;
                    let b = lt - np_ * ETA0;
                    let u = k0 * k0 / (32.0 * std::f64::consts::PI.powi(2) * ETA0)
                        * (a.norm_sqr() + b.norm_sqr());
                    // E_θ = -jk/(4π) (L_φ + η N_θ), E_φ = jk/(4π) (L_θ - η N_φ).
                    let jk = c64::new(0.0, k0 / (4.0 * std::f64::consts::PI));
                    *o = (u, -jk * a, jk * b);
                }
            });
        }
    });
    // Radiated power: ∫ U sinθ dθ dφ (trapezoid in θ).
    let (dt, dp) = (step.to_radians(), (360.0 / np as f64).to_radians());
    let mut p_rad = 0.0;
    for (k, &(i, _)) in dirs.iter().enumerate() {
        let wt = if i == 0 || i == nt - 1 { 0.5 } else { 1.0 };
        p_rad += res[k].0 * theta[i].to_radians().sin() * wt * dt * dp;
    }
    Ok(FarField {
        f_ghz: g.f_ghz,
        theta,
        phi,
        u: res.iter().map(|r| r.0).collect(),
        e_theta: res.iter().map(|r| r.1).collect(),
        e_phi: res.iter().map(|r| r.2).collect(),
        p_rad,
        p_flux,
        p_diel,
        s11,
        points: pts.len(),
    })
}

fn czero() -> c64 {
    c64::new(0.0, 0.0)
}

/// Compares a pattern with an HFSS export (Phi[deg],Theta[deg],value in
/// dB): the peaks and the correlation of the two patterns over the
/// directions both have, in dB. Returns lines to print.
pub fn compare_csv(ff: &FarField, text: &str, kind: usize) -> Result<Vec<String>, String> {
    // HFSS names a dB column dB(GainTotal); a bare GainTotal is linear
    // (a 28 GHz patch's 7.66 is 8.84 dBi).
    let head = text.lines().next().unwrap_or("");
    let linear = !head.to_ascii_lowercase().contains("db");
    let mut rows: Vec<(f64, f64, f64)> = Vec::new();
    for l in text.lines().skip(1) {
        let v: Vec<f64> = l
            .split(',')
            .filter_map(|x| x.trim().trim_matches('"').parse().ok())
            .collect();
        if v.len() >= 3 {
            rows.push((v[0], v[1], if linear { db(v[2]) } else { v[2] }));
        }
    }
    if rows.is_empty() {
        return Err("no Phi, Theta, value rows in the reference".into());
    }
    let mine = |phi: f64, th: f64| -> Option<f64> {
        let ph = phi.rem_euclid(360.0);
        let i = ff.theta.iter().position(|&t| (t - th).abs() < 1e-6)?;
        let j = ff.phi.iter().position(|&p| (p - ph).abs() < 1e-6)?;
        let k = i * ff.phi.len() + j;
        Some(db(match kind {
            0 => ff.gain(k),
            1 => ff.realised_gain(k),
            2 => ff.directivity(k),
            3 => ff.realised_gain(k) * ff.pol_share(k, 2),
            _ => ff.realised_gain(k) * ff.pol_share(k, 3),
        }))
    };
    let pairs: Vec<(f64, f64, f64, f64)> = rows
        .iter()
        .filter_map(|&(p, t, v)| mine(p, t).map(|m| (p, t, v, m)))
        .collect();
    if pairs.is_empty() {
        return Err("no reference direction falls on this pattern's grid (use step=1 or 2)".into());
    }
    let r_peak =
        pairs.iter().cloned().fold(
            (0.0, 0.0, f64::MIN, 0.0),
            |a, b| if b.2 > a.2 { b } else { a },
        );
    let m_peak =
        pairs.iter().cloned().fold(
            (0.0, 0.0, 0.0, f64::MIN),
            |a, b| if b.3 > a.3 { b } else { a },
        );
    // Over the directions within 20 dB of the reference's peak.
    let near: Vec<&(f64, f64, f64, f64)> = pairs.iter().filter(|p| p.2 > r_peak.2 - 20.0).collect();
    let n = near.len() as f64;
    let rms = (near.iter().map(|p| (p.2 - p.3).powi(2)).sum::<f64>() / n).sqrt();
    let (ma, mb) = (
        near.iter().map(|p| p.2).sum::<f64>() / n,
        near.iter().map(|p| p.3).sum::<f64>() / n,
    );
    let cov: f64 = near.iter().map(|p| (p.2 - ma) * (p.3 - mb)).sum();
    let va: f64 = near.iter().map(|p| (p.2 - ma).powi(2)).sum();
    let vb: f64 = near.iter().map(|p| (p.3 - mb).powi(2)).sum();
    let corr = cov / (va * vb).sqrt().max(1e-300);
    Ok(vec![
        format!(
            "peak: reference {:.2} dB at theta {} phi {}; Trace {:.2} dB at theta {} phi {}",
            r_peak.2, r_peak.1, r_peak.0, m_peak.3, m_peak.1, m_peak.0
        ),
        format!(
            "pattern within 20 dB of the peak ({} directions): rms difference {:.2} dB, correlation {:.3}",
            near.len(),
            rms,
            corr
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fem3d::{Model, Wall};

    /// An isotropic element, 1 W, on a 1-degree grid at 3 GHz.
    fn isotropic() -> FarField {
        let theta: Vec<f64> = (0..=180).map(|i| i as f64).collect();
        let phi: Vec<f64> = (0..360).map(|j| j as f64).collect();
        let n = theta.len() * phi.len();
        FarField {
            f_ghz: 3.0,
            theta,
            phi,
            u: vec![1.0 / (4.0 * std::f64::consts::PI); n],
            e_theta: vec![c64::new(1.0, 0.0); n],
            e_phi: vec![czero(); n],
            p_rad: 1.0,
            p_flux: 1.0,
            p_diel: 0.0,
            s11: None,
            points: 0,
        }
    }

    #[test]
    fn coupled_array_combines_the_embedded_patterns() {
        // Two isotropic elements at one spot, E consistent with U.
        let mut e = isotropic();
        let amp = (2.0 * ETA0 / (4.0 * std::f64::consts::PI)).sqrt();
        e.e_theta.iter_mut().for_each(|x| *x = c64::new(amp, 0.0));
        let each = [e.clone(), e.clone()];
        let one = |x: f64| c64::new(x, 0.0);
        let z = one(0.0);
        // Matched and uncoupled: in phase, 4x the intensity, 2 W in,
        // directivity unchanged; out of phase, nothing radiates.
        let s = [z, z, z, z];
        let a = combine(&each, &s, &[one(1.0), one(1.0)]).unwrap();
        assert!((a.u[0] - 4.0 * e.u[0]).abs() < 1e-9 * e.u[0]);
        assert!((a.p_acc() - 2.0).abs() < 1e-9 && a.s11 == Some(0.0));
        assert!((a.directivity(0) - e.directivity(0)).abs() < 1e-3);
        let b = combine(&each, &s, &[one(1.0), one(-1.0)]).unwrap();
        assert!(b.u.iter().all(|&u| u < 1e-20));
        // Coupled by S21 = 0.5: in phase the array reflects half its
        // wave, out of phase too (sign flips); 3/4 of the power goes in.
        let s = [z, one(0.5), one(0.5), z];
        let w = [one(1.0), one(1.0)];
        assert!((array_mismatch(&s, &w) - 0.5).abs() < 1e-12);
        let c = combine(&each, &s, &w).unwrap();
        // Each element alone accepts 1 W of 0.75 W per unit: unit 4/3 W.
        assert!(
            (c.p_acc() - 2.0 * 4.0 / 3.0 * 0.75).abs() < 1e-9,
            "{}",
            c.p_acc()
        );
        assert!((c.realised_gain(0) - c.gain(0) * 0.75).abs() < 1e-9);
        // The scan: 2 x 1 half a wavelength apart, coupled -6 dB. At
        // broadside the active |Γ| is 0.5; steered to 90 degrees the
        // phase is π: still 0.5, and none of it is past 0 dB.
        let spec = ArraySpec {
            nx: 2,
            ny: 1,
            dx: C0 / 3e9 / 2.0,
            dy: 0.0,
            steer: (0.0, 0.0),
            taper: Taper::Uniform,
        };
        let sc = scan_reflection(&s, &spec, 3.0, &[0.0, 30.0, 90.0]);
        assert_eq!(sc.len(), 3);
        for (_, worst, rms, all) in &sc {
            assert!((worst - 20.0 * 0.5f64.log10()).abs() < 1e-6, "{sc:?}");
            assert!(rms <= worst && all <= &(worst + 1e-9));
        }
        assert!(combine(&each, &s, &[one(1.0)]).is_none());
    }

    #[test]
    fn polar_cuts() {
        let ff = isotropic();
        let c = ff.cut(90.0);
        // Both halves of the plane: -180 .. 180, the 0 dBi of a lossless
        // isotropic radiator all round.
        assert_eq!(c.len(), 361);
        assert_eq!(c[0].0, -180.0);
        assert_eq!(c[360].0, 180.0);
        assert!(c.iter().all(|&(_, g)| g.abs() < 1e-9), "{:?}", &c[..3]);
        let svg = ff.cuts_svg("iso <test>");
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>\n"));
        assert_eq!(svg.matches("<polyline").count(), 2);
        assert!(svg.contains("iso &lt;test&gt;"));
        assert!(!svg.contains("NaN"));
    }

    #[test]
    fn array_factor_matches_theory() {
        let lam = C0 / 3e9;
        let el = isotropic();
        // Broadside, N isotropic elements λ/2 apart: directivity N.
        let mut a = ArraySpec {
            nx: 4,
            ny: 1,
            dx: lam / 2.0,
            dy: lam / 2.0,
            steer: (0.0, 0.0),
            taper: Taper::Uniform,
        };
        let ff = el.array(&a);
        let d = ff.directivity(ff.peak());
        assert!((d - 4.0).abs() < 0.05, "4-element directivity {d}");
        assert!((ff.efficiency() - 1.0).abs() < 1e-9);
        // 4 x 4 isotropic (radiating both ways): between N = 16 and the
        // two-sided aperture's 2π A / λ² = 25.
        a.ny = 4;
        let ff = el.array(&a);
        let d = ff.directivity(ff.peak());
        assert!(d > 18.0 && d < 25.0, "16-element directivity {d}");
        // Steered to theta 30 in the phi = 0 plane: the peak follows.
        a.steer = (30.0, 0.0);
        let ff = el.array(&a);
        // (Isotropic elements beam the same way out of the back too: θ
        // 30 and its mirror 150 are both the peak.)
        let n = ff.phi.len();
        let top = ff.u[ff.peak()];
        assert!(
            ff.u[30 * n] > 0.999 * top,
            "theta 30: {} of {top}",
            ff.u[30 * n]
        );
        assert!(ff.u[n] < 0.5 * top && ff.u[30 * n + 90] < 0.5 * top);
        assert!(!a.grating_lobe(3.0));
        a.dx = lam;
        assert!(a.grating_lobe(3.0));
        // A cosine taper lowers the side lobes of a broadside 8 x 1.
        let side = |t: Taper| {
            let ff = el.array(&ArraySpec {
                nx: 8,
                ny: 1,
                dx: lam / 2.0,
                dy: lam / 2.0,
                steer: (0.0, 0.0),
                taper: t,
            });
            // phi = 0 cut beyond the main lobe (first null at 14.5 deg).
            let peak = ff.u[0];
            (20..=90).map(|i| ff.u[i * n]).fold(0.0f64, f64::max) / peak
        };
        let (su, sc) = (side(Taper::Uniform), side(Taper::Cosine));
        assert!(db(su) > -14.0 && db(su) < -12.0, "uniform {}", db(su));
        assert!(db(sc) < db(su) - 6.0, "cosine {}", db(sc));
    }

    /// A small z-directed electric dipole at the box's centre, its exact
    /// fields sampled on a grid: directivity 1.5 (1.76 dBi), the radiated
    /// power the flux says, nothing lost.
    #[test]
    fn hertzian_dipole() {
        let f = 3.0;
        let k = 2.0 * std::f64::consts::PI * f * 1e9 / C0;
        let lam = C0 / (f * 1e9);
        let side = 1.2 * lam;
        let h = lam / 40.0;
        let n = (side / h).round() as usize + 1;
        let lo = [-side / 2.0; 3];
        let model = Model {
            spec_ghz: None,
            lo,
            hi: [side / 2.0; 3],
            walls: [Wall::Radiation; 6],
            er: 1.0,
            solids: Vec::new(),
            sheets: Vec::new(),
            ports: Vec::new(),
            copper: None,
            lumped: Vec::new(),
        };
        let il = 1e-3; // I dl, A m
        let w = 2.0 * std::f64::consts::PI * f * 1e9;
        let eps0 = 8.854_187_812_8e-12;
        let j = c64::new(0.0, 1.0);
        let mut e = Vec::with_capacity(n * n * n);
        let mut hf = Vec::with_capacity(n * n * n);
        for iz in 0..n {
            for iy in 0..n {
                for ix in 0..n {
                    let p = [
                        lo[0] + ix as f64 * h,
                        lo[1] + iy as f64 * h,
                        lo[2] + iz as f64 * h,
                    ];
                    let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2])
                        .sqrt()
                        .max(h / 2.0);
                    let rh = [p[0] / r, p[1] / r, p[2] / r];
                    let ct = rh[2];
                    let ph = (-j * k * r).exp();
                    // Exact dipole fields (Balanis 4.2): spherical parts.
                    let er_ = ETA0 * il * ct / (2.0 * std::f64::consts::PI * r * r)
                        * (1.0 + 1.0 / (j * k * r))
                        * ph;
                    let st = (1.0 - ct * ct).max(0.0).sqrt();
                    let et = j * ETA0 * k * il * st / (4.0 * std::f64::consts::PI * r)
                        * (1.0 + 1.0 / (j * k * r) - 1.0 / (k * k * r * r))
                        * ph;
                    let hp = j * k * il * st / (4.0 * std::f64::consts::PI * r)
                        * (1.0 + 1.0 / (j * k * r))
                        * ph;
                    // θ̂ and φ̂ in Cartesian.
                    let rho = (p[0] * p[0] + p[1] * p[1]).sqrt();
                    let (cf, sf) = if rho > 0.0 {
                        (p[0] / rho, p[1] / rho)
                    } else {
                        (1.0, 0.0)
                    };
                    let th = [ct * cf, ct * sf, -st];
                    let phv = [-sf, cf, 0.0];
                    let mut ev = [0f32; 6];
                    let mut hv = [0f32; 6];
                    for a in 0..3 {
                        let x = er_ * rh[a] + et * th[a];
                        let y = hp * phv[a];
                        ev[2 * a] = x.re as f32;
                        ev[2 * a + 1] = x.im as f32;
                        hv[2 * a] = y.re as f32;
                        hv[2 * a + 1] = y.im as f32;
                    }
                    e.push(ev);
                    hf.push(hv);
                }
            }
        }
        let _ = (w, eps0);
        let g = FieldGrid {
            f_ghz: f,
            port: "dipole".into(),
            lo,
            h,
            n: [n; 3],
            e,
            hf,
            sheets: Vec::new(),
            watts: 0.0,
        };
        let ff = compute(&model, &g, None, 3.0).unwrap();
        let d = ff.directivity(ff.peak());
        assert!((d - 1.5).abs() < 0.05, "directivity {d}");
        // Radiated power of a short dipole: η (k I dl)² / (12 π).
        let want = ETA0 * (k * il).powi(2) / (12.0 * std::f64::consts::PI);
        assert!(
            (ff.p_rad / want - 1.0).abs() < 0.05,
            "p_rad {} want {want}",
            ff.p_rad
        );
        assert!(
            (ff.p_flux / want - 1.0).abs() < 0.05,
            "p_flux {} want {want}",
            ff.p_flux
        );
        // Linear along θ: all θ-polarised, axial ratio large.
        let pk = ff.peak();
        assert!(ff.pol_share(pk, 0) > 0.99);
        assert!(ff.axial_ratio_db(pk) > 30.0);
        assert!((db(ff.gain(pk)) - 1.76).abs() < 0.2);
        // Only x > 0, the rest behind a magnetic wall: the same pattern.
        let m = n / 2;
        let mut half = model.clone();
        half.lo[0] = 0.0;
        half.walls[0] = Wall::Magnetic;
        let right = |v: &[[f32; 6]]| -> Vec<[f32; 6]> {
            let on = |i: &usize| i % n >= m;
            (0..v.len()).filter(on).map(|i| v[i]).collect()
        };
        let g2 = FieldGrid {
            lo: half.lo,
            n: [n - m, n, n],
            e: right(&g.e),
            hf: right(&g.hf),
            ..g
        };
        let f2 = compute(&half, &g2, None, 3.0).unwrap();
        for (a, b) in ff.u.iter().zip(&f2.u) {
            assert!((a - b).abs() < 0.02 * ff.u[pk], "{a} {b}");
        }
        assert!((f2.p_flux / ff.p_flux - 1.0).abs() < 0.01);
    }
}
