//! Suspended-substrate filters: a thin board held between two halves of a
//! metal housing, in air. A high-pass of strips that overlap through the
//! board (capacitors in line) with narrow strips to the wall between them,
//! then a low-pass of narrow strips and patches over bridges of ground
//! copper. Together a wide band-pass with stopbands far on either side.

use crate::filter::Band;
use crate::filter_copper::{descend, Rect};
use crate::filter_line::Modes;
use faer::c64;
use std::f64::consts::PI;
use std::sync::Arc;

const C0: f64 = 299_792_458.0;
const E0: f64 = 8.854_187_8e-12;

fn c(re: f64, im: f64) -> c64 {
    c64::new(re, im)
}

/// A strip across a channel's section: on the board's upper face or its
/// lower one, from where to where, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub upper: bool,
    pub x: [f64; 2],
}

/// The strips' copper, mm: it counts in air (`Model::thick`).
pub const THICK: f64 = 0.0175;

/// The channel and its board, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Channel {
    /// Width inside; 0 chooses it for the longest strip to the wall.
    pub a: f64,
    /// Height inside.
    pub b: f64,
    /// The board, midway up.
    pub d: f64,
    pub er: f64,
    pub tand: f64,
    pub rough: f64,
}

/// Grid lines over `marks`, fine at each and coarser away from them.
fn lines(marks: &[f64], fine: f64) -> Vec<f64> {
    let mut v = marks.to_vec();
    v.sort_by(f64::total_cmp);
    v.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    let mut out = vec![v[0]];
    for w in v.windows(2) {
        let half = (w[1] - w[0]) / 2.0;
        let mut steps = Vec::new();
        let (mut h, mut at) = (fine.min(half), 0.0);
        while at < half * (1.0 - 1e-9) {
            steps.push(h);
            at += h;
            h = (h * 1.35).min(w[1] - w[0]);
        }
        let k = half / at;
        for s in steps.iter().chain(steps.iter().rev()) {
            out.push(out[out.len() - 1] + s * k);
        }
    }
    out
}

/// Capacitances of a section (F/m).
struct Section {
    c: Vec<f64>,
    air: Vec<f64>,
    /// Resistance over surface resistance, 1/m, of a bar, all carrying the
    /// same.
    r: f64,
}

impl Channel {
    /// The bars' capacitances, `ground` bars held at the housing.
    fn section(&self, bars: &[Bar], ground: &[Bar]) -> Section {
        let fine = (self.d / 3.0).min(0.06);
        let (y0, y1) = ((self.b - self.d) / 2.0, (self.b + self.d) / 2.0);
        let mut mx = vec![0.0, self.a];
        for b in bars.iter().chain(ground) {
            mx.extend(b.x);
        }
        let (x, y) = (lines(&mx, fine), lines(&[0.0, y0, y1, self.b], fine));
        let (nx, ny, n) = (x.len(), y.len(), bars.len());
        // Whose each node is: none, the ground, or a bar.
        let owner = |i: usize, j: usize| -> Option<usize> {
            if i == 0 || j == 0 || i == nx - 1 || j == ny - 1 {
                return Some(n);
            }
            let on = |b: &Bar| {
                (y[j] - if b.upper { y1 } else { y0 }).abs() < 1e-9
                    && x[i] > b.x[0] - 1e-9
                    && x[i] < b.x[1] + 1e-9
            };
            if ground.iter().any(on) {
                return Some(n);
            }
            bars.iter().position(on)
        };
        let own: Vec<Option<usize>> = (0..nx * ny).map(|q| owner(q / ny, q % ny)).collect();
        let solve = |er: f64| -> (Vec<Vec<f64>>, Vec<f64>, Vec<f64>) {
            let e = |i: usize, j: usize| -> f64 {
                let _ = i;
                let m = (y[j] + y[j + 1]) / 2.0;
                if m > y0 && m < y1 {
                    er
                } else {
                    1.0
                }
            };
            // Couplings to the next node up (`v`) and to the right (`h`).
            let mut v = vec![0.0; nx * ny];
            let mut h = vec![0.0; nx * ny];
            for i in 0..nx - 1 {
                for j in 0..ny - 1 {
                    let (dx, dy) = (x[i + 1] - x[i], y[j + 1] - y[j]);
                    let (p, q) = (e(i, j) * dx / dy / 2.0, e(i, j) * dy / dx / 2.0);
                    v[i * ny + j] += p;
                    v[(i + 1) * ny + j] += p;
                    h[i * ny + j] += q;
                    h[i * ny + j + 1] += q;
                }
            }
            // A band matrix, its half width one column of nodes; factored
            // once for all the bars.
            let (size, w) = (nx * ny, ny);
            let mut a = vec![0.0; size * (w + 1)];
            let mut rhs = vec![vec![0.0; size]; n];
            for q in 0..size {
                if own[q].is_some() {
                    a[q * (w + 1)] = 1.0;
                }
            }
            let mut link = |p: usize, q: usize, g: f64| {
                for (s, t) in [(p, q), (q, p)] {
                    if own[s].is_none() {
                        a[s * (w + 1)] += g;
                        if let Some(o) = own[t] {
                            if o < n {
                                rhs[o][s] += g;
                            }
                        }
                    }
                }
                if own[p].is_none() && own[q].is_none() {
                    a[q * (w + 1) + (q - p)] -= g;
                }
            };
            for q in 0..size {
                if q % ny + 1 < ny {
                    link(q, q + 1, v[q]);
                }
                if q + ny < size {
                    link(q, q + ny, h[q]);
                }
            }
            for q in 0..size {
                let from = q.saturating_sub(w);
                for p in from..=q {
                    let k0 = from.max(p.saturating_sub(w));
                    let mut s = a[q * (w + 1) + (q - p)];
                    for k in k0..p {
                        s -= a[q * (w + 1) + (q - k)] * a[p * (w + 1) + (p - k)];
                    }
                    a[q * (w + 1) + (q - p)] = if p == q { s.sqrt() } else { s / a[p * (w + 1)] };
                }
            }
            for r in &mut rhs {
                for q in 0..size {
                    let mut s = r[q];
                    for k in q.saturating_sub(w)..q {
                        s -= a[q * (w + 1) + (q - k)] * r[k];
                    }
                    r[q] = s / a[q * (w + 1)];
                }
                for q in (0..size).rev() {
                    let mut s = r[q];
                    for k in q + 1..(q + w + 1).min(size) {
                        s -= a[k * (w + 1) + (k - q)] * r[k];
                    }
                    r[q] = s / a[q * (w + 1)];
                }
            }
            for (o, r) in rhs.iter_mut().enumerate() {
                for q in 0..size {
                    if let Some(p) = own[q] {
                        r[q] = if p == o { 1.0 } else { 0.0 };
                    }
                }
            }
            (rhs, v, h)
        };
        let caps = |(u, v, h): &(Vec<Vec<f64>>, Vec<f64>, Vec<f64>)| -> Vec<f64> {
            // Twice the energy of one with the other.
            let mut m = vec![0.0; n * n];
            for i in 0..n {
                for j in 0..n {
                    let mut s = 0.0;
                    for q in 0..nx * ny {
                        if q % ny + 1 < ny {
                            s += v[q] * (u[i][q] - u[i][q + 1]) * (u[j][q] - u[j][q + 1]);
                        }
                        if q + ny < nx * ny {
                            s += h[q] * (u[i][q] - u[i][q + ny]) * (u[j][q] - u[j][q + ny]);
                        }
                    }
                    m[i * n + j] = s * E0;
                }
            }
            m
        };
        let air = solve(1.0);
        let full = solve(self.er);
        // The current on each face of every conductor lies as the charge
        // does in air. Bars over each other carry it the same way.
        let (v, h) = (&air.1, &air.2);
        let u: Vec<f64> = (0..nx * ny)
            .map(|q| air.0.iter().map(|u| u[q]).sum())
            .collect();
        let (mut q1, mut sq) = (0.0, 0.0);
        for q in 0..nx * ny {
            let Some(o) = own[q] else { continue };
            let (i, j) = (q / ny, q % ny);
            let side = if i > 0 {
                h[q - ny] * (u[q] - u[q - ny])
            } else {
                0.0
            } + if i + 1 < nx {
                h[q] * (u[q] - u[q + ny])
            } else {
                0.0
            };
            let up = if j + 1 < ny {
                v[q] * (u[q] - u[q + 1])
            } else {
                0.0
            };
            let dn = if j > 0 {
                v[q - 1] * (u[q] - u[q - 1])
            } else {
                0.0
            };
            if o == 0 {
                q1 += side + up + dn;
            }
            let half = |a: &[f64], k: usize| {
                let lo = if k > 0 { a[k] - a[k - 1] } else { 0.0 };
                let hi = if k + 1 < a.len() {
                    a[k + 1] - a[k]
                } else {
                    0.0
                };
                (lo + hi) / 2.0
            };
            if i == 0 || i + 1 == nx {
                sq += side * side / half(&y, j);
            } else {
                let s = side / 2.0;
                sq += ((up + s).powi(2) + (dn + s).powi(2)) / half(&x, i);
            }
        }
        Section {
            c: caps(&full),
            air: caps(&air),
            r: sq / (q1 * q1) / n as f64 * 1e3,
        }
    }

    /// The bars as lines of a network.
    fn modes(&self, bars: &[Bar], ground: &[Bar]) -> Arc<Modes> {
        const COPPER: f64 = 5.8e7;
        let n = bars.len();
        let s = self.section(bars, ground);
        let sum = |v: &[f64]| v[..n].iter().sum::<f64>();
        let (cc, ca) = (sum(&s.c), sum(&s.air));
        let z = 1.0 / (C0 * (cc * ca).sqrt());
        let rs = (PI * 1e9 * 4e-7 * PI / COPPER).sqrt();
        // (How much of the field's energy is in the board.)
        let fill = if self.er > 1.0 {
            self.er * (cc - ca) / (cc * (self.er - 1.0))
        } else {
            0.0
        };
        Arc::new(Modes::new(
            n,
            &s.c,
            &s.air,
            self.tand * fill.clamp(0.0, 1.0),
            rs * s.r / (2.0 * z),
            self.rough,
        ))
    }

    fn mid(&self, upper: bool, w: f64) -> Bar {
        Bar {
            upper,
            x: [(self.a - w) / 2.0, (self.a + w) / 2.0],
        }
    }

    /// Impedance of one strip `w` wide in the channel's middle.
    pub fn impedance(&self, w: f64) -> f64 {
        let s = self.section(&[self.mid(true, w)], &[]);
        1.0 / (C0 * (s.c[0] * s.air[0]).sqrt())
    }

    /// The width for an impedance, mm.
    pub fn width(&self, z: f64) -> f64 {
        let (mut lo, mut hi) = (0.02, 0.95 * self.a);
        for _ in 0..24 {
            let m = (lo * hi).sqrt();
            if self.impedance(m) > z {
                lo = m;
            } else {
                hi = m;
            }
        }
        (lo * hi).sqrt()
    }

    /// From where on the empty channel is a waveguide, GHz.
    pub fn cutoff(&self) -> f64 {
        C0 / (2.0 * self.a * 1e6)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    /// The band; its order is the high-pass's (0 or 1: none), and `low` the
    /// low-pass's (0 or 1: none). Both odd.
    pub band: Band,
    pub low: usize,
    pub z0: f64,
    pub channel: Channel,
    /// Narrow strips, mm.
    pub thin: f64,
}

/// The lines it is made of.
#[derive(Clone, Debug)]
struct Kinds {
    /// The ports' line and the strips that overlap, alone.
    port: Arc<Modes>,
    wide: Arc<Modes>,
    /// Two of them, one over the other.
    both: Arc<Modes>,
    /// The low-pass's narrow line, and the strips to the wall.
    thin: Arc<Modes>,
    stub: Arc<Modes>,
    /// The ground each of those ends on, as wide as it is drawn.
    tab: Arc<Modes>,
    /// A patch over a bridge of ground.
    patch: Arc<Modes>,
}

#[derive(Clone, Debug)]
pub struct Suspended {
    pub spec: Spec,
    /// The channel as chosen.
    pub channel: Channel,
    /// Width of the ports' lines, the overlapping strips and the patches.
    pub port: f64,
    pub wide: f64,
    pub patch: f64,
    /// Between two overlaps, where the strip to the wall leaves.
    pub gap: f64,
    /// The overlaps, and the strips to the wall between them, mm.
    pub over: Vec<f64>,
    pub stubs: Vec<f64>,
    /// The low-pass: narrow line, patch, narrow line ...
    pub low: Vec<f64>,
    /// What the lines do not see at their ends, as so much more length, mm:
    /// of a narrow strip where it meets a wide one, a patch's edge, a strip
    /// to the wall where it leaves, an overlap; and
    /// last how much of the way to the wall the bridges under the patches
    /// count.
    pub ends: [f64; 5],
    /// What the high-pass's neighbours do past each other, from 3D solves:
    /// the capacitance from a strip's end over the gap to the next on its
    /// face, in so many widths of air; how much of two thin lines' coupling
    /// those to one wall have, and those to opposite walls; and how much of
    /// the gap's line counts.
    pub near: [f64; 4],
    pub miss: f64,
    kinds: Kinds,
}

/// A 3D solve of a filter: GHz, and S11 and S21 as sizes.
pub type Solved<'a> = (&'a Suspended, &'a [f64], &'a [[f64; 2]]);

/// `Suspended::ends`, the lengths over the housing's height, from 3D solves.
const ENDS: [f64; 5] = [0.040, 0.023, 0.094, 0.093, 0.78];

pub(crate) type M = [c64; 4];

pub(crate) fn times(a: M, b: M) -> M {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
    ]
}

/// A, B, C, D of a line.
pub(crate) fn along(m: &Modes, len: f64, f: f64, loss: bool) -> M {
    let (near, far) = m.y(len.max(1e-6), f, loss);
    from_y(near[0], far[0], near[0])
}

fn from_y(y11: c64, y21: c64, y22: c64) -> M {
    let k = c(-1.0, 0.0) / y21;
    [y22 * k, k, (y11 * y22 - y21 * y21) * k, y11 * k]
}

/// A two-port between nodes `i` and `i + 1` of `n`.
fn link(y: &mut [c64], n: usize, i: usize, m: M) {
    let v = c(-1.0, 0.0) / m[1];
    y[i * n + i] += m[3] / m[1];
    y[i * n + i + 1] += v;
    y[(i + 1) * n + i] += v;
    y[(i + 1) * n + i + 1] += m[0] / m[1];
}

/// From the first node to the last, nothing fed at the others.
fn ends_of(mut y: Vec<c64>, n: usize) -> M {
    for k in 1..n - 1 {
        for i in (0..1).chain(k + 1..n) {
            let t = y[i * n + k] / y[k * n + k];
            if t.norm_sqr() == 0.0 {
                continue;
            }
            for j in (0..1).chain(k + 1..n) {
                let v = y[k * n + j];
                y[i * n + j] -= t * v;
            }
        }
    }
    from_y(y[0], y[(n - 1) * n], y[n * n - 1])
}

fn inverse(mut a: Vec<c64>, n: usize) -> Vec<c64> {
    let mut b = vec![c(0.0, 0.0); n * n];
    for k in 0..n {
        b[k * n + k] = c(1.0, 0.0);
    }
    for k in 0..n {
        let d = a[k * n + k];
        for j in 0..n {
            a[k * n + j] /= d;
            b[k * n + j] /= d;
        }
        for i in (0..n).filter(|i| *i != k) {
            let t = a[i * n + k];
            for j in 0..n {
                let (p, q) = (a[k * n + j], b[k * n + j]);
                a[i * n + j] -= t * p;
                b[i * n + j] -= t * q;
            }
        }
    }
    b
}

/// From one strip to the other through the board, each open where the other
/// goes on.
fn across(m: &Modes, len: f64, f: f64, loss: bool) -> M {
    let (n, t) = m.y(len.max(1e-6), f, loss);
    // In: strip 0 at the near end. Out: strip 1 at the far one. Open: strip
    // 1 near, strip 0 far.
    let (a, b, d) = (n[3], t[2], n[0]);
    let det = a * d - b * b;
    let (p, q) = ([n[1], t[0]], [t[3], n[2]]);
    let cut = |u: [c64; 2], v: [c64; 2]| {
        (u[0] * (d * v[0] - b * v[1]) + u[1] * (a * v[1] - b * v[0])) / det
    };
    from_y(n[0] - cut(p, p), t[1] - cut(p, q), n[3] - cut(q, q))
}

/// The impedance from one port to the other of S11, S21, S22.
pub(crate) fn to_z(s: [c64; 3], z0: f64) -> c64 {
    let one = c(1.0, 0.0);
    ((one + s[0]) * (one + s[2]) - s[1] * s[1]) / (s[1] * c(2.0, 0.0)) * c(z0, 0.0)
}

pub(crate) fn to_s(m: M, z0: f64) -> [c64; 2] {
    let (b, cc) = (m[1] / c(z0, 0.0), m[2] * c(z0, 0.0));
    let d = m[0] + b + cc + m[3];
    [(m[0] + b - cc - m[3]) / d, c(2.0, 0.0) / d]
}

impl Suspended {
    pub fn design(spec: Spec) -> Result<Suspended, String> {
        let b = spec.band;
        let high = b.order >= 2;
        let odd = |n: usize| if n < 2 { 0 } else { n.max(3) | 1 };
        let (nh, nl) = (odd(b.order), odd(spec.low));
        if nh + nl == 0 {
            return Err("Give the high-pass or the low-pass an order.".into());
        }
        if (high && b.lo <= 0.0) || (nl > 0 && b.hi <= 0.0) || (nh * nl > 0 && b.hi < 1.4 * b.lo) {
            return Err("The band must be positive, its upper edge 1.4 times the lower one at least: a narrower one is for coupled strips.".into());
        }
        let ch = spec.channel;
        if !(ch.d > 0.0 && ch.b > 2.0 * ch.d && ch.er >= 1.0 && spec.thin > 0.0) {
            return Err("The board must be thinner than half the housing's height.".into());
        }
        let z0 = spec.z0;
        let g = |n: usize| b.shape.g(n);
        let (wl, wh) = (2e9 * PI * b.lo, 2e9 * PI * b.hi);
        // Sizes to start from. A strip's width: overlaps about square.
        let series: Vec<f64> = (0..nh.div_ceil(2))
            .map(|i| 1.0 / (wl * z0 * g(nh)[2 * i + 1]))
            .collect();
        let shunt: Vec<f64> = (0..nh / 2).map(|i| z0 / (wl * g(nh)[2 * i + 2])).collect();
        let plate = E0 * ch.er / (ch.d * 1e-3);
        let side = |f: f64| ((f / plate).sqrt() * 1e4).round() / 10.0;
        let most = |v: &[f64]| v.iter().copied().fold(0.0, f64::max);
        let wide = if nh > 0 { side(most(&series)) } else { 0.0 };
        let pads: Vec<f64> = (0..nl / 2).map(|i| g(nl)[2 * i + 2] / (wh * z0)).collect();
        let patch = if nl > 0 { side(most(&pads)) } else { 0.0 };
        // A narrow strip in a wide channel: as over two planes.
        let per = |w: f64| {
            let z = 60.0 * (8.0 * ch.b / (PI * w)).ln().max(1.0);
            z / C0
        };
        let gap = (2.0 * spec.thin + 0.6f64).max(0.8);
        let mut stubs: Vec<f64> = shunt.iter().map(|l| l / per(spec.thin) * 1e3).collect();
        let mut p = Suspended {
            spec,
            channel: ch,
            port: 0.0,
            wide,
            patch,
            gap,
            over: series.iter().map(|f| f / plate / wide * 1e6).collect(),
            stubs: stubs.clone(),
            low: (0..nl)
                .map(|i| {
                    if i % 2 == 0 {
                        g(nl)[i + 1] * z0 / wh / per(spec.thin) * 1e3
                    } else {
                        pads[i / 2] / plate / patch * 1e6
                    }
                })
                .collect(),
            ends: std::array::from_fn(|i| ENDS[i] * if i < 4 { ch.b } else { 1.0 }),
            near: [0.0, 0.0, 0.0, 1.0],
            miss: 0.0,
            kinds: Kinds {
                port: Arc::new(Modes::none()),
                wide: Arc::new(Modes::none()),
                both: Arc::new(Modes::none()),
                thin: Arc::new(Modes::none()),
                stub: Arc::new(Modes::none()),
                tab: Arc::new(Modes::none()),
                patch: Arc::new(Modes::none()),
            },
        };
        // Less what the ends add.
        let e = p.ends;
        let less = |v: &mut f64, by: f64| *v = (*v - by).max(0.3 * *v);
        p.over.iter_mut().for_each(|v| less(v, e[3]));
        p.stubs.iter_mut().for_each(|v| less(v, e[2]));
        for (i, v) in p.low.iter_mut().enumerate() {
            less(v, 2.0 * e[i % 2]);
        }
        for round in 0..2 {
            let width = p.channel.a;
            let reach = if nh > 0 {
                wide + 2.0 * most(&stubs)
            } else {
                2.5 * patch
            };
            if ch.a <= 0.0 {
                // Once wide enough it stays: another width is another filter.
                let least = (reach + 1.0).max(1.6 * wide.max(patch));
                p.channel.a = p.channel.a.max((least * 2.0).ceil() / 2.0);
            } else if round == 1 && reach > ch.a {
                return Err(format!(
                    "The strips to the wall need a channel {reach:.1} mm wide."
                ));
            }
            if round == 0 {
                // The ground a strip ends on takes some of its inductance.
                let room = (p.channel.a - wide) / 2.0;
                let k = per(2.0 * p.half_tab()) / per(spec.thin);
                for v in &mut p.stubs {
                    *v = ((*v - k * room) / (1.0 - k)).clamp(0.1 * room, 0.9 * room);
                }
            }
            let was = p.clone();
            p.lay();
            if let Err(e) = p.tune(nh, nl) {
                // In the same channel the first round's stand.
                if round == 0 || width != p.channel.a {
                    return Err(e);
                }
                p = was;
            }
            stubs.clone_from(&p.stubs);
        }
        Ok(p)
    }

    /// The lines of the present widths.
    fn lay(&mut self) {
        let h = &self.channel;
        self.port = h.width(self.spec.z0);
        let none = || Arc::new(Modes::none());
        let one = |w: f64| h.modes(&[h.mid(true, w)], &[]);
        let floor = Bar {
            upper: false,
            x: [0.0, h.a],
        };
        // A strip to the wall runs across: no side walls near it.
        let across = Channel { a: 6.0 * h.b, ..*h };
        let thin = self.spec.thin;
        self.kinds = Kinds {
            port: one(self.port),
            wide: if self.wide > 0.0 {
                one(self.wide)
            } else {
                none()
            },
            both: if self.wide > 0.0 {
                h.modes(&[h.mid(true, self.wide), h.mid(false, self.wide)], &[])
            } else {
                none()
            },
            thin: one(thin),
            stub: across.modes(&[across.mid(true, thin)], &[]),
            tab: across.modes(&[across.mid(true, 2.0 * self.half_tab())], &[]),
            patch: if self.patch > 0.0 {
                h.modes(&[h.mid(true, self.patch)], &[floor])
            } else {
                none()
            },
        };
    }

    /// With other strips that overlap, as large overlaps as before.
    pub(crate) fn stripped(mut self, wide: f64) -> Suspended {
        let k = self.wide / wide;
        self.over.iter_mut().for_each(|l| *l *= k);
        self.wide = wide;
        self.lay();
        self
    }

    /// Half the width of the ground a strip to the wall ends on, mm.
    fn half_tab(&self) -> f64 {
        (self.gap / 2.0).max(1.0)
    }

    pub(crate) fn high_pass(&self, f: f64, loss: bool) -> M {
        let k = &self.kinds;
        // Nodes: either end, and each place where a strip to the wall leaves.
        let n = self.over.len() + 1;
        if n == 1 {
            return [c(1.0, 0.0), c(0.0, 0.0), c(0.0, 0.0), c(1.0, 0.0)];
        }
        let mut y = vec![c(0.0, 0.0); n * n];
        let half = along(&k.wide, self.gap / 2.0 * self.near[3], f, loss);
        let mut walls = Vec::new();
        for (i, l) in self.over.iter().enumerate() {
            let mut m = across(&k.both, l + self.ends[3], f, loss);
            if i > 0 {
                m = times(half, m);
            }
            if i < self.stubs.len() {
                m = times(m, half);
            }
            link(&mut y, n, i, m);
            if let Some(s) = self.stubs.get(i) {
                // On to the wall over its ground, which is a line as well.
                let t = (self.channel.a - self.wide) / 2.0 - s;
                let w = along(&k.stub, s + self.ends[2], f, loss);
                let w = times(w, along(&k.tab, t, f, loss));
                walls.push(w[1] / w[3]);
                let by = c(0.0, 2e9 * PI * f * E0 * 1e-3 * self.wide * self.near[0]);
                for (p, q, v) in [(0, 0, by), (2, 2, by), (0, 2, -by), (2, 0, -by)] {
                    y[(i + p) * n + i + q] += v;
                }
            }
        }
        // The strips to the walls feel each other's current: those to the
        // same wall, and a little those to either.
        let (h, p) = (&self.channel, walls.len());
        let mut z = vec![c(0.0, 0.0); p * p];
        for i in 0..p {
            z[i * p + i] = walls[i];
            for j in i + 1..p {
                let apart: f64 = self.over[i + 1..=j].iter().map(|l| l + self.gap).sum();
                let m = 1.0 / (PI * apart / (2.0 * h.b)).tanh();
                let by = self.near[if (j - i) % 2 == 0 { 1 } else { 2 }];
                let v = 2e9 * PI * f * 2e-7 * m.ln() * (h.a - self.wide) / 2.0 * 1e-3 * by;
                z[i * p + j] = c(0.0, v);
                z[j * p + i] = c(0.0, v);
            }
        }
        let g = inverse(z, p);
        for i in 0..p {
            for j in 0..p {
                y[(i + 1) * n + j + 1] += g[i * p + j];
            }
        }
        ends_of(y, n)
    }

    pub(crate) fn low_pass(&self, f: f64, loss: bool) -> M {
        let k = &self.kinds;
        let e = &self.ends;
        let one = [c(1.0, 0.0), c(0.0, 0.0), c(0.0, 0.0), c(1.0, 0.0)];
        if self.low.is_empty() {
            return one;
        }
        (self.low.iter().enumerate()).fold(one, |m, (i, l)| {
            if i % 2 == 0 {
                return times(m, along(&k.thin, l + 2.0 * e[0], f, loss));
            }
            // The bridge under a patch is a strip to either wall itself, as
            // between two planes: a small inductance both ends share.
            let h = &self.channel;
            let z = 94.2 * h.b / (l + 0.441 * h.b);
            let x = 2e6 * PI * f * z / C0 * (h.a / 2.0 * e[4]) / 2.0;
            let q = along(&k.patch, l + 2.0 * e[1], f, loss);
            let y = q[2] * c(0.0, x);
            let k = c(1.0, 0.0) / (c(1.0, 0.0) + y);
            let (a, b, d) = ((q[0] + y) * k, q[2] * k, (q[3] + y) * k);
            times(m, [a, (a * d - c(1.0, 0.0)) / b, b, d])
        })
    }

    /// S11 and S21 at `f` GHz, between the ports' lines.
    pub fn s(&self, f: f64, loss: bool) -> [c64; 2] {
        let lead = along(&self.kinds.port, self.lead(), f, loss);
        let mut m = times(lead, self.high_pass(f, loss));
        if !self.over.is_empty() && !self.low.is_empty() {
            m = times(m, lead);
        }
        m = times(m, self.low_pass(f, loss));
        to_s(times(m, lead), self.spec.z0)
    }

    /// A port's line as a piece of the network.
    pub(crate) fn lead_line(&self, f: f64, loss: bool) -> M {
        along(&self.kinds.port, self.lead(), f, loss)
    }

    /// So many mm of a port's line.
    pub(crate) fn run_of_line(&self, mm: f64, f: f64, loss: bool) -> M {
        along(&self.kinds.port, mm, f, loss)
    }

    /// The ports' lines, and the one between the two filters, mm.
    pub fn lead(&self) -> f64 {
        1.5
    }

    pub fn response(&self, f: &[f64]) -> Vec<[f64; 2]> {
        (f.iter())
            .map(|f| self.s(*f, true).map(|v| 20.0 * v.norm().max(1e-9).log10()))
            .collect()
    }

    /// The sizes of S11 and S21 of the two prototypes together.
    pub fn ideal(&self, f: f64) -> [f64; 2] {
        let b = self.spec.band;
        let one = |n: usize, w: f64| {
            if n < 2 {
                1.0
            } else {
                10f64.powf(-b.shape.loss_db(n, w) / 10.0)
            }
        };
        let hp = one(
            self.over.len() + self.stubs.len(),
            if b.lo > 0.0 { b.lo / f } else { 0.0 },
        );
        let t = hp * one(self.low.len(), if b.hi > 0.0 { f / b.hi } else { 0.0 });
        [(1.0 - t).max(0.0).sqrt(), t.sqrt()]
    }

    fn tune(&mut self, nh: usize, nl: usize) -> Result<(), String> {
        let b = self.spec.band;
        let z0 = self.spec.z0;
        let grid = |a: f64, z: f64, n: usize| -> Vec<f64> {
            (0..n)
                .map(|i| a * (z / a).powf(i as f64 / (n - 1) as f64))
                .collect()
        };
        let one = |n: usize, w: f64| -> [f64; 2] {
            let t = 10f64.powf(-b.shape.loss_db(n, w) / 10.0);
            [(1.0 - t).max(0.0).sqrt(), t.sqrt()]
        };
        // Each on its own first, the same from both ends.
        for v in [&mut self.over, &mut self.stubs, &mut self.low] {
            let n = v.len();
            for i in 0..n / 2 {
                let m = (v[i] * v[n - 1 - i]).sqrt();
                (v[i], v[n - 1 - i]) = (m, m);
            }
        }
        if nh > 0 {
            let f = grid(0.7 * b.lo, 2.2 * b.lo, 90);
            let base = self.clone();
            let (m, k) = (base.over.len(), base.over.len().div_ceil(2));
            let q = base.stubs.len();
            let set = |x: &[f64]| {
                let mut p = base.clone();
                for i in 0..m {
                    p.over[i] *= x[i.min(m - 1 - i)].exp();
                }
                for i in 0..q {
                    p.stubs[i] *= x[k + i.min(q - 1 - i)].exp();
                }
                p
            };
            let off = |x: &[f64]| -> Vec<f64> {
                let p = set(x);
                (f.iter())
                    .flat_map(|f| {
                        let s = to_s(p.high_pass(*f, false), z0);
                        let w = one(nh, b.lo / f);
                        [s[0].norm() - w[0], s[1].norm() - w[1]]
                    })
                    .collect()
            };
            let (x, _) = descend(vec![0.0; k + q.div_ceil(2)], off, |_| 0.15, 80);
            *self = set(&x);
        }
        if nl > 0 {
            let f = grid(0.3 * b.hi, 1.5 * b.hi, 90);
            let base = self.clone();
            let set = |x: &[f64]| {
                let mut p = base.clone();
                for i in 0..nl {
                    p.low[i] *= x[i.min(nl - 1 - i)].exp();
                }
                p
            };
            let off = |x: &[f64]| -> Vec<f64> {
                let p = set(x);
                (f.iter())
                    .flat_map(|f| {
                        let s = to_s(p.low_pass(*f, false), z0);
                        let w = one(nl, f / b.hi);
                        [s[0].norm() - w[0], s[1].norm() - w[1]]
                    })
                    .collect()
            };
            let (x, _) = descend(vec![0.0; nl.div_ceil(2)], off, |_| 0.15, 80);
            *self = set(&x);
        }
        // (From nothing a length does not come back.)
        let least = 2.0 * self.spec.thin;
        let all = self.over.iter_mut().chain(&mut self.stubs);
        all.chain(&mut self.low).for_each(|v| *v = v.max(least));
        // Then the whole: the least reflection in the band, the skirts kept.
        let (lo, hi) = (
            if nh > 0 { b.lo } else { 0.05 * b.hi },
            if nl > 0 { b.hi } else { 2.0 * b.lo },
        );
        let f: Vec<f64> = (0..=70)
            .map(|i| lo + (hi - lo) * f64::from(i) / 70.0)
            .collect();
        let mut out = Vec::new();
        if nh > 0 {
            out.extend(grid(0.75 * lo, 0.985 * lo, 14));
        }
        if nl > 0 {
            out.extend(grid(1.015 * hi, 1.35 * hi, 14));
        }
        let want: Vec<f64> = out.iter().map(|f| self.ideal(*f)[1]).collect();
        let most = one(3, 1.0)[0].max(0.03);
        let base = self.clone();
        let (m, q) = (base.over.len(), base.stubs.len());
        let set = |x: &[f64]| {
            let mut p = base.clone();
            for (k, v) in (p.over.iter_mut())
                .chain(p.stubs.iter_mut())
                .chain(p.low.iter_mut())
                .enumerate()
            {
                *v *= x[k].exp();
            }
            p
        };
        let off = |x: &[f64]| -> Vec<f64> {
            let p = set(x);
            let mut r: Vec<f64> = (f.iter())
                .map(|f| (p.s(*f, false)[0].norm() / most).powi(2) * 0.3)
                .collect();
            r.extend(
                out.iter()
                    .zip(&want)
                    .map(|(f, w)| 6.0 * (p.s(*f, false)[1].norm() - w)),
            );
            // Nothing shorter than can be drawn.
            r.extend(
                (p.over.iter().chain(&p.stubs).chain(&p.low))
                    .map(|v| 2.0 * (least / v).ln().max(0.0)),
            );
            // And room left for the ground each strip to the wall ends on.
            let room = (p.channel.a - p.wide) / 2.0 - least;
            r.extend(p.stubs.iter().map(|v| (v / room).ln().max(0.0) * 2.0));
            r
        };
        let (x, _) = descend(vec![0.0; m + q + nl], off, |_| 0.05, 60);
        *self = set(&x);
        self.miss = (f.iter())
            .map(|f| (self.s(*f, false)[0].norm() - most).max(0.0))
            .chain(
                out.iter()
                    .zip(&want)
                    .map(|(f, w)| (self.s(*f, false)[1].norm() - w).abs()),
            )
            .map(|v| v * v)
            .sum::<f64>()
            .sqrt()
            / ((f.len() + out.len()) as f64).sqrt();
        let all = || self.over.iter().chain(&self.stubs).chain(&self.low);
        if !self.miss.is_finite() || all().any(|v| !v.is_finite() || *v < 0.02 || *v > 300.0) {
            return Err("No dimensions found for this filter: try a thinner board, another order or a higher housing.".into());
        }
        Ok(())
    }

    /// Its `ends` from 3D solves: S11 and S21 as sizes, at so many GHz. And
    /// what is left between the two.
    pub fn learn(&self, runs: &[Solved]) -> ([f64; 5], f64) {
        let off = |x: &[f64]| -> Vec<f64> {
            (runs.iter())
                .flat_map(|(p, f, s)| {
                    let mut p = (*p).clone();
                    for (e, x) in p.ends.iter_mut().zip(x) {
                        *e = *x;
                    }
                    (f.iter().zip(*s))
                        .flat_map(|(f, s)| {
                            let n = p.s(*f, true);
                            [n[0].norm() - s[0], n[1].norm() - s[1]]
                        })
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        let (x, r) = descend(self.ends.to_vec(), off, |_| 0.1 * self.channel.b, 80);
        let miss = (r.iter().map(|v| v * v).sum::<f64>() / r.len() as f64).sqrt();
        (std::array::from_fn(|i| x[i]), miss)
    }

    /// The next copper to try after 3D solves of earlier ones.
    pub fn corrected(&self, runs: &[Solved]) -> Suspended {
        let mut p = self.clone();
        let miss;
        (p.ends, miss) = self.learn(runs);
        if let (Some(last), true) = (runs.last(), miss > 0.03) {
            // Five lengths for all of them do not tell it: each its own.
            let (q, left) = self.each(last);
            if left < 0.6 * miss {
                return q;
            }
        }
        match p.tune(p.over.len() + p.stubs.len(), p.low.len()) {
            Ok(()) => p,
            Err(_) => self.clone(),
        }
    }

    /// This filter with other lengths, as an earlier round's copper has them:
    /// every overlap, strip to the wall and the low-pass's, as listed.
    pub fn built(&self, sizes: &[f64]) -> Option<Suspended> {
        let mut p = self.clone();
        let mut left = sizes.iter();
        for l in (p.over.iter_mut()).chain(&mut p.stubs).chain(&mut p.low) {
            *l = *left.next().filter(|l| **l > 0.0)?;
        }
        left.next().is_none().then_some(p)
    }

    /// Longer by `x`: a value for a strip and its image from the other end,
    /// the overlaps', the strips' to the wall, the low-pass's; mm.
    fn longer(&self, x: &[f64]) -> Suspended {
        let mut p = self.clone();
        let mut at = 0;
        for v in [&mut p.over, &mut p.stubs, &mut p.low] {
            let n = v.len();
            for (i, l) in v.iter_mut().enumerate() {
                *l = (*l + x[at + i.min(n - 1 - i)]).max(0.1);
            }
            at += n.div_ceil(2);
        }
        p
    }

    /// How much longer than drawn each strip acts by one solve; and this
    /// copper (its response the wanted one) made shorter by that. With what
    /// is left between the two.
    fn each(&self, (of, f, s): &Solved) -> (Suspended, f64) {
        let own: Vec<f64> = [&of.over, &of.stubs, &of.low]
            .iter()
            .flat_map(|v| v[..v.len().div_ceil(2)].to_vec())
            .collect();
        let high = (of.over.len().div_ceil(2)) + of.stubs.len().div_ceil(2);
        let points = f.len() as f64;
        let off = |x: &[f64]| -> Vec<f64> {
            let p = of.longer(x);
            let seen = f.iter().zip(*s).flat_map(|(f, s)| {
                let n = p.s(*f, true);
                [n[0].norm() - s[0], n[1].norm() - s[1]]
            });
            // Little for what little shows.
            let held = (x.iter().zip(&own)).map(|(x, l)| 0.02 * points.sqrt() * x / l.max(1.0));
            seen.chain(held).collect()
        };
        // Both edges may be off by more than a ripple: many places to start.
        let starts: Vec<Vec<f64>> = (-3..=3)
            .flat_map(|a| (-3..=3).map(move |b| [a, b].map(|v| 0.06 * f64::from(v))))
            .map(|k| {
                (own.iter().enumerate())
                    .map(|(i, l)| l * k[usize::from(i >= high)])
                    .collect()
            })
            .collect();
        let found = crate::reflectless::at_once(&starts, &|x: &Vec<f64>| {
            descend(x.clone(), off, |k| 0.1 * own[k].max(0.5), 40)
        });
        let sum = |r: &[f64]| r.iter().map(|v| v * v).sum::<f64>();
        let best = (found.into_iter()).min_by(|a, b| sum(&a.1).total_cmp(&sum(&b.1)));
        let Some((x, r)) = best else {
            return (self.clone(), f64::MAX);
        };
        let left = (sum(&r[..2 * f.len()]) / (2.0 * points)).sqrt();
        let less: Vec<f64> = x.iter().map(|x| -x).collect();
        let mut p = self.longer(&less);
        p.miss = left;
        (p, left)
    }

    /// The copper: rectangles from the housing's corner, whether each is on
    /// the upper face, and whether it is ground. And the whole length, mm.
    pub fn copper(&self) -> (Vec<(Rect, bool, bool)>, f64) {
        let mut v = Vec::new();
        let y = self.channel.a / 2.0;
        let mut bar = |x0: f64, x1: f64, w: f64, up: bool| {
            v.push(([x0, y - w / 2.0, x1, y + w / 2.0], up, false));
        };
        let (mut x, mut up) = (self.lead(), true);
        bar(0.0, x, self.port, up);
        let mut grounds = Vec::new();
        let m = self.over.len();
        for (i, l) in self.over.iter().enumerate() {
            // The strip that comes ends with the overlap, the one that goes
            // on begins with it and lasts to the next one's end.
            if i == 0 {
                bar(x, x + l, self.wide, up);
            }
            let on = if i + 1 < m {
                l + self.gap + self.over[i + 1]
            } else {
                *l
            };
            bar(x, x + on, self.wide, !up);
            up = !up;
            x += l;
            if let Some(s) = self.stubs.get(i) {
                let (c, t) = (x + self.gap / 2.0, self.spec.thin / 2.0);
                let to = self.wide / 2.0 + s;
                let half = self.half_tab();
                // Turn about: neighbours leave to opposite walls.
                let (a, g) = if i % 2 == 0 {
                    ([y + self.wide / 2.0, y + to], [y + to, 2.0 * y])
                } else {
                    ([y - to, y - self.wide / 2.0], [0.0, y - to])
                };
                grounds.push(([c - t, a[0], c + t, a[1]], up, false));
                grounds.push(([c - half, g[0], c + half, g[1]], up, true));
                x += self.gap;
            }
        }
        if m > 0 {
            bar(x, x + self.lead(), self.port, up);
            x += self.lead();
        }
        for (i, l) in self.low.iter().enumerate() {
            if i % 2 == 0 {
                bar(x, x + l, self.spec.thin, up);
            } else {
                bar(x, x + l, self.patch, up);
                grounds.push(([x, 0.0, x + l, 2.0 * y], !up, true));
            }
            x += l;
        }
        if !self.low.is_empty() {
            bar(x, x + self.lead(), self.port, up);
            x += self.lead();
        }
        v.extend(grounds);
        (v, x)
    }

    /// Each piece's net: what hangs together on one face, 0 with the housing.
    pub(crate) fn nets(&self, copper: &[(Rect, bool, bool)]) -> Vec<u32> {
        // What hangs together on one face is one net.
        let mut net = vec![0u32; copper.len()];
        let meet = |a: &Rect, b: &Rect| {
            let e = 1e-6;
            a[0] <= b[2] + e && b[0] <= a[2] + e && a[1] <= b[3] + e && b[1] <= a[3] + e
        };
        let mut next = 0;
        for i in 0..copper.len() {
            if copper[i].2 || net[i] > 0 {
                continue;
            }
            next += 1;
            let mut todo = vec![i];
            while let Some(k) = todo.pop() {
                net[k] = next;
                for (j, q) in copper.iter().enumerate() {
                    if !q.2 && net[j] == 0 && q.1 == copper[k].1 && meet(&q.0, &copper[k].0) {
                        todo.push(j);
                    }
                }
            }
        }
        // A strip that a narrow one joins to the wall is ground itself.
        for i in 0..copper.len() {
            let to = (0..copper.len()).find(|&j| {
                copper[i].2 && net[j] > 0 && copper[j].1 == copper[i].1 && {
                    meet(&copper[i].0, &copper[j].0)
                }
            });
            if let Some(n) = to.map(|j| net[j]) {
                for v in &mut net {
                    if *v == n {
                        *v = 0;
                    }
                }
            }
        }
        net
    }

    /// The channel with its board and strips, a wave port at either end.
    pub fn model(&self) -> crate::fem3d::Model {
        use crate::fem3d::{Copper, Mode, Model, Port, Wall};
        const MM: f64 = 1e-3;
        let h = &self.channel;
        let (copper, long) = self.copper();
        let (y0, y1) = ((h.b - h.d) / 2.0, (h.b + h.d) / 2.0);
        let net = self.nets(&copper);
        let end = |high: bool| {
            let at = if high { long } else { 0.0 };
            (copper.iter().zip(&net))
                .find(|((r, _, g), _)| !g && ((r[0] - at).abs() < 1e-6 || (r[2] - at).abs() < 1e-6))
                .map_or(1, |n| *n.1)
        };
        let port = |high: bool| Port {
            name: if high { "P2" } else { "P1" }.into(),
            axis: 0,
            high,
            lo: [0.0; 2],
            hi: [h.a * MM, h.b * MM],
            mode: Mode::Tem { signal: end(high) },
            deembed: 0.0,
            passive: false,
        };
        Model {
            spec_ghz: None,
            lo: [0.0; 3],
            hi: [long * MM, h.a * MM, h.b * MM],
            walls: [Wall::Pec; 6],
            er: 1.0,
            solids: vec![crate::antenna::dbox(
                [0.0, 0.0, y0],
                [long, h.a, y1],
                h.er,
                h.tand,
            )],
            sheets: (copper.iter().zip(&net))
                .map(|((r, up, _), n)| {
                    crate::antenna::sheet(
                        if *up { y1 } else { y0 },
                        &[[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]],
                        *n,
                    )
                })
                .collect(),
            ports: vec![port(false), port(true)],
            copper: Some(Copper {
                rough_um: h.rough,
                sigma: crate::filter_line::COPPER,
                walls: [false, false, true, true, true, true],
            }),
            lumped: Vec::new(),
        }
    }

    /// The board: its two faces, cut to the housing's inside.
    pub fn to_board(&self) -> crate::Board {
        use crate::{Board, LayerKind, LayerRef, Length, Net, Point, Polygon, StackLayer};
        let mm = Length::from_mm;
        let h = &self.channel;
        let (copper, long) = self.copper();
        let around = |r: &Rect| -> Vec<Point> {
            [[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]]
                .iter()
                .map(|p| Point {
                    x: mm(p[0]),
                    y: mm(p[1]),
                })
                .collect()
        };
        let layer = |name: &str, kind, t: f64| StackLayer {
            name: name.into(),
            altium_id: None,
            kind,
            thickness: mm(t),
            dielectric_constant: (kind == LayerKind::Dielectric).then_some(h.er),
            loss_tangent: (kind == LayerKind::Dielectric).then_some(h.tand),
            roughness_um: (kind == LayerKind::Copper && h.rough > 0.0).then_some(h.rough),
            material: None,
            spec_ghz: None,
            etch_factor: None,
        };
        let mut b = Board::default();
        b.stackup.layers = vec![
            layer("Upper face", LayerKind::Copper, THICK),
            layer("Core", LayerKind::Dielectric, h.d),
            layer("Lower face", LayerKind::Copper, THICK),
        ];
        b.geometry.outline = around(&[0.0, 0.0, long, h.a]);
        let net = self.nets(&copper);
        let most = net.iter().copied().max().unwrap_or(0);
        for i in 0..=most {
            b.nets.push(Net {
                name: if i == 0 {
                    "GND".into()
                } else {
                    format!("STRIP{i}")
                },
                ..Default::default()
            });
        }
        for ((r, up, _), n) in copper.iter().zip(&net) {
            b.geometry.polygons.push(Polygon {
                layer: LayerRef::Copper(if *up { 0 } else { 1 }),
                net: Some(*n),
                outline: around(r),
                holes: vec![],
                pour: None,
                component: None,
                teardrop: false,
            });
        }
        crate::connectivity::analyse(&mut b);
        b.rules = crate::rules::filled(&b);
        b
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.miss > 0.05 {
            v.push("The best dimensions still miss the response asked for.".into());
        }
        v.push(format!(
            "The housing itself lets waves through from {:.1} GHz on: the stopband is sure up to there.",
            self.channel.cutoff()
        ));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::Shape;

    const CH: Channel = Channel {
        a: 10.0,
        b: 3.0,
        d: 0.127,
        er: 2.2,
        tand: 0.0009,
        rough: 0.0,
    };

    /// A thin strip midway between two planes in air: the known impedance;
    /// two through a board: the plates' capacitance and some fringe.
    #[test]
    fn sections_are_right() {
        let air = Channel {
            a: 20.0,
            er: 1.0,
            d: 0.02,
            ..CH
        };
        // Cohn: k = tanh(pi w / 2 b); w = 1.5, b = 3.
        let z = air.impedance(1.5);
        let k: f64 = (PI * 1.5 / 6.0).tanh();
        let kk = |k: f64| {
            let (mut a, mut b) = (1.0, (1.0 - k * k).sqrt());
            for _ in 0..12 {
                (a, b) = ((a + b) / 2.0, (a * b).sqrt());
            }
            PI / (2.0 * a)
        };
        let want = 30.0 * PI * kk((1.0 - k * k).sqrt()) / kk(k);
        assert!((z / want - 1.0).abs() < 0.02, "{z} {want}");
        let s = CH.section(&[CH.mid(true, 2.5), CH.mid(false, 2.5)], &[]);
        let plates = E0 * 2.2 * 2.5 / 0.127;
        assert!(
            (-s.c[1] / plates - 1.06).abs() < 0.06,
            "{}",
            -s.c[1] / plates
        );
    }

    #[test]
    fn a_wide_band_passes_and_the_rest_does_not() {
        let p = Suspended::design(Spec {
            band: Band {
                shape: Shape::Chebyshev(0.05),
                order: 9,
                lo: 1.8,
                hi: 4.3,
            },
            low: 9,
            z0: 50.0,
            channel: Channel { a: 0.0, ..CH },
            thin: 0.2,
        })
        .unwrap();
        for i in 0..=30 {
            let f = 1.85 + 2.4 * f64::from(i) / 30.0;
            assert!(p.s(f, false)[0].norm() < 0.18, "{f} {:?}", p.s(f, false));
        }
        for f in [1.0, 1.2, 6.2, 8.0] {
            assert!(p.s(f, true)[1].norm() < 0.01, "{f}");
        }
    }
}

#[cfg(test)]
mod against {
    use super::*;

    /// A tee's parts from its 3D solve: a series arm (nH) and the shunt
    /// one (pF), against the network's.
    #[test]
    #[ignore]
    fn tee_parts() {
        let v = |k: &str, d: f64| std::env::var(k).map_or(d, |v| v.parse().unwrap());
        let mut p = Suspended::design(Spec {
            band: Band {
                order: 0,
                lo: 1.0,
                hi: 4.3,
                shape: crate::filter::Shape::Chebyshev(0.05),
            },
            low: 3,
            z0: 50.0,
            channel: Channel {
                a: 0.0,
                b: 3.0,
                d: 0.127,
                er: 2.2,
                tand: 9e-4,
                rough: 0.0,
            },
            thin: 0.2,
        })
        .unwrap();
        let (l, c0) = (v("L", 2.0), v("P", 2.0));
        p.low = vec![l, c0, l];
        p.ends = [0.0; 5];
        let f = vec![0.5, 2.0, 4.0, 6.0];
        let set = crate::fem3d::Setup {
            max_unknowns: 120_000,
            sweep: f.clone(),
            ..Default::default()
        };
        let sol = crate::fem3d::solve(&p.model(), &set, |_| true).unwrap();
        for (i, f) in sol.f.iter().enumerate() {
            let show = |s: [c64; 2]| {
                let w = 2e9 * PI * f;
                let d = s[1] * c(2.0, 0.0);
                let a = (c(1.0, 0.0) - s[0] * s[0] + s[1] * s[1]) / d;
                let one = c(1.0, 0.0);
                let cc = ((one - s[0]) * (one - s[0]) - s[1] * s[1]) / d / c(50.0, 0.0);
                (((a - one) / cc).im / w * 1e9, cc.im / w * 1e12)
            };
            let q = |k: usize| c(sol.s[i][k].re, sol.s[i][k].im);
            println!(
                "{f}: 3D {:.3?} network {:.3?}",
                show([q(0), q(2)]),
                show(p.s(*f, false))
            );
        }
    }

    /// A solve of a filter whose strips all act a little longer, each its
    /// own way, gives them back.
    #[test]
    fn each_strip_learns_its_own() {
        let p = Suspended::design(Spec {
            band: Band {
                shape: crate::filter::Shape::Chebyshev(0.05),
                order: 7,
                lo: 1.8,
                hi: 4.2,
            },
            low: 7,
            z0: 50.0,
            channel: Channel {
                a: 0.0,
                b: 3.0,
                d: 0.127,
                er: 2.2,
                tand: 9e-4,
                rough: 0.0,
            },
            thin: 0.2,
        })
        .unwrap();
        let x = [0.2, 0.05, 0.1, 0.15, 0.1, 0.02, 0.3, 0.1];
        let real = p.longer(&x);
        let f: Vec<f64> = (0..100).map(|i| 1.2 + 0.04 * f64::from(i)).collect();
        let s: Vec<[f64; 2]> = (f.iter())
            .map(|f| real.s(*f, true))
            .map(|s| [s[0].norm(), s[1].norm()])
            .collect();
        let (q, left) = p.each(&(&p, &f, &s));
        assert!(left < 0.01, "{left}");
        let now = q.longer(&x);
        for f in &f {
            let d = now.s(*f, true)[0].norm() - p.s(*f, true)[0].norm();
            assert!(d.abs() < 0.06, "{f}: {d}");
        }
        // Sizes given by hand are the same copper.
        let sizes = [&real.over[..], &real.stubs, &real.low].concat();
        let same = p.built(&sizes).unwrap();
        assert_eq!((&same.over, &same.low), (&real.over, &real.low));
        assert!(p.built(&sizes[1..]).is_none());
    }

    /// `F=` the log of `trace filter suspended ... rounds=3`, `HFSS=` its .s2p.
    #[test]
    #[ignore]
    fn from_hfss() {
        let e = |k: &str| std::env::var(k).unwrap();
        let mut a = crate::filter_any::Ask::new(crate::filter_any::Family::Suspended);
        (a.band.lo, a.band.hi, a.band.order, a.low) = (1.77, 4.3, 13, 11);
        a.band.shape = crate::filter::Shape::Chebyshev(0.05);
        let crate::filter_any::Made::Suspended(mut p) = crate::filter_any::design(&a).unwrap()
        else {
            panic!()
        };
        let good = p.clone();
        let t = std::fs::read_to_string(e("F")).unwrap();
        let part = t.split("corrected, round 3").nth(1).unwrap();
        let get = |what: &str| -> Vec<f64> {
            (part.lines())
                .filter_map(|l| l.trim().strip_prefix(what))
                .filter_map(|l| l.split_whitespace().nth(1)?.parse().ok())
                .collect()
        };
        (p.over, p.stubs) = (get("Overlap "), get("Strip to the wall "));
        let (thin, wide) = (get("Narrow strip "), get("Patch "));
        for (i, l) in p.low.iter_mut().enumerate() {
            *l = if i % 2 == 0 { thin[i / 2] } else { wide[i / 2] };
        }
        let show = |p: &Suspended, t: &str| {
            let f: Vec<f64> = (0..=300).map(|i| 1.4 + 0.012 * f64::from(i)).collect();
            let r = p.response(&f);
            let on: Vec<f64> = (f.iter().zip(&r))
                .filter(|(_, r)| r[1] > -3.0)
                .map(|(f, _)| *f)
                .collect();
            let w = (f.iter().zip(&r))
                .filter(|(f, _)| **f > 1.85 && **f < 4.2)
                .map(|(_, r)| r[0])
                .fold(-99.0, f64::max);
            println!("{t}: {:.3} to {:.3}, S11 {w:.1}", on[0], on[on.len() - 1]);
        };
        show(&p, "as drawn");
        let made = crate::filter_any::Made::Suspended(p.clone());
        let text = std::fs::read_to_string(e("HFSS")).unwrap();
        let (_, f, s) = crate::filter_any::run_from_file(&made, &text).unwrap();
        let (q, left) = good.each(&(&p, &f, &s));
        show(&good, "wanted");
        println!("left {left:.3}, by five {:.3}", p.learn(&[(&p, &f, &s)]).1);
        for (n, a, b) in [
            ("over", &good.over, &q.over),
            ("wall", &good.stubs, &q.stubs),
            ("low", &good.low, &q.low),
        ] {
            println!("{n}\n  {a:.3?}\n  {b:.3?}");
        }
        let done = crate::filter_any::Made::Suspended(Box::new(q));
        let py = done.hfss(600_000, "Trace: suspended filter").unwrap();
        std::fs::write(e("OUT"), py.script).unwrap();
    }

    /// `ends` from solves: files of `trace filter suspended ... csv=`, each
    /// named with its orders (HIGH,LOW=file).
    #[test]
    #[ignore]
    fn learn_ends() {
        let runs: Vec<_> = (std::env::var("RUNS").unwrap().split(' '))
            .map(|a| {
                let (n, file) = a.split_once('=').unwrap();
                let (h, l) = n.split_once(',').unwrap();
                let ask = crate::filter_any::Ask {
                    low: l.parse().unwrap(),
                    band: Band {
                        order: h.parse().unwrap(),
                        lo: 1.77,
                        hi: 4.3,
                        shape: crate::filter::Shape::Chebyshev(0.05),
                    },
                    ..crate::filter_any::Ask::new(crate::filter_any::Family::Suspended)
                };
                let crate::filter_any::Made::Suspended(p) =
                    crate::filter_any::design(&ask).unwrap()
                else {
                    panic!()
                };
                let rows: Vec<Vec<f64>> = (std::fs::read_to_string(file).unwrap().lines())
                    .skip(1)
                    .map(|l| l.split(',').map(|v| v.parse().unwrap()).collect())
                    .collect();
                let f: Vec<f64> = rows.iter().map(|r| r[0]).collect();
                let s: Vec<[f64; 2]> = (rows.iter())
                    .map(|r| [r[3], r[4]].map(|d| 10f64.powf(d / 20.0)))
                    .collect();
                (p, f, s)
            })
            .collect();
        for k in 0..=runs.len() {
            let of: Vec<_> = (runs.iter().enumerate())
                .filter(|(i, _)| k == runs.len() || *i == k)
                .map(|(_, (p, f, s))| (&**p, &f[..], &s[..]))
                .collect();
            println!("{k}: {:.3?}", of[0].0.learn(&of));
        }
    }
    use crate::filter::Shape;

    /// `N=13,11 LO=1.77 HI=4.3 CH=a,b,d,er,tand THIN=0.2 S=out.csv`
    #[test]
    #[ignore]
    fn print_one() {
        let v = |k: &str, d: &str| -> Vec<f64> {
            let t = std::env::var(k).unwrap_or(d.into());
            t.split(',').map(|x| x.parse().unwrap()).collect()
        };
        let (n, h) = (v("N", "13,11"), v("CH", "0,3,0.127,2.2,0.0009"));
        let t = std::time::Instant::now();
        let p = Suspended::design(Spec {
            band: Band {
                shape: Shape::Chebyshev(v("RIPPLE", "0.05")[0]),
                order: n[0] as usize,
                lo: v("LO", "1.77")[0],
                hi: v("HI", "4.3")[0],
            },
            low: n[1] as usize,
            z0: 50.0,
            channel: Channel {
                a: h[0],
                b: h[1],
                d: h[2],
                er: h[3],
                tand: h[4],
                rough: 0.0,
            },
            thin: v("THIN", "0.2")[0],
        })
        .unwrap();
        println!(
            "{:?} s, miss {:.3}, channel {:?}",
            t.elapsed(),
            p.miss,
            p.channel
        );
        println!(
            "port {:.2} wide {:.2} patch {:.2} gap {:.2}",
            p.port, p.wide, p.patch, p.gap
        );
        println!(
            "over {:.2?}\nstubs {:.2?}\nlow {:.2?}\nlong {:.1}",
            p.over,
            p.stubs,
            p.low,
            p.copper().1
        );
        for f in [
            1.1, 1.3, 1.45, 1.6, 1.75, 1.8, 2.0, 2.5, 3.0, 3.5, 4.0, 4.2, 4.4, 4.85, 5.3, 6.0, 7.6,
            10.0, 15.0,
        ] {
            let r = p.response(&[f])[0];
            println!("{f:6.2} S21 {:7.2} S11 {:7.2}", r[1], r[0]);
        }
    }
}
