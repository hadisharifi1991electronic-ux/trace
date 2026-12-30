//! Waveguide band-pass filters: half-wave cavities in a rectangular guide
//! between inductive irises, by mode matching (the fields' own modes on
//! both sides of every step, so thick irises are no harder than thin ones).

use crate::filter::Band;
use crate::filter_copper::{cost, descend, size};
use crate::filter_line::solve;
use faer::c64;
use std::f64::consts::PI;

const C0: f64 = 299_792_458.0;
/// Modes in the guide, and how many of them reach from iris to iris.
const M: usize = 30;
const P: usize = 4;

fn c(re: f64, im: f64) -> c64 {
    c64::new(re, im)
}

/// A square matrix of `P` modes.
type Mat = [[c64; P]; P];

fn mul(a: &Mat, b: &Mat) -> Mat {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| (0..P).map(|k| a[i][k] * b[k][j]).fold(c(0.0, 0.0), add))
    })
}

fn add(a: c64, b: c64) -> c64 {
    a + b
}

fn sum(a: &Mat, b: &Mat) -> Mat {
    std::array::from_fn(|i| std::array::from_fn(|j| a[i][j] + b[i][j]))
}

/// (1 - a b)^-1 m.
fn bounce(a: &Mat, b: &Mat, m: &Mat) -> Mat {
    let ab = mul(a, b);
    let mut out = *m;
    for j in 0..P {
        let mut l: Vec<c64> = (0..P * P)
            .map(|q| c(if q / P == q % P { 1.0 } else { 0.0 }, 0.0) - ab[q / P][q % P])
            .collect();
        let mut r: Vec<c64> = (0..P).map(|i| m[i][j]).collect();
        solve(P, &mut l, &mut r);
        for i in 0..P {
            out[i][j] = r[i];
        }
    }
    out
}

/// What a filter in waveguide is to be: `a` by `b` mm, irises `t` thick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IrisSpec {
    pub band: Band,
    pub a: f64,
    pub b: f64,
    pub t: f64,
    /// Conductivity of the walls, S/m.
    pub sigma: f64,
    /// Their roughness, RMS, µm.
    pub rough: f64,
}

/// The standard guides: name, width, height (mm), lowest and highest
/// frequency (GHz).
pub const GUIDES: [(&str, f64, f64, f64, f64); 14] = [
    ("WR-340", 86.36, 43.18, 2.2, 3.3),
    ("WR-284", 72.136, 34.036, 2.6, 3.95),
    ("WR-229", 58.166, 29.083, 3.3, 4.9),
    ("WR-187", 47.549, 22.149, 3.95, 5.85),
    ("WR-159", 40.386, 20.193, 4.9, 7.05),
    ("WR-137", 34.849, 15.799, 5.85, 8.2),
    ("WR-112", 28.499, 12.624, 7.05, 10.0),
    ("WR-90", 22.86, 10.16, 8.2, 12.4),
    ("WR-75", 19.05, 9.525, 10.0, 15.0),
    ("WR-62", 15.799, 7.899, 12.4, 18.0),
    ("WR-51", 12.954, 6.477, 15.0, 22.0),
    ("WR-42", 10.668, 4.318, 18.0, 26.5),
    ("WR-28", 7.112, 3.556, 26.5, 40.0),
    ("WR-22", 5.69, 2.845, 33.0, 50.0),
];

impl IrisSpec {
    /// In the standard guide whose band holds the filter best.
    pub fn new(band: Band) -> IrisSpec {
        let f0 = band.f0();
        let far = |g: &(&str, f64, f64, f64, f64)| (f0 / (g.3 * g.4).sqrt()).ln().abs();
        let g = (GUIDES.iter())
            .min_by(|a, b| far(a).total_cmp(&far(b)))
            .unwrap_or(&GUIDES[7]);
        IrisSpec {
            band,
            a: g.1,
            b: g.2,
            t: ((0.09 * g.1).max(0.5) * 10.0).round() / 10.0,
            sigma: 5.8e7,
            rough: 0.0,
        }
    }

    /// The walls' surface resistance, ohm.
    fn skin(&self, f: f64) -> f64 {
        (PI * f * 1e9 * 4e-7 * PI / self.sigma).sqrt()
            * crate::sim::loss::rough(f * 1e9, self.rough)
    }

    pub fn cutoff(&self) -> f64 {
        C0 / (2.0 * self.a * 1e-3) / 1e9
    }

    /// Phase constant of the guide's first mode, radian a mm.
    fn beta(&self, f: f64) -> f64 {
        let k = 2e6 * PI * f / C0;
        (k * k - (PI / self.a).powi(2)).max(1e-12).sqrt()
    }

    /// `f` on the prototype's scale: the cavities' length goes by the
    /// guide's wavelength, so the band does too.
    fn to_low_pass(self, f: f64) -> f64 {
        let (l, h) = (self.beta(self.band.lo), self.beta(self.band.hi));
        let (b0, b) = ((l * h).sqrt(), self.beta(f));
        (b / b0 - b0 / b) / ((h - l) / b0)
    }

    /// The prototype's S11 and S21 as sizes.
    pub fn ideal(&self, f: f64) -> [f64; 2] {
        let w = self.to_low_pass(f);
        let t = 10f64.powf(-self.band.shape.loss_db(self.band.order, w) / 10.0);
        [(1.0 - t).max(0.0).sqrt(), t.sqrt()]
    }

    /// Unloaded Q of a half-wave cavity (Pozar's TE101).
    pub fn q(&self) -> f64 {
        let f = self.band.f0();
        let k = 2e9 * PI * f / C0;
        let (a, b) = (self.a * 1e-3, self.b * 1e-3);
        let d = PI / (self.beta(f) * 1e3);
        let rs = self.skin(f);
        (k * a * d).powi(3) * b * 376.73
            / (2.0 * PI * PI * rs)
            / (2.0 * a.powi(3) * b + 2.0 * b * d.powi(3) + a.powi(3) * d + a * d.powi(3))
    }

    /// Modes 1, 3, 5... of a guide `w` wide: propagation constants.
    fn gamma(&self, w: f64, n: usize, f: f64) -> c64 {
        let k = 2e6 * PI * f / C0;
        let q = ((2 * n + 1) as f64 * PI / w).powi(2) - k * k;
        if q > 0.0 {
            c(q.sqrt(), 0.0)
        } else {
            c(0.0, (-q).sqrt())
        }
    }

    /// An iris with an opening `w` mm wide in its middle: reflection and
    /// transmission of the guide's modes.
    fn iris(&self, w: f64, f: f64) -> (Mat, Mat) {
        let n = ((M as f64 * w / self.a).ceil() as usize).clamp(3, M);
        let h = w / 2.0;
        let over = |m: usize, q: usize| {
            let p = (2 * m + 1) as f64 * PI / self.a;
            let r = (2 * q + 1) as f64 * PI / w;
            let part = |d: f64| {
                if d.abs() < 1e-9 {
                    h
                } else {
                    (d * h).sin() / d
                }
            };
            2.0 / (self.a * w).sqrt() * (part(p - r) + part(p + r))
        };
        let pm: Vec<f64> = (0..M * n).map(|k| over(k / n, k % n)).collect();
        let ym: Vec<c64> = (0..M).map(|m| self.gamma(self.a, m, f)).collect();
        // The iris is its own mirror image: solve it with a wall and with
        // an open middle.
        let half = |open: bool| -> Mat {
            let mut out = [[c(0.0, 0.0); P]; P];
            for j in 0..P {
                let mut l = vec![c(0.0, 0.0); n * n];
                for r in 0..n {
                    for s in 0..n {
                        for m in 0..M {
                            l[r * n + s] += ym[m] * c(pm[m * n + r] * pm[m * n + s], 0.0);
                        }
                    }
                    let g = self.gamma(w, r, f);
                    let x = g * c(self.t.max(1e-6) / 2.0, 0.0);
                    let t = if x.re > 0.0 {
                        c(x.re.tanh(), 0.0)
                    } else {
                        c(0.0, x.im.tan())
                    };
                    l[r * n + r] += if open { g * t } else { g / t };
                }
                let mut r: Vec<c64> = (0..n)
                    .map(|q| ym[j] * c(2.0 * pm[j * n + q], 0.0))
                    .collect();
                solve(n, &mut l, &mut r);
                for (i, row) in out.iter_mut().enumerate() {
                    row[j] = (0..n)
                        .map(|q| r[q] * c(pm[i * n + q], 0.0))
                        .fold(c(if i == j { -1.0 } else { 0.0 }, 0.0), add);
                }
            }
            out
        };
        let (e, o) = (half(true), half(false));
        let mix = |k: f64| -> Mat {
            std::array::from_fn(|i| {
                std::array::from_fn(|j| (e[i][j] + o[i][j] * c(k, 0.0)) * c(0.5, 0.0))
            })
        };
        (mix(1.0), mix(-1.0))
    }

    /// The iris as an impedance inverter with a length of guide either
    /// side: K over the guide's impedance, and that length's phase.
    fn inverter(&self, w: f64) -> (f64, f64) {
        let (r, t) = self.iris(w, self.band.f0());
        let (r, t) = (r[0][0], t[0][0]);
        let one = c(1.0, 0.0);
        let xs = ((one - t + r) / (one - r + t)).im;
        let xp = (t * c(2.0, 0.0) / ((one - r) * (one - r) - t * t)).im;
        let phi = -(2.0 * xp + xs).atan() - xs.atan();
        ((phi / 2.0 + xs.atan()).tan().abs(), phi)
    }
}

/// A designed waveguide filter, mm.
#[derive(Clone, Debug)]
pub struct IrisFilter {
    pub spec: IrisSpec,
    /// Each iris's opening.
    pub open: Vec<f64>,
    /// Each cavity's length, from iris to iris.
    pub len: Vec<f64>,
    /// How far it is from the ideal response, rms.
    pub miss: f64,
}

impl IrisFilter {
    pub fn design(spec: IrisSpec) -> Result<IrisFilter, String> {
        let b = spec.band;
        if b.lo.is_nan() || b.lo < 1.05 * spec.cutoff() || b.hi <= b.lo {
            return Err(format!(
                "This guide carries nothing under {:.2} GHz: choose a wider one.",
                spec.cutoff()
            ));
        }
        if b.hi > 1.95 * spec.cutoff() {
            return Err(
                "The guide carries a second mode in this band: choose a narrower one.".into(),
            );
        }
        let n = b.order;
        let g = b.shape.g(n);
        let (l, h) = (spec.beta(b.lo), spec.beta(b.hi));
        let d = (h - l) / (l * h).sqrt();
        if d > 0.35 {
            return Err("The band is too wide for cavities between irises.".into());
        }
        let open: Vec<f64> = (0..=n)
            .map(|i| {
                let gg = g[i] * g[i + 1];
                let k = if i == 0 || i == n {
                    (PI * d / (2.0 * gg)).sqrt()
                } else {
                    PI * d / (2.0 * gg.sqrt())
                };
                let (mut lo, mut hi) = (0.05 * spec.a, 0.98 * spec.a);
                for _ in 0..40 {
                    let m = (lo + hi) / 2.0;
                    if spec.inverter(m).0 < k {
                        lo = m;
                    } else {
                        hi = m;
                    }
                }
                (lo + hi) / 2.0
            })
            .collect();
        let phi: Vec<f64> = open.iter().map(|w| spec.inverter(*w).1).collect();
        let len = (0..n)
            .map(|i| (PI + (phi[i] + phi[i + 1]) / 2.0) / spec.beta(b.f0()))
            .collect();
        let mut p = IrisFilter {
            spec,
            open,
            len,
            miss: 0.0,
        };
        let f = p.grid();
        let want: Vec<[f64; 2]> = f.iter().map(|f| spec.ideal(*f)).collect();
        let off = |x: &[f64]| -> Vec<f64> {
            let q = p.turned(x);
            (f.iter().zip(&want))
                .flat_map(|(f, w)| {
                    let s = q.s(*f, false);
                    [size(s[0]) - w[0], size(s[1]) - w[1]]
                })
                .collect()
        };
        let (x, r) = descend(p.dials(), off, |_| 0.05, 25);
        p = p.turned(&x);
        p.miss = (cost(&r) / r.len() as f64).sqrt();
        Ok(p)
    }

    fn grid(&self) -> Vec<f64> {
        let b = self.spec.band;
        let w = b.hi - b.lo;
        (-20..=20)
            .map(|i| b.f0() + 0.9 * w * f64::from(i) / 20.0)
            .filter(|f| *f > 1.02 * self.spec.cutoff())
            .collect()
    }

    fn dials(&self) -> Vec<f64> {
        let (a, b) = (self.open.len().div_ceil(2), self.len.len().div_ceil(2));
        (self.open[..a].iter().chain(&self.len[..b]))
            .map(|v| v.ln())
            .collect()
    }

    fn turned(&self, x: &[f64]) -> IrisFilter {
        let mut p = self.clone();
        let a = p.open.len().div_ceil(2);
        for (v, x) in [(&mut p.open, &x[..a]), (&mut p.len, &x[a..])] {
            let n = v.len();
            for (i, x) in x.iter().enumerate() {
                v[i] = x.exp();
                v[n - 1 - i] = x.exp();
            }
        }
        let most = 0.995 * p.spec.a;
        for w in &mut p.open {
            *w = w.min(most);
        }
        p
    }

    /// S11 and S21 at `f` GHz.
    pub fn s(&self, f: f64, loss: bool) -> [c64; 2] {
        let s = &self.spec;
        let mut irises: Vec<(f64, (Mat, Mat))> = Vec::new();
        for w in &self.open {
            if !irises.iter().any(|q| q.0 == *w) {
                irises.push((*w, s.iris(*w, f)));
            }
        }
        // The irises' own faces lose too: their share of a cavity's loss.
        let (a, d) = (s.a, PI / s.beta(s.band.f0()));
        let sides = 2.0 * s.b * d.powi(3) + a.powi(3) * d + a * d.powi(3);
        let ends = 1.0 + 2.0 * a.powi(3) * s.b / sides;
        let find = |w: f64| {
            irises
                .iter()
                .find(|q| q.0 == w)
                .map_or(&irises[0].1, |q| &q.1)
        };
        let (r, t) = find(self.open[0]);
        let (mut a11, mut a12, mut a21, mut a22) = (*r, *t, *t, *r);
        for (l, w) in self.len.iter().zip(&self.open[1..]) {
            let e: [c64; P] = std::array::from_fn(|m| {
                let g = s.gamma(s.a, m, f) * c(*l, 0.0);
                let extra = if m == 0 && loss { s.alpha(f) * l } else { 0.0 } * ends;
                let k = (-g.re - extra).exp();
                c(k * g.im.cos(), -k * g.im.sin())
            });
            let (r, t) = find(*w);
            let b11: Mat = std::array::from_fn(|i| std::array::from_fn(|j| e[i] * r[i][j] * e[j]));
            let b21: Mat = std::array::from_fn(|i| std::array::from_fn(|j| t[i][j] * e[j]));
            let b12: Mat = std::array::from_fn(|i| std::array::from_fn(|j| e[i] * t[i][j]));
            let go = bounce(&a22, &b11, &a21);
            let back = bounce(&b11, &a22, &b12);
            let turn = mul(&a22, &back);
            a11 = sum(&a11, &mul(&a12, &mul(&b11, &go)));
            a21 = mul(&b21, &go);
            a22 = sum(r, &mul(&b21, &turn));
            a12 = mul(&a12, &back);
        }
        [a11[0][0], a21[0][0]]
    }

    /// S11 and S21 in dB at each `f` GHz, losses in.
    pub fn response(&self, f: &[f64]) -> Vec<[f64; 2]> {
        (f.iter())
            .map(|f| {
                if *f <= 1.001 * self.spec.cutoff() {
                    return [0.0, -200.0];
                }
                self.s(*f, true).map(|v| 20.0 * size(v).max(1e-10).log10())
            })
            .collect()
    }

    /// The filter in the 3D field solver, a length of guide to either port
    /// (taken off again by the ports). Width along x, height along y.
    pub fn model(&self) -> crate::fem3d::Model {
        use crate::fem3d::{Copper, Fill, Mode, Model, Port, Wall};
        const MM: f64 = 1e-3;
        let s = &self.spec;
        let lead = 0.5 * s.a;
        let mut solids = Vec::new();
        let mut z = lead;
        for (i, w) in self.open.iter().enumerate() {
            let fin = (s.a - w) / 2.0;
            for (lo, hi) in [(0.0, fin), (s.a - fin, s.a)] {
                let mut b = crate::antenna::dbox([lo, 0.0, z], [hi, s.b, z + s.t], 1.0, 0.0);
                b.fill = Fill::Pec { net: 0 };
                solids.push(b);
            }
            z += s.t + self.len.get(i).copied().unwrap_or(lead);
        }
        let port = |high: bool| Port {
            name: if high { "P2" } else { "P1" }.into(),
            axis: 2,
            high,
            lo: [0.0; 2],
            hi: [s.a * MM, s.b * MM],
            mode: Mode::Te10,
            deembed: lead * MM,
            passive: false,
        };
        Model {
            spec_ghz: None,
            lo: [0.0; 3],
            hi: [s.a * MM, s.b * MM, z * MM],
            walls: [Wall::Pec; 6],
            er: 1.0,
            solids,
            sheets: Vec::new(),
            ports: vec![port(false), port(true)],
            copper: Some(Copper {
                rough_um: s.rough,
                sigma: crate::filter_line::COPPER,
                walls: [true, true, true, true, false, false],
            }),
            lumped: Vec::new(),
        }
    }

    /// The whole filter's length with its irises, mm.
    pub fn total(&self) -> f64 {
        self.len.iter().sum::<f64>() + self.spec.t * self.open.len() as f64
    }
}

impl IrisSpec {
    /// The first mode's loss in the guide's walls, neper a mm.
    fn alpha(&self, f: f64) -> f64 {
        let rs = self.skin(f);
        let x = (self.cutoff() / f).powi(2);
        rs / (self.b * 1e-3 * 376.73 * (1.0 - x).max(1e-6).sqrt())
            * (1.0 + 2.0 * self.b / self.a * x)
            * 1e-3
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::Shape;

    fn spec() -> IrisSpec {
        IrisSpec::new(Band {
            shape: Shape::Chebyshev(0.05),
            order: 5,
            lo: 9.85,
            hi: 10.15,
        })
    }

    #[test]
    fn a_thin_window_is_marcuvitzs() {
        let s = IrisSpec { t: 1e-4, ..spec() };
        assert_eq!(s.a, 22.86);
        for d in [0.3, 0.45] {
            let w = d * s.a;
            let (r, t) = s.iris(w, 10.0);
            let (r, t) = (r[0][0], t[0][0]);
            assert!((size(r).powi(2) + size(t).powi(2) - 1.0).abs() < 1e-6);
            // A shunt reactance: S11 = -1 / (1 + 2 j X).
            let x = ((c(-1.0, 0.0) / r - c(1.0, 0.0)) * c(0.0, -0.5)).re;
            let (lg, l) = (2.0 * PI / s.beta(10.0), 29.979);
            let want = s.a / lg * (PI * d / 2.0).tan().powi(2) * (1.0 + (PI * w / l).powi(2) / 6.0);
            assert!((x / want - 1.0).abs() < 0.06, "{d}: {x} {want}");
        }
    }

    #[test]
    fn an_iris_filter_reaches_the_ideal_response() {
        let p = IrisFilter::design(spec()).unwrap();
        println!(
            "{:.3?} {:.3?} miss {:.4} Q {:.0}",
            p.open,
            p.len,
            p.miss,
            p.spec.q()
        );
        println!("{:.2?}", p.response(&[9.5, 9.85, 10.0, 10.15, 10.5]));
        assert!(p.miss < 0.02, "{}", p.miss);
        // Its loss is what Cohn's sum says for cavities of that Q.
        let mid = -p.response(&[10.0])[0][1];
        let want = p.spec.band.mid_loss_db(p.spec.q());
        assert!((mid / want - 1.0).abs() < 0.12, "{mid} {want}");
        // Nothing is lost without loss.
        let s = p.s(9.9, false);
        assert!((size(s[0]).powi(2) + size(s[1]).powi(2) - 1.0).abs() < 1e-6);
    }

    /// Against the 3D field solver (a minute).
    #[test]
    #[ignore]
    fn iris_filter_against_the_field_solver() {
        let mut spec = spec();
        spec.band.order = 3;
        let p = IrisFilter::design(spec).unwrap();
        println!("{:.3?} {:.3?} {:.4}", p.open, p.len, p.miss);
        let n = std::env::var("TRACE_N").map_or(150_000, |v| v.parse().unwrap());
        let setup = crate::fem3d::Setup {
            f_adapt: 10.0,
            sweep: (0..=30).map(|i| 9.7 + 0.02 * f64::from(i)).collect(),
            max_unknowns: n,
            max_passes: 12,
            z_ref: None,
            order: 2,
            ..Default::default()
        };
        let r = crate::fem3d::solve(&p.model(), &setup, |l| {
            println!("{l}");
            true
        })
        .unwrap();
        for (i, f) in r.f.iter().enumerate() {
            let m = p.response(&[*f])[0];
            let s = |k: usize| 20.0 * size(r.s[i][k]).log10();
            println!(
                "{f:.2}  modes {:6.1} {:6.2}  fem {:6.1} {:6.2}",
                m[0],
                m[1],
                s(0),
                s(2)
            );
        }
    }
}
