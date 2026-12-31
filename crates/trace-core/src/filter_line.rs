//! Line networks for filters: arrays of parallel coupled strips cut at any
//! heights, single lines, capacitors and shorts, solved node by node.
//!
//! A strip's capacitance comes from the field solver (`field`), as does
//! that of a pair; an array couples each strip to its neighbours. The
//! modes of the array travel at their own speeds, so microstrip's uneven
//! even and odd modes are in it.

use crate::field;
use crate::impedance::LayerGeometry;
use faer::c64;
use std::f64::consts::PI;
use std::sync::Arc;

const C0: f64 = 299_792_458.0;
const MIL: f64 = 39.370_078_74;

/// The strip's surroundings, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sub {
    /// Between two planes `h` apart, rather than `h` over one.
    pub strip: bool,
    pub er: f64,
    pub tand: f64,
    pub h: f64,
    /// Copper thickness.
    pub t: f64,
    /// The copper's roughness, RMS, µm.
    pub rough: f64,
    /// The metal's conductivity, S/m.
    pub sigma: f64,
}

/// Conductivities, S/m.
pub const COPPER: f64 = 5.8e7;
pub const GOLD: f64 = 4.1e7;

impl Sub {
    /// How much more its metal loses than copper.
    pub(crate) fn skin(&self) -> f64 {
        (COPPER / self.sigma).sqrt()
    }

    pub fn geometry(&self) -> LayerGeometry {
        let gap = if self.strip {
            (self.h - self.t) / 2.0
        } else {
            self.h
        } * MIL;
        LayerGeometry {
            copper: 0,
            name: String::new(),
            t: self.t * MIL,
            above: self.strip.then_some(gap),
            below: Some(gap),
            er: self.er,
            tan_d: Some(self.tand),
            rough_um: None,
            slabs_above: Vec::new(),
            slabs_below: Vec::new(),
            mask: None,
            etch_factor: None,
            spec_ghz: None,
        }
    }

    /// Impedance and effective permittivity of a strip `w` mm wide.
    pub fn line(&self, w: f64) -> Option<field::Line> {
        field::single(&self.geometry(), w * MIL)
    }

    /// The width for an impedance, mm.
    pub fn width(&self, z: f64) -> Option<f64> {
        let g = self.geometry();
        field::solve_for(
            |w| field::single(&g, w).map(|l| l.z0),
            z,
            0.02 * self.h * MIL,
            25.0 * self.h * MIL,
        )
        .map(|w| w / MIL)
    }

    /// One strip on its own, for a network.
    pub fn single(&self, w: f64) -> Option<(field::Line, Arc<Modes>)> {
        let l = self.line(w)?;
        let [c, a] = caps(l.z0, l.eeff);
        let m = Modes::new(
            1,
            &[c],
            &[a],
            l.tan_eff,
            self.skin() * l.r_ghz / (2.0 * l.z0),
            self.rough,
        );
        Some((l, Arc::new(m)))
    }

    /// The inductance to ground of a plated hole `d` mm wide, henry
    /// (Goldfarb and Pucel); one each way between two planes.
    pub fn via(&self, d: f64) -> f64 {
        let (h, r) = (if self.strip { self.h / 2.0 } else { self.h }, d / 2.0);
        let q = r.hypot(h);
        let l = 2e-10 * (h * ((h + q) / r).ln() + 1.5 * (r - q));
        if self.strip {
            l / 2.0
        } else {
            l
        }
    }

    /// How wide a strip over a plane without thickness is that has the
    /// impedance of one `w` wide with it, mm: what a sheet in 3D stands for
    /// (Hammerstad and Jensen).
    pub fn sheet_width(&self, w: f64) -> f64 {
        if self.t <= 0.0 {
            return w;
        }
        let (u, t) = (w / self.h, self.t / self.h);
        let coth = 1.0 / (6.517 * u).sqrt().tanh();
        let more = t / PI * (1.0 + 4.0 * std::f64::consts::E / (t * coth * coth)).ln();
        w + self.h * more / 2.0 * (1.0 + 1.0 / (self.er - 1.0).sqrt().cosh())
    }

    /// How much longer an open end is than its copper, mm.
    pub fn open_end(&self, w: f64, eeff: f64) -> f64 {
        let u = w / self.h;
        if self.strip {
            let x = self.h * 2f64.ln() / PI;
            x * (x + 2.0 * w) / (4.0 * x + 2.0 * w)
        } else {
            0.412 * self.h * (eeff + 0.3) * (u + 0.264) / ((eeff - 0.258) * (u + 0.8))
        }
    }
}

/// Capacitance per metre with the dielectric, and in air.
type Two = [f64; 2];

fn caps(z: f64, e: f64) -> Two {
    let c = e.sqrt() / (C0 * z);
    [c, c / e]
}

/// Strips of one width, coupled across any gap: the field solver's answers
/// at some gaps, smoothly joined.
#[derive(Clone, Debug)]
pub struct Strips {
    pub sub: Sub,
    pub w: f64,
    pub line: field::Line,
    alone: Two,
    ln_s: Vec<f64>,
    /// By gap: what a neighbour adds to a strip's own capacitance, and the
    /// (log) capacitance between the two; each with and without dielectric.
    own: [Spline; 2],
    mutual: [Spline; 2],
}

/// A natural cubic spline over fixed places.
#[derive(Clone, Debug)]
struct Spline {
    y: Vec<f64>,
    m: Vec<f64>,
}

impl Spline {
    fn new(x: &[f64], y: Vec<f64>) -> Spline {
        let n = x.len();
        let (mut c, mut d) = (vec![0.0; n], vec![0.0; n]);
        for i in 1..n - 1 {
            let (h0, h1) = (x[i] - x[i - 1], x[i + 1] - x[i]);
            let r = 6.0 * ((y[i + 1] - y[i]) / h1 - (y[i] - y[i - 1]) / h0);
            let p = 2.0 * (h0 + h1) - h0 * c[i - 1];
            c[i] = h1 / p;
            d[i] = (r - h0 * d[i - 1]) / p;
        }
        let mut m = vec![0.0; n];
        for i in (1..n - 1).rev() {
            m[i] = d[i] - c[i] * m[i + 1];
        }
        Spline { y, m }
    }

    fn at(&self, x: &[f64], v: f64) -> f64 {
        let n = x.len();
        // Straight on past either end.
        let u = v.clamp(x[0], x[n - 1]);
        let i = x[1..n - 1].partition_point(|&q| q < u);
        let h = x[i + 1] - x[i];
        let (a, b) = ((x[i + 1] - u) / h, (u - x[i]) / h);
        let (y0, y1, m0, m1) = (self.y[i], self.y[i + 1], self.m[i], self.m[i + 1]);
        let y = a * y0 + b * y1 + ((a * a * a - a) * m0 + (b * b * b - b) * m1) * h * h / 6.0;
        let slope = (y1 - y0) / h + ((1.0 - 3.0 * a * a) * m0 + (3.0 * b * b - 1.0) * m1) * h / 6.0;
        y + slope * (v - u)
    }
}

impl Strips {
    pub fn new(sub: Sub, w: f64) -> Option<Strips> {
        const N: usize = 12;
        let line = sub.line(w)?;
        let g = sub.geometry();
        let (lo, hi) = (0.04 * sub.h, 4.0 * sub.h);
        let ln_s: Vec<f64> = (0..N)
            .map(|i| lo.ln() + (hi / lo).ln() * i as f64 / (N - 1) as f64)
            .collect();
        let pairs: Vec<Option<field::Pair>> = std::thread::scope(|sc| {
            let jobs: Vec<_> = (ln_s.iter())
                .map(|s| {
                    let g = &g;
                    sc.spawn(move || field::pair(g, w * MIL, s.exp() * MIL))
                })
                .collect();
            jobs.into_iter().map(|j| j.join().ok().flatten()).collect()
        });
        let pairs: Vec<field::Pair> = pairs.into_iter().collect::<Option<_>>()?;
        let alone = caps(line.z0, line.eeff);
        let part = |k: usize| {
            let (mut own, mut mutual) = (Vec::new(), Vec::new());
            for p in &pairs {
                let (e, o) = (caps(p.z_even, p.e_even)[k], caps(p.z_odd, p.e_odd)[k]);
                own.push((e + o) / 2.0 - alone[k]);
                mutual.push(((o - e) / 2.0).max(1e-18).ln());
            }
            (Spline::new(&ln_s, own), Spline::new(&ln_s, mutual))
        };
        let ((o0, m0), (o1, m1)) = (part(0), part(1));
        Some(Strips {
            sub,
            w,
            line,
            alone,
            own: [o0, o1],
            mutual: [m0, m1],
            ln_s,
        })
    }

    /// Even and odd impedance of two strips `s` mm apart.
    pub fn even_odd(&self, s: f64) -> [f64; 2] {
        let v = s.ln();
        let c = [0, 1].map(|k| {
            let own = self.alone[k] + self.own[k].at(&self.ln_s, v);
            let m = self.mutual[k].at(&self.ln_s, v).exp();
            [own - m, own + m]
        });
        [0, 1].map(|q| 1.0 / (C0 * (c[0][q] * c[1][q]).sqrt()))
    }

    /// The gap at which two strips couple by `k` = (Ze - Zo) / (Ze + Zo).
    pub fn gap_for(&self, k: f64) -> f64 {
        let at = |s: f64| {
            let [e, o] = self.even_odd(s);
            (e - o) / (e + o)
        };
        let (mut lo, mut hi) = (0.01 * self.sub.h, 10.0 * self.sub.h);
        for _ in 0..60 {
            let m = (lo * hi).sqrt();
            if at(m) > k {
                lo = m;
            } else {
                hi = m;
            }
        }
        (lo * hi).sqrt()
    }

    /// An open end's extra length, mm.
    pub fn open_end(&self) -> f64 {
        self.sub.open_end(self.w, self.line.eeff)
    }

    /// The modes of strips side by side with these gaps, mm (none: one
    /// strip).
    pub fn modes(&self, gaps: &[f64]) -> Arc<Modes> {
        let n = gaps.len() + 1;
        let fill = |k: usize| {
            let mut c = vec![0.0; n * n];
            for i in 0..n {
                c[i * n + i] = self.alone[k];
            }
            for (i, s) in gaps.iter().enumerate() {
                let v = s.max(1e-4).ln();
                let own = self.own[k].at(&self.ln_s, v);
                let m = self.mutual[k].at(&self.ln_s, v).exp();
                c[i * n + i] += own;
                c[(i + 1) * n + i + 1] += own;
                c[i * n + i + 1] = -m;
                c[(i + 1) * n + i] = -m;
            }
            c
        };
        Arc::new(Modes::new(
            n,
            &fill(0),
            &fill(1),
            self.line.tan_eff,
            self.sub.skin() * self.line.r_ghz / (2.0 * self.line.z0),
            self.sub.rough,
        ))
    }
}

/// How the voltages of an array of strips travel.
#[derive(Debug)]
pub struct Modes {
    n: usize,
    /// Air capacitance times mode shapes, column by mode.
    p: Vec<f64>,
    /// Each mode's effective permittivity.
    pub eps: Vec<f64>,
    tan: f64,
    /// Conductor loss at 1 GHz, neper a metre.
    ac: f64,
    /// Roughness, RMS, µm: that loss grows with it, more at higher
    /// frequency.
    rough: f64,
}

impl Modes {
    /// No strips at all.
    pub fn none() -> Modes {
        Modes {
            n: 0,
            p: Vec::new(),
            eps: Vec::new(),
            tan: 0.0,
            ac: 0.0,
            rough: 0.0,
        }
    }

    /// From the capacitance matrices (F/m) with and without dielectric, the
    /// lines' loss tangent, their conductor loss at 1 GHz (neper a metre)
    /// and the conductor's roughness (µm).
    pub fn new(n: usize, c: &[f64], air: &[f64], tan: f64, ac: f64, rough: f64) -> Modes {
        // Air = G Gt; the modes are those of G^-1 C G^-t.
        let mut g = vec![0.0; n * n];
        for i in 0..n {
            for j in 0..=i {
                let s: f64 = (0..j).map(|k| g[i * n + k] * g[j * n + k]).sum();
                g[i * n + j] = if i == j {
                    (air[i * n + i] - s).max(1e-30).sqrt()
                } else {
                    (air[i * n + j] - s) / g[j * n + j]
                };
            }
        }
        let lower = |m: &mut [f64]| {
            for col in 0..n {
                for i in 0..n {
                    let s: f64 = (0..i).map(|k| g[i * n + k] * m[k * n + col]).sum();
                    m[i * n + col] = (m[i * n + col] - s) / g[i * n + i];
                }
            }
        };
        let flip = |m: &[f64]| -> Vec<f64> { (0..n * n).map(|q| m[(q % n) * n + q / n]).collect() };
        let mut m = c.to_vec();
        lower(&mut m);
        let mut m = flip(&m);
        lower(&mut m);
        let (eps, u) = jacobi(n, m);
        // Air V = G Gt G^-t U = G U.
        let mut p = vec![0.0; n * n];
        for i in 0..n {
            for j in 0..n {
                p[i * n + j] = (0..=i).map(|k| g[i * n + k] * u[k * n + j]).sum();
            }
        }
        Modes {
            n,
            p,
            eps,
            tan,
            ac,
            rough,
        }
    }

    /// The admittance seen at one end (diagonal block) and through to the
    /// other, for a length in mm at `f` GHz.
    pub(crate) fn y(&self, len: f64, f: f64, loss: bool) -> (Vec<c64>, Vec<c64>) {
        let n = self.n;
        let (mut near, mut far) = (
            vec![c64::new(0.0, 0.0); n * n],
            vec![c64::new(0.0, 0.0); n * n],
        );
        let ac = self.ac * f.sqrt() * crate::sim::loss::rough(f * 1e9, self.rough);
        for q in 0..n {
            let e = self.eps[q].sqrt();
            let beta = 2.0 * PI * f * 1e9 * e / C0;
            let a = if loss {
                beta * self.tan / 2.0 + ac
            } else {
                0.0
            };
            let x = c64::new(a, beta) * c64::new(len * 1e-3, 0.0);
            let (sh, ch) = (
                c64::new(x.re.sinh() * x.im.cos(), x.re.cosh() * x.im.sin()),
                c64::new(x.re.cosh() * x.im.cos(), x.re.sinh() * x.im.sin()),
            );
            let k = c64::new(C0 * e, 0.0) / sh;
            for i in 0..n {
                for j in 0..n {
                    let pp = c64::new(self.p[i * n + q] * self.p[j * n + q], 0.0) * k;
                    near[i * n + j] += pp * ch;
                    far[i * n + j] -= pp;
                }
            }
        }
        (near, far)
    }
}

/// Eigenvalues and vectors (columns) of a symmetric matrix.
fn jacobi(n: usize, mut a: Vec<f64>) -> (Vec<f64>, Vec<f64>) {
    let mut v = vec![0.0; n * n];
    for i in 0..n {
        v[i * n + i] = 1.0;
    }
    for _ in 0..60 {
        let off: f64 = (0..n)
            .flat_map(|i| (0..i).map(move |j| (i, j)))
            .map(|(i, j)| a[i * n + j].powi(2))
            .sum();
        let dia: f64 = (0..n).map(|i| a[i * n + i].powi(2)).sum();
        if off <= 1e-28 * dia {
            break;
        }
        for p in 0..n {
            for q in p + 1..n {
                let apq = a[p * n + q];
                if apq == 0.0 {
                    continue;
                }
                let th = (a[q * n + q] - a[p * n + p]) / (2.0 * apq);
                let t = th.signum() / (th.abs() + (th * th + 1.0).sqrt());
                let t = if th == 0.0 { 1.0 } else { t };
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for k in 0..n {
                    let (x, y) = (a[k * n + p], a[k * n + q]);
                    a[k * n + p] = c * x - s * y;
                    a[k * n + q] = s * x + c * y;
                }
                for k in 0..n {
                    let (x, y) = (a[p * n + k], a[q * n + k]);
                    a[p * n + k] = c * x - s * y;
                    a[q * n + k] = s * x + c * y;
                }
                for k in 0..n {
                    let (x, y) = (v[k * n + p], v[k * n + q]);
                    v[k * n + p] = c * x - s * y;
                    v[k * n + q] = s * x + c * y;
                }
            }
        }
    }
    ((0..n).map(|i| a[i * n + i]).collect(), v)
}

/// A node of a network; `GND` is the ground.
pub type Node = usize;
pub const GND: Node = usize::MAX;

#[derive(Clone, Debug)]
enum Part {
    Lines {
        modes: Arc<Modes>,
        len: f64,
        a: Vec<Node>,
        b: Vec<Node>,
    },
    /// Farad from a node to ground, with its Q (at any frequency).
    Cap(Node, f64, f64),
    /// Henry from a node to ground.
    Ind(Node, f64),
}

/// Lines and parts between numbered nodes, and two ports.
#[derive(Clone, Debug, Default)]
pub struct Net {
    nodes: usize,
    parts: Vec<Part>,
    pub ports: [Node; 2],
}

impl Net {
    pub fn node(&mut self) -> Node {
        self.nodes += 1;
        self.nodes - 1
    }

    /// Strips from nodes `a` to nodes `b`, `len` mm long.
    pub fn lines(&mut self, modes: &Arc<Modes>, len: f64, a: Vec<Node>, b: Vec<Node>) {
        // (No length at all would be a short between the nodes.)
        let len = if len.abs() < 1e-6 { 1e-6 } else { len };
        self.parts.push(Part::Lines {
            modes: modes.clone(),
            len,
            a,
            b,
        });
    }

    /// An open stub of one strip on a node.
    pub fn stub(&mut self, modes: &Arc<Modes>, len: f64, at: Node) {
        let end = self.node();
        self.lines(modes, len, vec![at], vec![end]);
    }

    pub fn cap(&mut self, at: Node, farad: f64, q: f64) {
        self.parts.push(Part::Cap(at, farad, q));
    }

    pub fn ind(&mut self, at: Node, henry: f64) {
        self.parts.push(Part::Ind(at, henry));
    }

    /// S11 and S21 at `f` GHz between ports of `z0` ohm.
    pub fn s(&self, f: f64, z0: f64, loss: bool) -> [c64; 2] {
        let n = self.nodes;
        let zero = c64::new(0.0, 0.0);
        let mut y = vec![zero; n * n];
        let mut add = |i: Node, j: Node, v: c64| {
            if i != GND && j != GND {
                y[i * n + j] += v;
            }
        };
        for p in &self.parts {
            match p {
                Part::Lines { modes, len, a, b } => {
                    let (near, far) = modes.y(*len, f, loss);
                    let m = a.len();
                    for i in 0..m {
                        for j in 0..m {
                            let (d, t) = (near[i * m + j], far[i * m + j]);
                            add(a[i], a[j], d);
                            add(b[i], b[j], d);
                            add(a[i], b[j], t);
                            add(b[i], a[j], t);
                        }
                    }
                }
                Part::Ind(at, l) => {
                    add(*at, *at, c64::new(0.0, -1.0 / (2.0 * PI * f * 1e9 * l)));
                }
                Part::Cap(at, c, q) => {
                    let b = 2.0 * PI * f * 1e9 * c;
                    add(*at, *at, c64::new(if loss { b / q } else { 0.0 }, b));
                }
            }
        }
        let g = c64::new(1.0 / z0, 0.0);
        for p in self.ports {
            add(p, p, g);
        }
        // The voltages for a wave into port 1.
        let mut v = vec![zero; n];
        v[self.ports[0]] = c64::new(2.0 / z0, 0.0);
        solve(n, &mut y, &mut v);
        [v[self.ports[0]] - c64::new(1.0, 0.0), v[self.ports[1]]]
    }
}

/// Gauss with row pivots, in place.
pub(crate) fn solve(n: usize, a: &mut [c64], b: &mut [c64]) {
    let size = |v: c64| v.re * v.re + v.im * v.im;
    for k in 0..n {
        let p = (k..n)
            .max_by(|&i, &j| size(a[i * n + k]).total_cmp(&size(a[j * n + k])))
            .unwrap_or(k);
        if p != k {
            for j in k..n {
                a.swap(k * n + j, p * n + j);
            }
            b.swap(k, p);
        }
        let d = c64::new(1.0, 0.0) / a[k * n + k];
        for i in k + 1..n {
            let m = a[i * n + k] * d;
            if size(m) == 0.0 {
                continue;
            }
            for j in k + 1..n {
                let v = a[k * n + j];
                a[i * n + j] -= m * v;
            }
            let v = b[k];
            b[i] -= m * v;
        }
    }
    for k in (0..n).rev() {
        let mut s = b[k];
        for j in k + 1..n {
            s -= a[k * n + j] * b[j];
        }
        b[k] = s / a[k * n + k];
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const RO: Sub = Sub {
        strip: false,
        er: 3.66,
        tand: 0.0037,
        h: 0.508,
        t: 0.017,
        rough: 0.0,
        sigma: crate::filter_line::COPPER,
    };

    /// Ratio K(k')/K(k) by the arithmetic-geometric mean.
    fn ratio(k: f64) -> f64 {
        let agm = |mut a: f64, mut b: f64| {
            for _ in 0..40 {
                (a, b) = ((a + b) / 2.0, (a * b).sqrt());
            }
            a
        };
        agm(1.0, (1.0 - k * k).sqrt()) / agm(1.0, k)
    }

    #[test]
    fn coupled_stripline_is_cohns() {
        // Cohn's exact answer for thin strips.
        let sub = Sub {
            strip: true,
            er: 2.2,
            tand: 0.0009,
            h: 3.18,
            t: 0.001,
            rough: 0.0,
            sigma: crate::filter_line::COPPER,
        };
        let w = 2.0;
        let st = Strips::new(sub, w).unwrap();
        for s in [0.2, 0.63, 2.0] {
            let x = PI / (2.0 * sub.h);
            let ke = (x * w).tanh() * (x * (w + s)).tanh();
            let ko = (x * w).tanh() / (x * (w + s)).tanh();
            let want = [ke, ko].map(|k| 30.0 * PI / sub.er.sqrt() * ratio(k));
            let got = st.even_odd(s);
            for q in 0..2 {
                assert!(
                    (got[q] / want[q] - 1.0).abs() < 0.015,
                    "{s}: {got:?} {want:?}"
                );
            }
        }
        let [e, o] = st.even_odd(st.gap_for(0.1));
        assert!(((e - o) / (e + o) - 0.1).abs() < 1e-6);
    }

    #[test]
    fn a_line_and_a_coupler_do_what_they_should() {
        let st = Strips::new(RO, 1.1).unwrap();
        let z = st.line.z0;
        let one = st.modes(&[]);
        let quarter = C0 / (4.0 * 4e9 * st.line.eeff.sqrt()) * 1e3;
        // A quarter wave turns 50 ohm into z^2 / 50.
        let mut n = Net::default();
        let (a, b) = (n.node(), n.node());
        n.ports = [a, b];
        n.lines(&one, quarter, vec![a], vec![b]);
        let r = z * z / 50.0;
        let s = n.s(4.0, 50.0, false);
        assert!((s[0].re - (r - 50.0) / (r + 50.0)).abs() < 1e-6 && s[0].im.abs() < 1e-6);
        // Power in is power out; with loss, a little less.
        let p = |s: [c64; 2]| s.iter().map(|v| v.re * v.re + v.im * v.im).sum::<f64>();
        assert!((p(s) - 1.0).abs() < 1e-9);
        assert!(p(n.s(4.0, 50.0, true)) < 1.0);
        // Cutting an array in two changes nothing.
        let pair = st.modes(&[0.2]);
        let make = |cut: bool| {
            let mut n = Net::default();
            let v: Vec<Node> = (0..6).map(|_| n.node()).collect();
            n.ports = [v[0], v[3]];
            if cut {
                n.lines(&pair, 3.0, vec![v[0], v[1]], vec![v[4], v[5]]);
                n.lines(&pair, 7.0, vec![v[4], v[5]], vec![v[2], v[3]]);
            } else {
                n.lines(&pair, 10.0, vec![v[0], v[1]], vec![v[2], v[3]]);
                // Nodes to spare, off on their own.
                n.lines(&one, 1.0, vec![v[4]], vec![v[5]]);
            }
            n.s(5.1, 50.0, true)
        };
        let (x, y) = (make(false), make(true));
        for q in 0..2 {
            assert!((x[q] - y[q]).re.abs() + (x[q] - y[q]).im.abs() < 1e-9);
        }
    }

    #[test]
    fn a_sheet_for_a_thick_strip() {
        let s = Sub {
            strip: false,
            er: 3.66,
            tand: 0.0,
            h: 0.508,
            t: 0.035,
            rough: 0.0,
            sigma: crate::filter_line::COPPER,
        };
        let thin = Sub { t: 5e-4, ..s };
        for w in [0.15, 0.49, 1.06, 1.86] {
            let (a, b) = (
                s.line(w).unwrap().z0,
                thin.line(s.sheet_width(w)).unwrap().z0,
            );
            let raw = thin.line(w).unwrap().z0;
            println!("{w} {} {a:.2} {b:.2} {raw:.2}", s.sheet_width(w));
            assert!((a - b).abs() < 0.012 * a && raw > a);
        }
    }
}
