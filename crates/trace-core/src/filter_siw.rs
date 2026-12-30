//! Substrate integrated waveguide (SIW) band-pass filters: a guide in the
//! laminate between two rows of vias, half-wave cavities in it between
//! windows of posts, a tapered microstrip at either end.
//!
//! The field is the same all through the board's thickness, so everything
//! happens in the plane: every via is a round scatterer (its field a few
//! cylinder waves), and a window's reflection comes from all of them at
//! once, with what leaks between them, the laminate's loss and the
//! copper's. The windows then stand in a line of guide.

use crate::filter::Band;
use crate::filter_copper::{cost, descend, size, Rect};
use crate::filter_line::{solve, Sub};
use crate::{LayerRef, Length, Point};
use faer::c64;
use std::f64::consts::PI;

const C0: f64 = 299_792_458.0;
/// Cylinder waves of each via: -M to M.
const M: usize = 2;
const W: usize = 2 * M + 1;
/// Frequencies a window is worked out at; a polynomial runs through them.
const NF: usize = 6;

fn c(re: f64, im: f64) -> c64 {
    c64::new(re, im)
}

fn exp(z: c64) -> c64 {
    let r = z.re.exp();
    c(r * z.im.cos(), r * z.im.sin())
}

fn ln(z: c64) -> c64 {
    c(size(z).ln(), z.im.atan2(z.re))
}

/// The root with a real part of zero or more.
fn root(z: c64) -> c64 {
    let r = size(z);
    let a = ((r + z.re) / 2.0).max(0.0).sqrt();
    let b = ((r - z.re) / 2.0).max(0.0).sqrt();
    c(a, if z.im < 0.0 { -b } else { b })
}

/// J and H of the second kind, orders 0 and 1, by their power series.
fn series(z: c64) -> [c64; 4] {
    let h = z * c(0.5, 0.0);
    let q = c(0.0, 0.0) - h * h;
    let (mut j0, mut y0, mut j1, mut y1) = (c(0.0, 0.0), c(0.0, 0.0), c(0.0, 0.0), c(0.0, 0.0));
    let mut t = c(1.0, 0.0);
    let mut sum = 0.0;
    const EULER: f64 = 0.577_215_664_901_532_9;
    for k in 0..80 {
        let n = f64::from(k);
        if k > 0 {
            t = t * q * c(1.0 / (n * n), 0.0);
            sum += 1.0 / n;
        }
        let u = t * c(1.0 / (n + 1.0), 0.0);
        j0 += t;
        y0 -= t * c(sum, 0.0);
        j1 += u;
        y1 += u * c(2.0 * sum + 1.0 / (n + 1.0) - 2.0 * EULER, 0.0);
        if size(t) < 1e-17 * size(j0).max(1e-3) {
            break;
        }
    }
    j1 *= h;
    y1 *= h;
    let l = ln(h);
    let k = c(2.0 / PI, 0.0);
    let y0 = k * ((l + c(EULER, 0.0)) * j0 + y0);
    let y1 = c(0.0, 0.0) - k / z + k * l * j1 - c(1.0 / PI, 0.0) * y1;
    let i = c(0.0, 1.0);
    [j0, j1, j0 - i * y0, j1 - i * y1]
}

/// Outgoing waves H(2) of orders 0 to `2 M`.
pub(crate) fn hankel(z: c64) -> [c64; 2 * M + 1] {
    let (h0, h1) = if size(z) < 12.0 {
        let s = series(z);
        (s[2], s[3])
    } else {
        let far = |nu: f64| {
            let mut t = c(1.0, 0.0);
            let mut s = t;
            for k in 1..20 {
                let a = f64::from(2 * k - 1);
                t = t * c(0.0, -(4.0 * nu * nu - a * a) / (8.0 * f64::from(k))) / z;
                s += t;
            }
            let p = (nu / 2.0 + 0.25) * PI;
            root(c(2.0 / PI, 0.0) / z) * exp(c(z.im, p - z.re)) * s
        };
        (far(0.0), far(1.0))
    };
    let mut h = [c(0.0, 0.0); 2 * M + 1];
    h[0] = h0;
    h[1] = h1;
    for n in 1..2 * M {
        h[n + 1] = h[n] * c(2.0 * n as f64, 0.0) / z - h[n - 1];
    }
    h
}

/// J of orders 0 to M+1, for small arguments.
fn bessel(z: c64) -> [c64; M + 2] {
    let h = z * c(0.5, 0.0);
    let q = c(0.0, 0.0) - h * h;
    let mut lead = c(1.0, 0.0);
    std::array::from_fn(|n| {
        if n > 0 {
            lead = lead * h * c(1.0 / n as f64, 0.0);
        }
        let mut t = lead;
        let mut s = t;
        for k in 1..30 {
            t = t * q * c(1.0 / (k * (k + n)) as f64, 0.0);
            s += t;
        }
        s
    })
}

/// Of order `n`, which may be negative.
fn at(h: &[c64], n: i32) -> c64 {
    let v = h[n.unsigned_abs() as usize];
    if n < 0 && n % 2 != 0 {
        c(0.0, 0.0) - v
    } else {
        v
    }
}

fn sign(n: i32) -> f64 {
    if n % 2 == 0 {
        1.0
    } else {
        -1.0
    }
}

/// How much narrower a guide of vias `d` wide every `p` acts than its rows
/// stand apart.
fn lost(d: f64, p: f64) -> f64 {
    p * (0.766 * (0.4482 * d / p).exp() - 1.176 * (-1.214 * d / p).exp())
}

/// What a filter in the board is to be, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SiwSpec {
    pub band: Band,
    pub sub: Sub,
    pub z0: f64,
    /// Between the centres of the two rows of vias.
    pub a: f64,
    /// Via diameter, and from via to via along a row.
    pub d: f64,
    pub p: f64,
    /// Conductivity of the copper, S/m.
    pub sigma: f64,
}

impl SiwSpec {
    /// A guide whose cut-off lies a third under the band.
    pub fn new(band: Band, sub: Sub, d: f64) -> SiwSpec {
        let wide = 1.5 * C0 / (2e6 * band.f0() * sub.er.sqrt());
        let p = 2.0 * d;
        SiwSpec {
            band,
            sub,
            z0: 50.0,
            a: ((wide + lost(d, p)) * 100.0).round() / 100.0,
            d,
            p,
            sigma: 5.8e7,
        }
    }

    /// The same guide with its vias every `p` mm.
    pub fn every(self, p: f64) -> SiwSpec {
        let a = self.wide() + lost(self.d, p);
        SiwSpec {
            a: (a * 100.0).round() / 100.0,
            p,
            ..self
        }
    }

    /// The width of a solid-walled guide that carries the same wave
    /// (Salehi and Mehrshahi).
    pub fn wide(&self) -> f64 {
        self.a - lost(self.d, self.p)
    }

    pub fn cutoff(&self) -> f64 {
        C0 / (2e6 * self.wide() * self.sub.er.sqrt())
    }

    /// The laminate's wave number, radian a mm; with loss the two copper
    /// faces' as well (a skin depth over the height, as a loss tangent).
    fn k(&self, f: f64, loss: bool) -> c64 {
        let k = 2e6 * PI * f / C0 * self.sub.er.sqrt();
        if !loss {
            return c(k, 0.0);
        }
        let t = self.sub.tand + self.skin(f) / (2e9 * PI * f * 4e-7 * PI * self.sub.h * 0.5e-3);
        c(k, 0.0) * root(c(1.0, -t))
    }

    fn skin(&self, f: f64) -> f64 {
        (PI * f * 1e9 * 4e-7 * PI / self.sigma).sqrt()
            * crate::sim::loss::rough(f * 1e9, self.sub.rough)
    }

    /// Phase constant of a lossless guide, radian a mm.
    fn beta(&self, f: f64) -> f64 {
        let k = self.k(f, false).re;
        (k * k - (PI / self.wide()).powi(2)).max(1e-12).sqrt()
    }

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

    /// Unloaded Q of a cavity: the laminate and the two faces (the vias'
    /// share, small in a thin board, is in the response).
    pub fn q(&self) -> f64 {
        let k = self.k(self.band.f0(), true);
        let e = k * k;
        -e.re / e.im
    }

    /// The posts (y over the middle line) of a window `w` mm wide between
    /// vias, `more` beside the inner one out to the wall.
    fn posts(&self, w: f64, more: usize) -> Vec<f64> {
        let y = (w + self.d) / 2.0;
        let gap = self.a / 2.0 - y;
        (0..=more)
            .map(|k| y + gap * k as f64 / (more + 1) as f64)
            .collect()
    }

    /// How many posts beside the inner one keep to the rows' pitch.
    fn more(&self, w: f64) -> usize {
        let gap = (self.a - w - self.d) / 2.0;
        ((gap / self.p).round() as usize).max(1) - 1
    }

    /// The guide with `posts` across it at x = 0 (none: just guide): how
    /// it reflects at x = 0 with an open and with a shorted middle, and
    /// the solid guide's width (complex: loss and leaks) that carries the
    /// wave the same way.
    fn window(&self, posts: &[f64], f: f64, wide: Option<c64>, loss: bool) -> ([c64; 2], c64) {
        let k = self.k(f, loss);
        let r = self.d / 2.0;
        // A quarter of all: mirrored left to right and up to down.
        let end = 4.0 * self.a;
        let n = (end / self.p).round() as usize;
        let step = end / n as f64;
        let mut pins: Vec<[f64; 2]> = (0..=n).map(|i| [i as f64 * step, self.a / 2.0]).collect();
        let m = (self.a / 2.0 / self.p).round() as usize;
        pins.extend((0..m).map(|i| [end, self.a / 2.0 * i as f64 / m as f64]));
        pins.extend(posts.iter().map(|y| [0.0, *y]));
        let from = [end - PI / 2.0 / self.beta(f).max(PI / self.a), 0.0];

        // Each via: what comes in to what goes out, its copper's loss in.
        let ka = k * c(r, 0.0);
        let (ha, ja) = (hankel(ka), bessel(ka));
        let zs = if loss { self.skin(f) } else { 0.0 };
        let eta = c(zs, zs) * k * c(1e3, 0.0) / c(0.0, 2e9 * PI * f * 4e-7 * PI);
        let back: [c64; W] = std::array::from_fn(|q| {
            let n = q as i32 - M as i32;
            let slope = |b: &[c64]| (at(b, n - 1) - at(b, n + 1)) * c(0.5, 0.0);
            let slope_h = if n.unsigned_abs() as usize == 2 * M {
                c(0.0, 0.0)
            } else {
                slope(&ha)
            };
            (at(&ha, n) - eta * slope_h) / (at(&ja, n) - eta * slope(&ja))
        });
        // Waves about `q` as waves about `p`: H_(n-m) e^(j (n-m) angle).
        let turn = |x: f64, y: f64| -> ([c64; 2 * M + 1], [c64; 4 * M + 1]) {
            let l = x.hypot(y);
            let e = c(x / l, y / l);
            let mut t = [c(1.0, 0.0); 4 * M + 1];
            for i in 1..=2 * M {
                t[2 * M + i] = t[2 * M + i - 1] * e;
                t[2 * M - i] = c(t[2 * M + i].re, -t[2 * M + i].im);
            }
            (hankel(k * c(l, 0.0)), t)
        };
        let axis = 1e-9;
        // A via's images: mirrored in x, in y.
        let images = |p: [f64; 2]| -> Vec<(bool, bool)> {
            let mut v = vec![(false, false)];
            if p[0] > axis {
                v.push((true, false));
            }
            if p[1] > axis {
                v.push((false, true));
                if p[0] > axis {
                    v.push((true, true));
                }
            }
            v
        };
        let flip = |p: [f64; 2], (x, y): (bool, bool)| {
            [if x { -p[0] } else { p[0] }, if y { -p[1] } else { p[1] }]
        };
        let size_ = pins.len() * W;
        // Even in x, then odd.
        let mut out = [c(0.0, 0.0); 2];
        let mut own = wide.unwrap_or(c(self.wide(), 0.0));
        let mut mats = [
            vec![c(0.0, 0.0); size_ * size_],
            vec![c(0.0, 0.0); size_ * size_],
        ];
        let mut rhs = [vec![c(0.0, 0.0); size_], vec![c(0.0, 0.0); size_]];
        for (pi, p) in pins.iter().enumerate() {
            for (qi, q) in pins.iter().enumerate() {
                for im in images(*q) {
                    let g = flip(*q, im);
                    if pi == qi && im == (false, false) {
                        continue;
                    }
                    let (h, t) = turn(p[0] - g[0], p[1] - g[1]);
                    for m in 0..W {
                        for n in 0..W {
                            // The source via's order n makes this order in
                            // its image.
                            let nn = n as i32 - M as i32;
                            let (o, s) = match im {
                                (false, false) => (nn, 1.0),
                                (true, false) => (-nn, 1.0),
                                (false, true) => (-nn, sign(nn)),
                                (true, true) => (nn, sign(nn)),
                            };
                            let u = o - (m as i32 - M as i32);
                            let v = at(&h, u) * t[(u + 2 * M as i32) as usize] * c(s, 0.0);
                            let e = (pi * W + m) * size_ + qi * W + n;
                            mats[0][e] += v;
                            mats[1][e] += if im.0 { c(0.0, 0.0) - v } else { v };
                        }
                    }
                }
            }
            for m in 0..W {
                for a in &mut mats {
                    let e = (pi * W + m) * (size_ + 1);
                    a[e] += back[m];
                }
                for right in [true, false] {
                    let x = if right { from[0] } else { -from[0] };
                    let (h, t) = turn(p[0] - x, p[1] - from[1]);
                    let u = M as i32 - m as i32;
                    let v = at(&h, u) * t[(u + 2 * M as i32) as usize];
                    rhs[0][pi * W + m] -= v;
                    rhs[1][pi * W + m] -= if right { v } else { c(0.0, 0.0) - v };
                }
            }
        }
        // On the middle line, away from the window and from the source.
        let (x0, x1) = (0.8 * self.a, 2.0 * self.a);
        const S: usize = 13;
        let dx = (x1 - x0) / (S - 1) as f64;
        for odd in 0..2 {
            solve(size_, &mut mats[odd], &mut rhs[odd]);
            let part = if odd == 1 { -1.0 } else { 1.0 };
            let field: Vec<c64> = (0..S)
                .map(|i| {
                    let x = x0 + dx * i as f64;
                    let far = |x: f64| hankel(k * c(x.abs(), 0.0))[0];
                    let mut e = far(x - from[0]) + far(x + from[0]) * c(part, 0.0);
                    for (qi, q) in pins.iter().enumerate() {
                        for im in images(*q) {
                            let g = flip(*q, im);
                            let (h, t) = turn(x - g[0], -g[1]);
                            for n in 0..W {
                                let nn = n as i32 - M as i32;
                                let (o, s) = match im {
                                    (false, false) => (nn, 1.0),
                                    (true, false) => (-nn, 1.0),
                                    (false, true) => (-nn, sign(nn)),
                                    (true, true) => (nn, sign(nn)),
                                };
                                let s = if im.0 { s * part } else { s };
                                e += rhs[odd][qi * W + n]
                                    * at(&h, o)
                                    * t[(o + 2 * M as i32) as usize]
                                    * c(s, 0.0);
                            }
                        }
                    }
                    e
                })
                .collect();
            if wide.is_none() && odd == 0 {
                // E(x-d) + E(x+d) = 2 cos(beta d) E(x).
                let mut top = c(0.0, 0.0);
                let mut low = 0.0;
                for i in 1..S - 1 {
                    let e = field[i];
                    top += c(e.re, -e.im) * (field[i - 1] + field[i + 1]);
                    low += 2.0 * (e.re * e.re + e.im * e.im);
                }
                let g = top * c(1.0 / low, 0.0);
                // The angle of that cosine.
                let j = c(0.0, 1.0);
                let s = root(c(1.0, 0.0) - g * g);
                let b = (c(0.0, 0.0) - j * ln(g + j * s)) * c(1.0 / dx, 0.0);
                own = c(PI, 0.0) / root(k * k - b * b);
            }
            let kc = c(PI, 0.0) / own;
            let b = root(k * k - kc * kc);
            // In (from the right) and back out, least squares.
            let (mut a, mut y) = ([c(0.0, 0.0); 4], [c(0.0, 0.0); 2]);
            for (i, e) in field.iter().enumerate() {
                let x = x0 + dx * i as f64;
                let u = [exp(b * c(0.0, x)), exp(c(0.0, 0.0) - b * c(0.0, x))];
                for r in 0..2 {
                    let s = c(u[r].re, -u[r].im);
                    for q in 0..2 {
                        a[2 * r + q] += s * u[q];
                    }
                    y[r] += s * *e;
                }
            }
            solve(2, &mut a, &mut y);
            out[odd] = y[1] / y[0];
        }
        (out, own)
    }

    /// Where the response is worked out: the band with wide skirts.
    fn span(&self) -> [f64; 2] {
        let (b, fc) = (self.band, self.cutoff());
        let w = b.hi - b.lo;
        [
            (b.lo - 1.6 * w).max(1.08 * fc),
            (b.hi + 1.6 * w).min(2.4 * fc),
        ]
    }

    /// Chebyshev's points over the span.
    fn nodes(&self) -> [f64; NF] {
        let [a, b] = self.span();
        std::array::from_fn(|i| {
            (a + b) / 2.0 - (b - a) / 2.0 * (PI * (i as f64 + 0.5) / NF as f64).cos()
        })
    }
}

/// A polynomial through the points, at `x`.
fn through(at: &[f64], v: &[c64], x: f64) -> c64 {
    let mut s = c(0.0, 0.0);
    for (i, vi) in v.iter().enumerate() {
        let l: f64 = (0..at.len())
            .filter(|j| *j != i)
            .map(|j| (x - at[j]) / (at[i] - at[j]))
            .product();
        s += *vi * c(l, 0.0);
    }
    s
}

/// Logarithms whose angles run on from one to the next.
fn logs(v: &[c64]) -> Vec<c64> {
    let mut last = f64::NAN;
    (v.iter())
        .map(|z| {
            let mut l = ln(*z);
            if !last.is_nan() {
                l.im += 2.0 * PI * ((last - l.im) / (2.0 * PI)).round();
            }
            last = l.im;
            l
        })
        .collect()
}

/// Windows over frequency: the logarithms of their two reflections at the
/// nodes.
type Seen = [Vec<c64>; 2];

/// Work shared out over the machine's cores, answers in order.
fn share<T: Sync, R: Send>(v: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out: Vec<(usize, R)> = std::thread::scope(|sc| {
        let jobs: Vec<_> = (0..cores.min(v.len()))
            .map(|_| {
                sc.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(x) = v.get(i) else {
                            return mine;
                        };
                        mine.push((i, f(x)));
                    }
                })
            })
            .collect();
        (jobs.into_iter())
            .flat_map(|j| j.join().unwrap_or_default())
            .collect()
    });
    out.sort_by_key(|r| r.0);
    out.into_iter().map(|r| r.1).collect()
}

/// A designed SIW filter, mm.
#[derive(Clone, Debug)]
pub struct SiwFilter {
    pub spec: SiwSpec,
    /// Each window's opening, from via to via.
    pub open: Vec<f64>,
    /// Posts beside each window's inner ones.
    pub more: Vec<usize>,
    /// From window to window, centre to centre.
    pub len: Vec<f64>,
    /// The microstrip's width, the taper's width at the guide and length.
    pub line: f64,
    pub taper: [f64; 2],
    pub miss: f64,
    /// At the nodes, losses in: the guide's own width, and the windows.
    wide: Vec<c64>,
    seen: Vec<Seen>,
    /// What 3D solves taught.
    pub known: Known,
    /// Each window's openings that were worked out, and what it does there
    /// without loss.
    table: std::sync::Arc<Table>,
}

#[derive(Debug, Default)]
struct Table {
    widths: Vec<[f64; 3]>,
    seen: Vec<[Seen; 3]>,
    wide: Vec<c64>,
}

/// What the 3D solves showed beside the design's own network.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    /// How far (as logarithms) the windows and cavities act from what they
    /// measure: the dials' order.
    off: Vec<f64>,
    /// A taper's reflection as the guide sees it, where the guide begins,
    /// and its loss in neper.
    echo: [f64; 2],
    fade: f64,
}

/// A 3D solve of a filter: frequencies (GHz), S11 and S21 as sizes.
pub struct SiwSolve {
    pub of: SiwFilter,
    pub f: Vec<f64>,
    pub s: Vec<[f64; 2]>,
}

impl SiwFilter {
    pub fn design(spec: SiwSpec) -> Result<SiwFilter, String> {
        let b = spec.band;
        let (s, n) = (spec.sub, b.order);
        if [spec.a, spec.d, spec.p, s.h, s.er, spec.z0]
            .iter()
            .any(|v| v.is_nan() || *v <= 0.0)
        {
            return Err("The board, its vias and the guide must have sizes over zero.".into());
        }
        if spec.p < 1.25 * spec.d || spec.a < 6.0 * spec.p {
            return Err(
                "The vias are too large or too close for this guide: choose smaller ones.".into(),
            );
        }
        if b.lo.is_nan() || b.lo < 1.08 * spec.cutoff() || b.hi <= b.lo {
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
        let g = b.shape.g(n);
        let (l, h) = (spec.beta(b.lo), spec.beta(b.hi));
        let d = (h - l) / (l * h).sqrt();
        if d > 0.35 {
            return Err("The band is too wide for cavities between windows.".into());
        }
        let line = Sub { strip: false, ..s }
            .width(spec.z0)
            .ok_or("No microstrip of that impedance on this board.")?;
        let half = (n + 1).div_ceil(2);
        let f0 = b.f0();
        let own = spec.window(&[], f0, None, false).1;
        let need: Vec<f64> = (0..half)
            .map(|i| {
                let gg = g[i] * g[i + 1];
                if i == 0 {
                    (PI * d / (2.0 * gg)).sqrt()
                } else {
                    PI * d / (2.0 * gg.sqrt())
                }
            })
            .collect();
        // Each window for its inverter, first by the posts the rows' pitch
        // gives, then with that many.
        let first: Vec<Option<(f64, usize, f64)>> = share(&need, |k| {
            let find = |more: Option<usize>| -> Option<f64> {
                let (mut lo, mut hi) = (0.08 * spec.a, spec.a - 3.0 * spec.d);
                let of = |w: f64| {
                    let y = spec.posts(w, more.unwrap_or_else(|| spec.more(w)));
                    inverter(spec.window(&y, f0, Some(own), false).0).0
                };
                if of(hi) < *k {
                    return None;
                }
                for _ in 0..14 {
                    let m = (lo + hi) / 2.0;
                    if of(m) < *k {
                        lo = m;
                    } else {
                        hi = m;
                    }
                }
                Some((lo + hi) / 2.0)
            };
            let more = spec.more(find(None)?);
            let w = find(Some(more))?;
            let y = spec.posts(w, more);
            Some((w, more, inverter(spec.window(&y, f0, Some(own), false).0).1))
        });
        let first: Vec<(f64, usize, f64)> = first
            .into_iter()
            .collect::<Option<_>>()
            .ok_or("The end windows cannot be made wide enough: choose a narrower band, a higher order or smaller vias.")?;
        let mirror = |i: usize, n: usize| i.min(n - 1 - i);
        let open: Vec<f64> = (0..=n).map(|i| first[mirror(i, n + 1)].0).collect();
        let more: Vec<usize> = (0..=n).map(|i| first[mirror(i, n + 1)].1).collect();
        let phi = |i: usize| first[mirror(i, n + 1)].2;
        let len: Vec<f64> = (0..n)
            .map(|i| (PI + (phi(i) + phi(i + 1)) / 2.0) / spec.beta(f0))
            .collect();

        // Every window at three openings and all nodes, no loss.
        let at = spec.nodes();
        const BY: [f64; 3] = [0.92, 1.0, 1.08];
        let wide = share(&at, |f| spec.window(&[], *f, None, false).1);
        let jobs: Vec<(usize, usize, usize)> = (0..half)
            .flat_map(|i| (0..3).flat_map(move |k| (0..NF).map(move |f| (i, k, f))))
            .collect();
        let most = spec.a - 2.5 * spec.d;
        let widths: Vec<[f64; 3]> = (0..half)
            .map(|i| BY.map(|k| (open[i] * k).min(most + 0.02 * k * spec.a)))
            .collect();
        let got = share(&jobs, |&(i, k, f)| {
            let y = spec.posts(widths[i][k], more[i]);
            spec.window(&y, at[f], Some(wide[f]), false).0
        });
        let table: Vec<[Seen; 3]> = (0..half)
            .map(|i| {
                let mut t: [Seen; 3] = std::array::from_fn(|k| {
                    let v = &got[(i * 3 + k) * NF..(i * 3 + k + 1) * NF];
                    std::array::from_fn(|q| logs(&v.iter().map(|r| r[q]).collect::<Vec<_>>()))
                });
                let first = [0, 1].map(|q| t[0][q][0].im);
                for (v, to) in t.iter_mut().flat_map(|t| t.iter_mut().zip(first)) {
                    let by = ((to - v[0].im) / (2.0 * PI)).round() * 2.0 * PI;
                    for v in v {
                        v.im += by;
                    }
                }
                t
            })
            .collect();
        let p = SiwFilter {
            spec,
            open,
            more,
            len,
            line,
            taper: taper(&spec, line),
            miss: 0.0,
            wide: wide.clone(),
            seen: Vec::new(),
            known: Known::default(),
            table: std::sync::Arc::new(Table {
                widths,
                seen: table,
                wide,
            }),
        };
        Ok(p.tuned())
    }

    /// The windows' reflections without loss, from the table.
    fn see(&mut self) {
        let n = self.open.len();
        self.seen = (0..n)
            .map(|i| {
                let j = i.min(n - 1 - i);
                std::array::from_fn(|q| {
                    (0..NF)
                        .map(|f| {
                            let v = [0, 1, 2].map(|k| self.table.seen[j][k][q][f]);
                            through(&self.table.widths[j], &v, self.open[i])
                        })
                        .collect()
                })
            })
            .collect();
        self.wide = self.table.wide.clone();
    }

    /// Kept to what the table spans.
    fn kept(mut self) -> SiwFilter {
        let n = self.open.len();
        for (i, v) in self.open.iter_mut().enumerate() {
            let w = self.table.widths[i.min(n - 1 - i)];
            *v = v.clamp(w[0], w[2]);
        }
        self
    }

    /// The same, as if its parts measured `off` more.
    fn moved(&self, off: &[f64]) -> SiwFilter {
        let mut q = self.clone();
        if !off.is_empty() {
            let x: Vec<f64> = self.dials().iter().zip(off).map(|(a, b)| a + b).collect();
            q.turn(&x);
            q = q.kept();
        }
        q
    }

    /// Its windows and cavities set anew for the ideal response, with what
    /// is known.
    fn tuned(self) -> SiwFilter {
        let (spec, b) = (self.spec, self.spec.band);
        let f0 = b.f0();
        let w = b.hi - b.lo;
        let [fa, fb] = spec.span();
        let f: Vec<f64> = (-20..=20)
            .map(|i| f0 + 0.9 * w * f64::from(i) / 20.0)
            .filter(|f| *f > fa && *f < fb)
            .collect();
        let want: Vec<[f64; 2]> = f.iter().map(|f| spec.ideal(*f)).collect();
        let start = self.dials();
        let turned = |x: &[f64]| {
            let mut q = self.clone();
            q.turn(x);
            q.kept()
        };
        let off = |x: &[f64]| -> Vec<f64> {
            let mut q = turned(x).moved(&self.known.off);
            q.see();
            (f.iter().zip(&want))
                .flat_map(|(f, w)| {
                    let s = q.s_with(*f, false);
                    [size(s[0]) - w[0], size(s[1]) - w[1]]
                })
                .collect()
        };
        let (x, r) = descend(start, off, |_| 0.03, 25);
        let mut p = turned(&x);
        p.miss = (cost(&r) / r.len() as f64).sqrt();
        p.lossy();
        p
    }

    /// The next one to make, from the 3D solves so far: what they all show
    /// beside the network (one offset for each window and cavity, the
    /// tapers' echo and loss), and the dimensions set again with it.
    pub fn corrected(&self, runs: &[SiwSolve]) -> SiwFilter {
        if runs.is_empty() {
            return self.clone();
        }
        let n = self.dials().len();
        let know = |x: &[f64]| Known {
            off: x[..n].to_vec(),
            echo: [x[n], x[n + 1]],
            fade: x[n + 2],
        };
        // The band and its near skirts, where a filter is made.
        let b = self.spec.band;
        let w = b.hi - b.lo;
        let near = |f: f64| f > b.lo - 0.8 * w && f < b.hi + 0.8 * w;
        let off = |x: &[f64]| -> Vec<f64> {
            let k = know(x);
            let mut v = Vec::new();
            for r in runs {
                let mut q = r.of.clone();
                q.known = k.clone();
                q.settle();
                for (f, s) in r.f.iter().zip(&r.s).filter(|(f, _)| near(**f)) {
                    let m = q.s_with(*f, true).map(size);
                    v.extend([m[0] - s[0], m[1] - s[1]]);
                }
            }
            // Each offset small unless the curves ask for it.
            v.extend(x[..n].iter().map(|x| 3.0 * x));
            v
        };
        // The echo may stand at any angle: start from several.
        let best = (0..6)
            .map(|k| {
                let t = PI / 3.0 * f64::from(k);
                let mut x = vec![0.0; n];
                x.extend([0.1 * t.cos(), 0.1 * t.sin(), 0.03]);
                let (x, r) = descend(x, off, |i| if i < n { 0.01 } else { 0.05 }, 30);
                (cost(&r), x)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let mut p = self.clone();
        if let Some((_, x)) = best {
            p.known = know(&x);
        }
        p.tuned()
    }

    /// The network with losses for the dimensions as they stand and what is
    /// known: the lossy windows, moved as the lossless ones move.
    fn settle(&mut self) {
        if self.known.off.is_empty() {
            return;
        }
        let mut was = self.clone();
        was.see();
        let mut now = self.moved(&self.known.off);
        now.see();
        for (i, own) in self.seen.iter_mut().enumerate() {
            for (own, (now, was)) in own
                .iter_mut()
                .zip(now.seen[i].iter().zip(&was.seen[i]))
                .take(2)
            {
                for (v, (a, b)) in own.iter_mut().zip(now.iter().zip(was)) {
                    *v += *a - *b;
                }
            }
        }
        self.len = now.len;
    }

    /// The guide and the windows with their losses.
    fn lossy(&mut self) {
        let (spec, at) = (self.spec, self.spec.nodes());
        self.wide = share(&at, |f| spec.window(&[], *f, None, true).1);
        let half = self.open.len().div_ceil(2);
        let jobs: Vec<(usize, usize)> = (0..half)
            .flat_map(|i| (0..NF).map(move |f| (i, f)))
            .collect();
        let got = share(&jobs, |&(i, f)| {
            let y = spec.posts(self.open[i], self.more[i]);
            spec.window(&y, at[f], Some(self.wide[f]), true).0
        });
        let n = self.open.len();
        self.seen = (0..n)
            .map(|i| {
                let j = i.min(n - 1 - i);
                std::array::from_fn(|q| {
                    logs(
                        &got[j * NF..(j + 1) * NF]
                            .iter()
                            .map(|r| r[q])
                            .collect::<Vec<_>>(),
                    )
                })
            })
            .collect();
    }

    fn dials(&self) -> Vec<f64> {
        let (a, b) = (self.open.len().div_ceil(2), self.len.len().div_ceil(2));
        (self.open[..a].iter().chain(&self.len[..b]))
            .map(|v| v.ln())
            .collect()
    }

    fn turn(&mut self, x: &[f64]) {
        let a = self.open.len().div_ceil(2);
        for (v, x) in [(&mut self.open, &x[..a]), (&mut self.len, &x[a..])] {
            let n = v.len();
            for (i, x) in x.iter().enumerate() {
                v[i] = x.exp();
                v[n - 1 - i] = x.exp();
            }
        }
    }

    /// S11 and S21 at `f` GHz between the outer windows' middles, the
    /// guide's own wave at either side.
    pub fn s(&self, f: f64) -> [c64; 2] {
        let mut q = self.clone();
        q.settle();
        q.s_with(f, true)
    }

    fn s_with(&self, f: f64, loss: bool) -> [c64; 2] {
        let (at, [lo, hi]) = (self.spec.nodes(), self.spec.span());
        let near = f.clamp(lo, hi);
        let k = self.spec.k(f, loss);
        let kc = c(PI, 0.0) / through(&at, &self.wide, near);
        let b = root(k * k - kc * kc);
        let one = |i: usize| {
            let [e, o] = [0, 1].map(|q| exp(through(&at, &self.seen[i][q], near)));
            [(e + o) * c(0.5, 0.0), (e - o) * c(0.5, 0.0)]
        };
        let [mut a11, mut a21] = one(0);
        let mut a22 = a11;
        for (i, l) in self.len.iter().enumerate() {
            let e = exp(c(0.0, 0.0) - b * c(0.0, *l));
            let [r, t] = one(i + 1);
            let (rr, tt) = (r * e * e, t * e);
            let d = c(1.0, 0.0) / (c(1.0, 0.0) - a22 * rr);
            let was = a21;
            a11 += was * was * rr * d;
            a21 = was * tt * d;
            a22 = r + tt * tt * a22 * d;
        }
        // A taper at either end: a small echo in the guide.
        let k = &self.known;
        let e = c(k.echo[0], k.echo[1]) * exp(b * c(0.0, -2.0 * self.lead()));
        let echo = size(e);
        if echo > 0.0 || k.fade != 0.0 {
            // Without loss the far side's echo is -e* t / t*; t is real.
            let keep = if loss { (-k.fade).exp() } else { 1.0 };
            let t = c((1.0 - echo * echo).max(0.0).sqrt() * keep, 0.0);
            let back = c(-e.re, e.im) * c(keep * keep, 0.0);
            // The filter alike from both ends: its even and odd halves.
            let [x, y] = [a11 + a21, a11 - a21].map(|g| back + t * t * g / (c(1.0, 0.0) - e * g));
            return [(x + y) * c(0.5, 0.0), (x - y) * c(0.5, 0.0)];
        }
        [a11, a21]
    }

    pub fn response(&self, f: &[f64]) -> Vec<[f64; 2]> {
        let mut q = self.clone();
        q.settle();
        (f.iter())
            .map(|f| {
                if *f <= 1.02 * self.spec.cutoff() {
                    return [0.0, -200.0];
                }
                q.s_with(*f, true)
                    .map(|v| 20.0 * size(v).max(1e-10).log10())
            })
            .collect()
    }

    /// Guide between the taper and the first window.
    fn lead(&self) -> f64 {
        0.6 * self.spec.a
    }

    /// The board's outline, the middle line at y = 0.
    pub fn frame(&self) -> Rect {
        let s = &self.spec;
        let long = self.run() + self.taper[1] + self.lead();
        let y = s.a / 2.0 + s.d + 6.0 * s.sub.h;
        [0.0, -y, 2.0 * long + self.len.iter().sum::<f64>(), y]
    }

    /// Microstrip before the taper.
    fn run(&self) -> f64 {
        (8.0 * self.spec.sub.h).max(3.0 * self.line)
    }

    /// The vias: x, y, diameter.
    pub fn holes(&self) -> Vec<[f64; 3]> {
        let s = &self.spec;
        let mut x = self.run() + self.taper[1];
        // Between the windows the rows' vias share the way out evenly.
        let mut stops = vec![x];
        x += self.lead();
        stops.push(x);
        for l in &self.len {
            x += l;
            stops.push(x);
        }
        stops.push(x + self.lead());
        let mut rows = Vec::new();
        for (i, v) in stops.windows(2).enumerate() {
            // The end ones half a pitch inside the copper's edge.
            let (a, b) = (
                v[0] + if i == 0 { s.p / 2.0 } else { 0.0 },
                v[1] - if i + 2 == stops.len() { s.p / 2.0 } else { 0.0 },
            );
            let n = ((b - a) / s.p).round().max(1.0) as usize;
            rows.extend((0..n).map(|k| a + (b - a) * k as f64 / n as f64));
            if i + 2 == stops.len() {
                rows.push(b);
            }
        }
        let mut v = Vec::new();
        for side in [-1.0, 1.0] {
            v.extend(rows.iter().map(|x| [*x, side * s.a / 2.0, s.d]));
            for (i, w) in self.open.iter().enumerate() {
                v.extend((s.posts(*w, self.more[i]).iter()).map(|y| [stops[i + 1], side * y, s.d]));
            }
        }
        v
    }

    /// The top copper, one piece all round.
    pub fn outline(&self) -> Vec<[f64; 2]> {
        let [_, _, x1, _] = self.frame();
        let (a, b) = (self.run(), self.run() + self.taper[1]);
        let (l, t) = (self.line / 2.0, self.taper[0] / 2.0);
        let y = self.spec.a / 2.0 + self.spec.d;
        let up = [
            [0.0, l],
            [a, l],
            [b, t],
            [b, y],
            [x1 - b, y],
            [x1 - b, t],
            [x1 - a, l],
            [x1, l],
        ];
        let mut v = up.to_vec();
        v.extend(up.iter().rev().map(|p| [p[0], -p[1]]));
        v
    }

    /// The same as rectangles and two tapers.
    pub fn flats(&self) -> (Vec<Rect>, Vec<Vec<[f64; 2]>>) {
        let v = self.outline();
        let side = |i: usize, j: usize| [v[i][0], -v[i][1], v[j][0], v[j][1]];
        let four = |i: usize, j: usize| {
            let down = |k: usize| [v[k][0], -v[k][1]];
            vec![v[i], v[j], down(j), down(i)]
        };
        (
            vec![side(0, 1), side(3, 4), side(6, 7)],
            vec![four(1, 2), four(5, 6)],
        )
    }

    /// Half of it (cut along the middle) in the 3D field solver, a lumped
    /// port at either end: of twice the ohms, as half the line has.
    /// `vias`: every one, round; else the rows are the solid wall that acts
    /// the same, and the windows' posts square ones, for a far smaller mesh.
    pub fn model(&self, vias: bool) -> crate::fem3d::Model {
        use crate::fem3d::{Copper, Fill, Lumped, Model, Shape, Solid, Wall};
        const MM: f64 = 1e-3;
        let s = &self.spec;
        let [_, _, x1, y1] = self.frame();
        let (h, air) = (s.sub.h, 4.0 * s.sub.h);
        let mut solids = vec![crate::antenna::dbox(
            [0.0, 0.0, 0.0],
            [x1, y1, h],
            s.sub.er,
            s.sub.tand,
        )];
        // Square posts of the round ones' inductance.
        let r = 0.425 * s.d;
        let from = self.run() + self.taper[1];
        if !vias {
            let mut b = crate::antenna::dbox(
                [from, s.wide() / 2.0, 0.0],
                [x1 - from, s.a / 2.0 + s.d, h],
                1.0,
                0.0,
            );
            b.fill = Fill::Pec { net: 0 };
            solids.push(b);
        }
        for q in self.holes().iter().filter(|q| q[1] > 0.0) {
            if vias {
                solids.push(Solid {
                    shape: Shape::Cyl {
                        axis: 2,
                        c: [q[0] * MM, q[1] * MM],
                        r: s.d / 2.0 * MM,
                        lo: 0.0,
                        hi: h * MM,
                    },
                    fill: Fill::Pec { net: 0 },
                });
                continue;
            }
            if q[1] > s.a / 2.0 - 1e-6 {
                continue;
            }
            let mut b =
                crate::antenna::dbox([q[0] - r, q[1] - r, 0.0], [q[0] + r, q[1] + r, h], 1.0, 0.0);
            b.fill = Fill::Pec { net: 0 };
            solids.push(b);
        }
        let half: Vec<[f64; 2]> = self.outline()[..8]
            .iter()
            .copied()
            .chain([[x1, 0.0], [0.0, 0.0]])
            .collect();
        let port = |name: &str, x: f64| Lumped {
            film: false,
            name: name.into(),
            axis: 0,
            z: x * MM,
            lo: [0.0, 0.0],
            hi: [self.line / 2.0 * MM, h * MM],
            dir: 1,
            r: 2.0 * s.z0,
        };
        Model {
            spec_ghz: None,
            lo: [-air * MM, 0.0, 0.0],
            hi: [(x1 + air) * MM, y1 * MM, 9.0 * h * MM],
            walls: [
                Wall::Radiation,
                Wall::Radiation,
                Wall::Magnetic,
                Wall::Radiation,
                Wall::Pec,
                Wall::Radiation,
            ],
            er: 1.0,
            solids,
            sheets: vec![
                crate::antenna::sheet(0.0, &[[0.0, 0.0], [x1, 0.0], [x1, y1], [0.0, y1]], 0),
                crate::antenna::sheet(h, &half, 0),
            ],
            ports: Vec::new(),
            copper: Some(Copper {
                rough_um: s.sub.rough,
                sigma: crate::filter_line::COPPER,
                walls: [false, false, false, false, true, false],
            }),
            lumped: vec![port("P1", 0.0), port("P2", x1)],
        }
    }

    fn vias(&self, [from, to]: [u8; 2], net: Option<u32>) -> Vec<crate::Via> {
        let mm = Length::from_mm;
        // The rows stand in one sheet of copper: a ring only says how much
        // a maker may miss by, and must not meet the next hole's.
        let ring = (self.spec.d + 0.25).min(0.85 * self.spec.p + 0.15 * self.spec.d);
        (self.holes().iter())
            .map(|q| crate::Via {
                net,
                from_layer: from,
                to_layer: to,
                at: Point {
                    x: mm(q[0]),
                    y: mm(q[1]),
                },
                diameter: mm(ring),
                hole: mm(q[2]),
                rings: vec![],
                // Covered: too little room for mask between them.
                fab: crate::Fab {
                    tent_top: true,
                    tent_bottom: true,
                    ..Default::default()
                },
            })
            .collect()
    }

    /// The copper as pads and vias, for a board's layer `layer` with its
    /// ground on `ground`.
    pub fn clip(&self, layer: u8, ground: [u8; 2]) -> crate::select::Clip {
        let mm = Length::from_mm;
        let v = self.outline();
        let x1 = self.frame()[2];
        let y = self.spec.a / 2.0 + self.spec.d;
        let mid = Point {
            x: mm(x1 / 2.0),
            y: mm(0.0),
        };
        crate::select::Clip {
            pads: vec![crate::Pad {
                layer: LayerRef::Copper(layer),
                net: None,
                component: None,
                name: String::new(),
                at: mid,
                size_x: mm(x1),
                size_y: mm(2.0 * y),
                hole: Length(0),
                shape: crate::PadShape::Rect,
                rotation_deg: 0.0,
                outline: (v.iter())
                    .map(|p| Point {
                        x: mm(p[0] - x1 / 2.0),
                        y: mm(p[1]),
                    })
                    .collect(),
                stack: vec![],
                fab: Default::default(),
            }],
            vias: self.vias(ground, None),
            origin: [x1 / 2.0 / 0.0254, 0.0],
            ..Default::default()
        }
    }

    /// A board of its own: one net, for a guide's two faces are joined all
    /// along.
    pub fn to_board(&self) -> crate::Board {
        use crate::{Board, LayerKind, Net, Polygon, StackLayer};
        let s = self.spec.sub;
        let mm = Length::from_mm;
        let pt = |p: &[f64; 2]| Point {
            x: mm(p[0]),
            y: mm(p[1]),
        };
        let layer = |name: &str, kind, t: f64| StackLayer {
            name: name.into(),
            altium_id: None,
            kind,
            thickness: mm(t),
            dielectric_constant: (kind == LayerKind::Dielectric).then_some(s.er),
            loss_tangent: (kind == LayerKind::Dielectric).then_some(s.tand),
            roughness_um: (kind == LayerKind::Copper && s.rough > 0.0).then_some(s.rough),
            material: None,
            spec_ghz: None,
            etch_factor: None,
        };
        let f = self.frame();
        let edge: Vec<Point> = [[f[0], f[1]], [f[2], f[1]], [f[2], f[3]], [f[0], f[3]]]
            .iter()
            .map(pt)
            .collect();
        let mut b = Board::default();
        b.stackup.layers = vec![
            layer("Filter", LayerKind::Copper, s.t.max(0.009)),
            layer("Core", LayerKind::Dielectric, s.h),
            layer("Ground", LayerKind::Copper, s.t.max(0.009)),
        ];
        b.geometry.outline = edge.clone();
        b.nets.push(Net {
            name: "GND".into(),
            ..Default::default()
        });
        for (l, outline) in [(0, self.outline().iter().map(pt).collect()), (1, edge)] {
            b.geometry.polygons.push(Polygon {
                layer: LayerRef::Copper(l),
                net: Some(0),
                outline,
                holes: vec![],
                pour: None,
                component: None,
                teardrop: false,
            });
        }
        b.geometry.vias = self.vias([0, 1], Some(0));
        crate::connectivity::analyse(&mut b);
        b.rules = crate::rules::filled(&b);
        b
    }

    pub fn warnings(&self) -> Vec<String> {
        let s = &self.spec;
        let mut v = Vec::new();
        if self.miss > 0.05 {
            v.push("The best dimensions still miss the ideal response.".into());
        }
        if s.p > 2.5 * s.d {
            v.push(format!(
                "The vias stand {:.1} diameters apart: over 2.5 the guide leaks.",
                s.p / s.d
            ));
        }
        if s.p - s.d < 0.25 {
            v.push(format!(
                "Only {:.2} mm of laminate between holes: ask your board maker.",
                s.p - s.d
            ));
        }
        if self.known == Known::default() {
            v.push("The response is the filter's in its guide. The tapers to microstrip echo too (S11 to about -10 dB): solve it in 3D and correct the dimensions, which takes that in.".into());
        }
        v
    }
}

/// The taper from microstrip to the guide: its width there and its length
/// (Deslandes: the wide end's microstrip matches the guide).
fn taper(s: &SiwSpec, line: f64) -> [f64; 2] {
    let (er, h) = (s.sub.er, s.sub.h);
    let a = s.wide();
    let off = |w: f64| {
        let e = (er + 1.0) / 2.0 + (er - 1.0) / 2.0 / (1.0 + 12.0 * h / w).sqrt();
        let u = w / h;
        let we = if u < 1.0 {
            60.0 / (376.73 * h) * (8.0 / u + 0.25 * u).ln()
        } else {
            120.0 * PI / (376.73 * h * (u + 1.393 + 0.667 * (u + 1.444).ln()))
        };
        we - 4.38 / a * (-0.627 * er / e).exp()
    };
    let (mut lo, mut hi) = (line, 0.9 * a);
    for _ in 0..50 {
        let m = (lo + hi) / 2.0;
        if off(m) > 0.0 {
            lo = m;
        } else {
            hi = m;
        }
    }
    let w = (lo + hi) / 2.0;
    // Half a wave of the line's mean.
    let e = (er + 1.0) / 2.0 + (er - 1.0) / 2.0 / (1.0 + 24.0 * h / (w + line)).sqrt();
    let l = C0 / (2e6 * s.band.f0() * e.sqrt());
    [(w * 100.0).round() / 100.0, (l * 100.0).round() / 100.0]
}

/// A window as an impedance inverter: K over the guide's impedance, and
/// the phase of the guide it takes from the cavities beside it.
fn inverter([e, o]: [c64; 2]) -> (f64, f64) {
    let (r, t) = ((e + o) * c(0.5, 0.0), (e - o) * c(0.5, 0.0));
    let one = c(1.0, 0.0);
    let xs = ((one - t + r) / (one - r + t)).im;
    let xp = (t * c(2.0, 0.0) / ((one - r) * (one - r) - t * t)).im;
    let phi = -(2.0 * xp + xs).atan() - xs.atan();
    ((phi / 2.0 + xs.atan()).tan().abs(), phi)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::Shape;

    fn spec() -> SiwSpec {
        let band = Band {
            shape: Shape::Chebyshev(0.1),
            order: 3,
            lo: 9.7,
            hi: 10.3,
        };
        let sub = Sub {
            strip: false,
            er: 3.66,
            tand: 0.0037,
            h: 0.508,
            t: 0.035,
            rough: 0.0,
            sigma: crate::filter_line::COPPER,
        };
        SiwSpec::new(band, sub, 0.5)
    }

    #[test]
    fn cylinder_waves_are_the_tables() {
        // H0(2)(1) = J0 - j Y0, H1 likewise; and both ways to them agree.
        let h = hankel(c(1.0, 0.0));
        assert!((h[0].re - 0.765_197_69).abs() < 1e-8 && (h[0].im + 0.088_256_96).abs() < 1e-8);
        assert!((h[1].re - 0.440_050_59).abs() < 1e-8 && (h[1].im - 0.781_212_82).abs() < 1e-8);
        let (a, b) = (hankel(c(11.999_999, -0.05)), hankel(c(12.0, -0.05)));
        for i in 0..5 {
            assert!(size(a[i] - b[i]) < 1e-6, "{i}: {:?} {:?}", a[i], b[i]);
        }
        let j = bessel(c(0.5, 0.0));
        assert!((j[2].re - 0.030_604_02).abs() < 1e-8);
    }

    #[test]
    fn rows_of_vias_are_a_guide() {
        let s = spec();
        for (f, p) in [
            (8.5, 1.0),
            (10.0, 1.0),
            (12.0, 1.0),
            (10.0, 0.75),
            (10.0, 1.25),
        ] {
            let s = SiwSpec { p, ..s };
            let w = s.window(&[], f, None, false).1;
            println!("{f}, every {p}: {w:.4?} against {:.4}", s.wide());
            assert!((w.re / s.wide() - 1.0).abs() < 0.002 && w.im.abs() < 0.01);
        }
        // Its loss is the laminate's and the faces' in a wave slowed so.
        let w = s.window(&[], 10.0, None, true).1;
        let k = s.k(10.0, true);
        let kc = c(PI, 0.0) / w;
        let b = root(k * k - kc * kc);
        let want = -(k * k).im / (2.0 * s.beta(10.0));
        println!("loss {:.6} against {want:.6} neper a mm", -b.im);
        assert!((-b.im / want - 1.0).abs() < 0.1);
        // No posts: nothing reflects.
        let ([e, o], _) = s.window(&[], 10.0, None, false);
        assert!(size(e + o) < 0.02, "{e:?} {o:?}");
    }

    /// The windows alone, in their guide (no tapers), against the 3D field
    /// solver: TRACE_N unknowns (a minute or two).
    #[test]
    #[ignore]
    fn windows_against_the_field_solver() {
        use crate::fem3d::*;
        const MM: f64 = 1e-3;
        let p = SiwFilter::design(spec()).unwrap();
        let s = p.spec;
        let (wide, h, lead) = (s.wide() / 2.0, s.sub.h, 0.6 * s.a);
        let mut solids = Vec::new();
        let mut x = lead;
        for (i, w) in p.open.iter().enumerate() {
            for y in s.posts(*w, p.more[i]) {
                if y < s.a / 2.0 - 1e-6 {
                    let r = 0.425 * s.d;
                    for (lo, hi) in [(y - r, (y + r).min(wide)), ((-y - r).max(-wide), r - y)] {
                        let mut b = crate::antenna::dbox(
                            [x - r, lo + wide, 0.0],
                            [x + r, hi + wide, h],
                            1.0,
                            0.0,
                        );
                        b.fill = Fill::Pec { net: 0 };
                        solids.push(b);
                    }
                }
            }
            x += p.len.get(i).copied().unwrap_or(lead);
        }
        let port = |high| Port {
            name: if high { "P2" } else { "P1" }.into(),
            axis: 0,
            high,
            lo: [0.0; 2],
            hi: [2.0 * wide * MM, h * MM],
            mode: Mode::Te10,
            deembed: lead * MM,
            passive: false,
        };
        let m = Model {
            spec_ghz: None,
            lo: [0.0; 3],
            hi: [x * MM, 2.0 * wide * MM, h * MM],
            walls: [
                Wall::Pec,
                Wall::Pec,
                Wall::Pec,
                Wall::Pec,
                Wall::Pec,
                Wall::Pec,
            ],
            er: s.sub.er,
            solids,
            sheets: Vec::new(),
            ports: vec![port(false), port(true)],
            copper: None,
            lumped: Vec::new(),
        };
        let n = std::env::var("TRACE_N").map_or(100_000, |v| v.parse().unwrap());
        let setup = Setup {
            f_adapt: 10.0,
            sweep: (0..=24).map(|i| 9.4 + 0.05 * f64::from(i)).collect(),
            max_unknowns: n,
            max_passes: 14,
            z_ref: None,
            order: 2,
            ..Default::default()
        };
        let r = solve(&m, &setup, |l| {
            println!("{l}");
            true
        })
        .unwrap();
        for (i, f) in r.f.iter().enumerate() {
            let q = p.response(&[*f])[0];
            let d = |k: usize| 20.0 * size(r.s[i][k]).log10();
            println!(
                "{f:.2}  net {:6.1} {:6.2}  fem {:6.1} {:6.2}",
                q[0],
                q[1],
                d(0),
                d(2)
            );
        }
    }

    /// Two tapers with plain guide between them, for TRACE_TAPER=width,length
    /// (mm): what a taper reflects.
    #[test]
    #[ignore]
    fn tapers_in_the_field_solver() {
        let s = spec();
        let line = s.sub.width(50.0).unwrap();
        let mut p = SiwFilter {
            spec: s,
            open: vec![],
            more: vec![],
            len: vec![],
            line,
            taper: taper(&s, line),
            miss: 0.0,
            wide: vec![],
            seen: vec![],
            known: Known::default(),
            table: Default::default(),
        };
        if let Ok(v) = std::env::var("TRACE_TAPER") {
            let v: Vec<f64> = v.split(',').map(|x| x.parse().unwrap()).collect();
            p.taper = [v[0], v[1]];
        }
        let n = std::env::var("TRACE_N").map_or(100_000, |v| v.parse().unwrap());
        let setup = crate::fem3d::Setup {
            f_adapt: 10.0,
            sweep: (0..=8).map(|i| 9.2 + 0.2 * f64::from(i)).collect(),
            max_unknowns: n,
            max_passes: 14,
            z_ref: Some(100.0),
            order: 2,
            ..Default::default()
        };
        // A quarter wave more guide between them turns their two echoes
        // from adding to cancelling: the two solves together give one's.
        let two = [0.0, PI / 2.0 / s.beta(10.0)].map(|l| {
            p.len = vec![l];
            let mut m = p.model(false);
            if std::env::var_os("TRACE_STRIP").is_some() {
                // The microstrip alone, straight from port to port.
                m.solids.truncate(1);
                let (x, v) = (p.frame()[2], line / 2.0);
                m.sheets[1] =
                    crate::antenna::sheet(s.sub.h, &[[0.0, 0.0], [x, 0.0], [x, v], [0.0, v]], 0);
            }
            crate::fem3d::solve(&m, &setup, |_| true).unwrap()
        });
        let one: Vec<String> = (0..two[0].f.len())
            .map(|i| {
                let q = |r: &crate::fem3d::Solution| size(r.s[i][0]).powi(2);
                let e = (q(&two[0]) + q(&two[1])).sqrt() / 2.0;
                format!("{:.0}", 20.0 * e.log10())
            })
            .collect();
        println!(
            "{:.2?}: one taper's S11 at {:.1?} GHz: {} dB; both lose {:.2} dB; unknowns {} dS {:.3?}",
            p.taper,
            two[0].f,
            one.join(" "),
            -20.0 * size(two[0].s[4][2]).log10(),
            two[0].passes.last().unwrap().unknowns,
            two[0].passes.last().unwrap().delta_s
        );
    }

    /// Tapers that echo and windows that act a little wider: one made-up
    /// solve of such a filter is enough to set it right.
    #[test]
    fn a_solve_corrects_the_filter() {
        let p = SiwFilter::design(spec()).unwrap();
        let truth = Known {
            off: vec![0.004, -0.003, 0.005, 0.004],
            echo: [0.07, -0.08],
            fade: 0.03,
        };
        let real = |p: &SiwFilter| {
            let mut q = p.clone();
            q.known = truth.clone();
            q.settle();
            q
        };
        let b = p.spec.band;
        let worst = |p: &SiwFilter| {
            let q = real(p);
            (0..=60)
                .map(|i| b.lo + (b.hi - b.lo) * f64::from(i) / 60.0)
                .map(|f| 20.0 * size(q.s_with(f, true)[0]).log10())
                .fold(f64::MIN, f64::max)
        };
        let f: Vec<f64> = (-24..=24).map(|i| 10.0 + 0.0375 * f64::from(i)).collect();
        let mut runs = Vec::new();
        let mut now = p.clone();
        for _ in 0..2 {
            let q = real(&now);
            runs.push(SiwSolve {
                of: now.clone(),
                f: f.clone(),
                s: f.iter().map(|f| q.s_with(*f, true).map(size)).collect(),
            });
            let next = now.corrected(&runs);
            println!(
                "{:.1} -> {:.1} dB, {:.4?}",
                worst(&now),
                worst(&next),
                next.known
            );
            now = next;
        }
        assert!(worst(&p) > -13.0 && worst(&now) < -14.0);
    }

    /// The same from a 3D solve on file (TRACE_CSV, as `trace filter siw
    /// solve= csv=` writes it).
    #[test]
    #[ignore]
    fn a_solve_on_file_corrects_the_filter() {
        let p = SiwFilter::design(spec()).unwrap();
        let t = std::fs::read_to_string(std::env::var("TRACE_CSV").unwrap()).unwrap();
        let rows: Vec<Vec<f64>> = (t.lines().skip(1))
            .map(|l| l.split(',').map(|x| x.parse().unwrap()).collect())
            .collect();
        let run = SiwSolve {
            of: p.clone(),
            f: rows.iter().map(|r| r[0]).collect(),
            s: (rows.iter())
                .map(|r| [3, 4].map(|k| 10f64.powf(r[k] / 20.0)))
                .collect(),
        };
        let q = p.corrected(&[run]);
        println!(
            "{:.4?} open {:.3?} len {:.3?} miss {:.4}",
            q.known, q.open, q.len, q.miss
        );
        let mut m = p.clone();
        m.known = q.known.clone();
        m.settle();
        for r in rows.iter().step_by(3) {
            let v = m.s_with(r[0], true).map(|v| 20.0 * size(v).log10());
            println!(
                "{:.3}: fitted {:6.1} {:6.2}  solved {:6.1} {:6.2}",
                r[0], v[0], v[1], r[3], r[4]
            );
        }
    }

    #[test]
    fn an_siw_filter_reaches_the_ideal_response() {
        let t = std::time::Instant::now();
        let p = SiwFilter::design(spec()).unwrap();
        println!(
            "{:.1?}: a {} open {:.3?} more {:?} len {:.3?} taper {:?} miss {:.4} Q {:.0}",
            t.elapsed(),
            p.spec.a,
            p.open,
            p.more,
            p.len,
            p.taper,
            p.miss,
            p.spec.q()
        );
        assert!(p.miss < 0.025);
        let mid = -p.response(&[10.0])[0][1];
        let want = p.spec.band.mid_loss_db(p.spec.q());
        println!("loss {mid:.3} against {want:.3}");
        assert!((mid / want - 1.0).abs() < 0.15);
        for (q, w) in p.holes().iter().zip(p.holes().iter().skip(1)) {
            assert!((q[0] - w[0]).hypot(q[1] - w[1]) > 1.2 * q[2]);
        }
    }
}

#[cfg(test)]
mod line_loss {
    use crate::fem3d::*;
    use crate::filter_line::Sub;

    /// A straight 50 ohm microstrip's copper loss: the 3D solver's against
    /// the 2D one's (a minute).
    #[test]
    #[ignore]
    fn a_line_loses_the_same_in_3d() {
        const MM: f64 = 1e-3;
        let sub = Sub {
            strip: false,
            er: 3.66,
            tand: 0.0,
            h: 0.508,
            t: 0.035,
            rough: 0.0,
            sigma: crate::filter_line::COPPER,
        };
        let w = sub.width(50.0).unwrap();
        let (l, _) = sub.single(w).unwrap();
        let long = if std::env::var_os("TRACE_LINE_HFSS").is_some() {
            40.0
        } else {
            10.0
        };
        let (half, top) = (5.0, 5.0);
        let port = |high| Port {
            name: if high { "P2" } else { "P1" }.into(),
            axis: 0,
            high,
            lo: [0.0, 0.0],
            hi: [half * MM, top * MM],
            mode: Mode::Tem { signal: 1 },
            deembed: 0.0,
            passive: false,
        };
        let v = w / 2.0;
        let mut m = Model {
            spec_ghz: None,
            lo: [0.0; 3],
            hi: [long * MM, half * MM, top * MM],
            walls: [
                Wall::Pec,
                Wall::Pec,
                Wall::Magnetic,
                Wall::Pec,
                Wall::Pec,
                Wall::Pec,
            ],
            er: 1.0,
            solids: vec![crate::antenna::dbox(
                [0.0; 3],
                [long, half, sub.h],
                sub.er,
                0.0,
            )],
            sheets: vec![crate::antenna::sheet(
                sub.h,
                &[[0.0, 0.0], [long, 0.0], [long, v], [0.0, v]],
                1,
            )],
            ports: vec![port(false), port(true)],
            copper: Some(Copper {
                rough_um: 0.0,
                sigma: crate::filter_line::COPPER,
                walls: [false, false, false, false, true, false],
            }),
            lumped: Vec::new(),
        };
        for thick in [false, true] {
            if thick {
                m.sheets.clear();
                let mut b =
                    crate::antenna::dbox([0.0, 0.0, sub.h], [long, v, sub.h + sub.t], 1.0, 0.0);
                b.fill = Fill::Pec { net: 1 };
                m.solids.push(b);
            }
            if let Ok(p) = std::env::var("TRACE_LINE_HFSS") {
                let s = Setup {
                    f_adapt: 4.0,
                    sweep: (1..=8).map(f64::from).collect(),
                    also: vec![1.0, 8.0],
                    delta_s: 0.002,
                    interp_tol: 0.0,
                    order: 2,
                    ..Default::default()
                };
                let t = crate::hfss::script(&m, &s, "Trace: a straight line's loss").script;
                std::fs::write(format!("{p}_{thick}.py"), t).unwrap();
                continue;
            }
            for n in [15_000, 60_000, 240_000] {
                let s = Setup {
                    f_adapt: 4.0,
                    sweep: vec![1.0, 4.0],
                    max_unknowns: n,
                    max_passes: 14,
                    delta_s: 1e-5,
                    interp_tol: 0.0,
                    order: 2,
                    ..Default::default()
                };
                let r = solve(&m, &s, |_| true).unwrap();
                for (i, f) in r.f.iter().enumerate() {
                    let lost = |k: usize| r.s[i][k].re.powi(2) + r.s[i][k].im.powi(2);
                    let got = -10.0 * (lost(0) + lost(2)).log10() / (long * MM);
                    let net = 8.686 * l.r_ghz * f.sqrt() / (2.0 * l.z0);
                    println!(
                        "thick {thick} {} unknowns, {f} GHz: 3D {got:.3} dB/m, 2D {net:.3}",
                        r.passes.last().unwrap().unknowns
                    );
                }
            }
        }
    }
}
