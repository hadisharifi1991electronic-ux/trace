//! Wide-band hybrids of strips over each other between two planes: the
//! quarter-wave coupler whose halves are a quarter turn apart, and with a
//! folded pair (Schiffman's) after one half and a longer line after the
//! other, the one that adds and subtracts.
//!
//! The strips' impedances come from the charge on their faces (moments,
//! the planes as images), the response from a net of coupled lines solved
//! whole. `hybrid` tunes them and gives them its commands and window.

use crate::divider::c;
use crate::filter_line::Sub;
use crate::hybrid::{Ask, Kind, S};
use faer::c64;
use std::f64::consts::PI;

const MM: f64 = 1e-3;
const C0: f64 = 299_792_458.0;
const ETA: f64 = 376.730_313;
type P = [f64; 2];

/// Two strips over each other: width and how far their middles are apart
/// to the side, mm.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pair {
    pub w: f64,
    pub off: f64,
    /// Skin loss, even and odd: Np/m at 1 GHz on smooth copper.
    skin: [f64; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wide {
    kind: Kind,
    sub: Sub,
    mid: f64,
    z0: f64,
    feed: f64,
    n: usize,
    /// Even and odd impedance of the coupler's sections, outer ones first,
    /// up to the middle.
    pub z: Vec<P>,
    /// Each section's length, mm.
    pub len: f64,
    /// The bit of each port's line next to the coupler, as narrow as its
    /// strips so the two layers' copper hardly faces there: its length
    /// makes up for the corner.
    pub neck: f64,
    /// The folded pair: impedances and length; and how much longer the
    /// other half's line is.
    pub fold: P,
    pub fold_len: f64,
    pub extra: f64,
    /// What corners and all else add to the lines, of a 3D solve: shifts of
    /// the even, odd and necks' impedances and the length (logarithms), and
    /// at each end of the coupler pF to ground and between the strips; of
    /// the folded pair the same, and its other line's mm.
    pub stray: Vec<f64>,
    /// What a solve found beyond even those: at each frequency, on top.
    pub rest: Vec<(f64, S)>,
    /// Of real copper, and of copper without thickness that acts the same.
    pub real: Cut,
    thin: Cut,
    /// Strips squarely over each other: mean impedance (falling), and even
    /// over odd, the most there is.
    most: Vec<P>,
}

/// The widths that give the impedances.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cut {
    pub w0: f64,
    /// Impedance of a line as narrow as the coupler's ends.
    neck_z: f64,
    pub pairs: Vec<Pair>,
    pub fold: Pair,
}

/// What a 3D model holds: all of it, or one of the two parts the adding and
/// subtracting one has beside its coupler, between two ports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Block {
    All,
    Fold,
    /// The other half's long line.
    Long,
}

/// Copper of one layer, one net: closed outlines.
pub struct Plan {
    pub frame: [f64; 4],
    /// Layer (0 upper, 1 lower), net (1, 2), outline.
    pub copper: Vec<(usize, u32, Vec<P>)>,
    /// Port by port: on the right side?, its reach from and to, its net.
    pub ports: Vec<(bool, P, u32)>,
    /// Rows of ground vias: from x, to x, y.
    pub walls: Vec<[f64; 3]>,
    /// The folded pair's via.
    pub via: Option<P>,
    /// Middle lines of all of it, with their widths.
    paths: Vec<(Vec<P>, f64)>,
}

#[derive(Default)]
struct Net {
    /// Upper from, to, lower from, to; impedances, length, loss.
    pairs: Vec<([usize; 4], P, f64, [f64; 2])>,
    /// From, to, impedance, length.
    one: Vec<(usize, usize, f64, f64)>,
    /// At two places: pF of each to ground and between them.
    lumps: Vec<(usize, usize, P)>,
}

/// Impedances of a strip `w` by `t` whose near face is `s`/2 off the middle
/// between planes `b` apart: alone, or (even, odd) with its like turned half
/// about the middle, `off` to the side. In air.
fn moments(b: f64, s: f64, t: f64, w: f64, off: f64, alone: bool) -> P {
    const N: usize = 14;
    let mut seg: Vec<(P, P)> = Vec::new();
    let mut face = |a: P, z: P, n: usize| {
        let at = |i: usize| {
            let u = (1.0 - (PI * i as f64 / n as f64).cos()) / 2.0;
            [a[0] + (z[0] - a[0]) * u, a[1] + (z[1] - a[1]) * u]
        };
        seg.extend((0..n).map(|i| (at(i), at(i + 1))));
    };
    let (x, y) = ([off / 2.0 - w / 2.0, off / 2.0 + w / 2.0], (b + s) / 2.0);
    if t > 0.0 {
        let q = [[x[0], y], [x[1], y], [x[1], y + t], [x[0], y + t]];
        for i in 0..4 {
            face(q[i], q[(i + 1) % 4], if i % 2 == 0 { N } else { 4 });
        }
    } else {
        face([x[0], y], [x[1], y], 2 * N);
    }
    const G: [P; 4] = [
        [0.069_431_844_2, 0.173_927_422_6],
        [0.330_009_478_2, 0.326_072_577_4],
        [0.669_990_521_8, 0.326_072_577_4],
        [0.930_568_155_8, 0.173_927_422_6],
    ];
    // What a segment's charge gives at `o`: the planes' images smooth, the
    // logarithm itself exactly.
    let k = PI / b;
    let gives = |o: P, p: P, q: P| {
        let l = (q[0] - p[0]).hypot(q[1] - p[1]);
        let smooth: f64 = (G.iter())
            .map(|[u, m]| {
                let at = [p[0] + (q[0] - p[0]) * u, p[1] + (q[1] - p[1]) * u];
                let (dx, dz) = (k * (o[0] - at[0]), k * (o[1] - at[1]));
                let r2 = (dx * dx + dz * dz) / 2.0;
                let near = if r2 < 1e-12 {
                    1.0
                } else {
                    (dx.cosh() - dz.cos()) / r2
                };
                m * ((dx.cosh() - (k * (o[1] + at[1])).cos()) / near).ln()
            })
            .sum();
        let d = [(q[0] - p[0]) / l, (q[1] - p[1]) / l];
        let v = [o[0] - p[0], o[1] - p[1]];
        let u = v[0] * d[0] + v[1] * d[1];
        let h = (v[0] * d[1] - v[1] * d[0]).abs().max(1e-12);
        let f = |y: f64| y * (y * y + h * h).ln() - 2.0 * y + 2.0 * h * (y / h).atan();
        smooth * l - (f(u) - f(u - l) + l * (k * k / 2.0).ln())
    };
    let n = seg.len();
    let mid = |i: usize| {
        let (p, q) = seg[i];
        [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0]
    };
    let turned = |p: P| [-p[0], b - p[1]];
    let of = |sign: f64| {
        let mut m: Vec<Vec<f64>> = (0..n)
            .map(|i| {
                let o = mid(i);
                let mut r: Vec<f64> = (seg.iter())
                    .map(|(p, q)| {
                        let own = gives(o, *p, *q);
                        let like = if sign == 0.0 {
                            0.0
                        } else {
                            sign * gives(o, turned(*p), turned(*q))
                        };
                        (own + like) / (4.0 * PI)
                    })
                    .collect();
                r.push(1.0);
                r
            })
            .collect();
        for i in 0..n {
            let big = (i..n).max_by(|a, b| m[*a][i].abs().total_cmp(&m[*b][i].abs()));
            m.swap(i, big.unwrap_or(i));
            let top = m[i].clone();
            for r in m.iter_mut().skip(i + 1) {
                let k = r[i] / top[i];
                (r.iter_mut().zip(&top).skip(i)).for_each(|(a, b)| *a -= k * b);
            }
        }
        let mut q = vec![0.0; n];
        for i in (0..n).rev() {
            let s: f64 = (i + 1..n).map(|j| m[i][j] * q[j]).sum();
            q[i] = (m[i][n] - s) / m[i][i];
        }
        let all: f64 = (seg.iter().zip(&q))
            .map(|((p, r), q)| q * (r[0] - p[0]).hypot(r[1] - p[1]))
            .sum();
        ETA / all
    };
    if alone {
        [of(0.0); 2]
    } else {
        [of(1.0), of(-1.0)]
    }
}

/// Where `f`, falling, passes nought.
fn falls(mut lo: f64, mut hi: f64, f: impl Fn(f64) -> f64) -> f64 {
    for _ in 0..22 {
        let m = (lo + hi) / 2.0;
        if f(m) > 0.0 {
            lo = m;
        } else {
            hi = m;
        }
    }
    (lo + hi) / 2.0
}

/// A line of runs across and along, `w` wide, its outer corners notched.
fn ribbon(p: &[P], w: f64) -> Vec<P> {
    let h = w / 2.0;
    let n = p.len();
    let dir = |i: usize| {
        let d = [p[i + 1][0] - p[i][0], p[i + 1][1] - p[i][1]];
        let l = d[0].hypot(d[1]);
        [d[0] / l, d[1] / l]
    };
    let side = |s: f64| {
        let mut o: Vec<P> = Vec::new();
        for i in 0..n {
            let (a, b) = (dir(i.max(1) - 1), dir(i.min(n - 2)));
            let left = |d: P| [-d[1] * s * h, d[0] * s * h];
            let (la, lb) = (left(a), left(b));
            let turn = a[0] * b[1] - a[1] * b[0];
            if i == 0 || i == n - 1 || turn.abs() < 1e-9 {
                o.push([p[i][0] + la[0], p[i][1] + la[1]]);
                continue;
            }
            let q = [p[i][0] + la[0] + lb[0], p[i][1] + la[1] + lb[1]];
            if turn * s > 0.0 {
                o.push(q);
            } else {
                // The outer corner loses a square, so the bend passes a
                // wave on (a slanted cut would do, but no grid follows it).
                // In 3D four such bends send back -39 dB up to 4 GHz with
                // 0.7 of the width gone, -30 with half, -23 uncut.
                let cut = 0.7 * w;
                let (p, r) = (
                    [q[0] - a[0] * cut, q[1] - a[1] * cut],
                    [q[0] + b[0] * cut, q[1] + b[1] * cut],
                );
                o.extend([p, [p[0] + r[0] - q[0], p[1] + r[1] - q[1]], r]);
            }
        }
        o
    };
    let mut o = side(1.0);
    o.extend(side(-1.0).into_iter().rev());
    o
}

fn long(p: &[P]) -> f64 {
    (p.windows(2))
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum()
}

/// A line without the last `l` of it (or the first), and that.
fn parted(p: &[P], l: f64, first: bool) -> (Vec<P>, Vec<P>) {
    let mut p = p.to_vec();
    if first {
        p.reverse();
    }
    let n = p.len();
    let (a, b) = (p[n - 2], p[n - 1]);
    let u = 1.0 - (l / long(&[a, b])).min(0.9);
    let m = [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u];
    p[n - 1] = m;
    (p, vec![m, b])
}

impl Wide {
    pub fn new(a: &Ask) -> Result<Wide, String> {
        let s = a.sub;
        if !s.strip || a.mid <= 0.0 || a.mid + 2.0 * s.t >= 0.8 * s.h {
            return Err(
                "Strips over each other lie between two planes, with a thin sheet between them."
                    .into(),
            );
        }
        if a.branches != 1 && a.branches != 3 {
            return Err("One section, or three.".into());
        }
        let quarter = C0 / 1e6 / (2.0 * (a.lo + a.hi)) / s.er.sqrt();
        let pair = |k: f64| {
            let r = ((1.0 + k) / (1.0 - k)).sqrt();
            [a.z0 * r, a.z0 / r]
        };
        let mut w = Wide {
            kind: a.kind,
            sub: s,
            mid: a.mid,
            z0: a.z0,
            feed: a.feed,
            n: a.branches,
            z: if a.branches == 1 {
                vec![pair(0.72)]
            } else {
                vec![pair(0.2), pair(0.84)]
            },
            len: quarter,
            neck: 0.1 * quarter,
            fold: pair(0.46),
            fold_len: quarter,
            extra: 3.0 * quarter,
            stray: vec![0.0; if a.kind == Kind::Wide180 { 12 } else { 6 }],
            rest: Vec::new(),
            real: Cut::default(),
            thin: Cut::default(),
            most: (0..12)
                .map(|i| {
                    let w = 0.1 * s.h * 1.3f64.powi(i);
                    let of = |t| moments(s.h, a.mid, t, w, 0.0, false);
                    let ([e, o], [p, q]) = (of(s.t.max(1e-3)), of(0.0));
                    let mean = ((e * o).sqrt() + (p * q).sqrt()) / 2.0;
                    [mean / s.er.sqrt(), 0.98 * (e / o).min(p / q)]
                })
                .collect(),
        };
        // Losses are wanted before the sizes are.
        w.real.pairs = vec![Pair::default(); w.z.len()];
        w.real.neck_z = 1.4 * a.z0;
        Ok(w)
    }

    fn half(&self) -> bool {
        self.kind == Kind::Wide180
    }

    /// What is tuned, as logarithms.
    pub fn free(&self) -> Vec<f64> {
        let mut o: Vec<f64> = self.z.iter().flatten().copied().collect();
        o.extend([self.len, self.neck]);
        if self.half() {
            o.extend([self.fold[0], self.fold[1], self.fold_len, self.extra]);
        }
        o.iter().map(|v| v.ln()).collect()
    }

    pub fn put(&mut self, x: &[f64]) {
        let mut x = x.iter().map(|v| v.exp());
        let mut next = |v: &mut f64| *v = x.next().unwrap_or(*v);
        self.z.iter_mut().flatten().for_each(&mut next);
        next(&mut self.len);
        next(&mut self.neck);
        if self.half() {
            self.fold.iter_mut().for_each(&mut next);
            next(&mut self.fold_len);
            next(&mut self.extra);
        }
    }

    /// How far the tuned impedances are beyond what the strips can give
    /// (0: not at all), as a logarithm.
    pub fn beyond(&self) -> f64 {
        let one = |[e, o]: &P| {
            let (mean, m) = ((e * o).sqrt(), &self.most);
            let i = m.partition_point(|p| p[0] > mean).clamp(1, m.len() - 1);
            let (a, b) = (m[i - 1], m[i]);
            let u = (a[0] - mean) / (a[0] - b[0]);
            let most = a[1] + (b[1] - a[1]) * u;
            let r = (e / o).ln();
            // (Nor is odd ever above even.)
            (r - most.max(1.0).ln()).max(-r).max(0.0)
        };
        let fold = if self.half() { one(&self.fold) } else { 0.0 };
        self.z.iter().map(one).fold(fold, f64::max)
    }

    /// Numbers to give back: impedances and lengths.
    pub fn values(&self) -> Vec<f64> {
        (self.free().iter())
            .map(|v| (v.exp() * 1000.0).round() / 1000.0)
            .collect()
    }

    fn pair(&self, [e, o]: P, t: f64) -> Result<Pair, String> {
        let (b, s, k) = (self.sub.h, self.mid, self.sub.er.sqrt());
        let (mean, ratio) = ((e * o).sqrt() * k, e / o);
        let wide = |off: f64| {
            falls(0.02 * b, 4.0 * b, |w| {
                let [e, o] = moments(b, s, t, w, off, false);
                (e * o).sqrt() - mean
            })
        };
        let ratio_at = |off: f64| {
            let [e, o] = moments(b, s, t, wide(off), off, false);
            e / o
        };
        if ratio_at(0.0) < ratio {
            return Err(format!(
                "Strips {s} mm apart couple too little for {e:.0} and {o:.0} ohm: a thinner sheet between them, or planes farther apart."
            ));
        }
        let off = falls(0.0, 3.0 * b, |x| ratio_at(x) - ratio);
        let w = wide(off);
        // Copper a little less on every face: what the skin adds (Wheeler).
        let d = 2e-4 * b;
        let less = (t - 2.0 * d).max(0.0);
        let (a, c) = (
            moments(b, s, t, w, off, false),
            moments(b + 2.0 * d, s + 2.0 * d, less, w - 2.0 * d, off, false),
        );
        let rs = (PI * 1e9 * 4e-7 * PI * crate::field::RHO).sqrt();
        let skin = |i: usize| rs * k / (2.0 * a[i] * ETA) * ((c[i] - a[i]) / (d * MM));
        Ok(Pair {
            w,
            off,
            skin: [skin(0), skin(1)],
        })
    }

    /// The sizes that give the impedances.
    pub fn settle(&mut self) -> Result<(), String> {
        // (In whole µm, so the copper meets the board's edge.)
        self.neck = self.neck_len();
        for v in [
            &mut self.len,
            &mut self.neck,
            &mut self.fold_len,
            &mut self.extra,
        ] {
            *v = (*v * 1000.0).round() / 1000.0;
        }
        let cut = |t: f64| -> Result<Cut, String> {
            let (b, k) = (self.sub.h, self.sub.er.sqrt());
            let w0 = falls(0.02 * b, 4.0 * b, |w| {
                moments(b, self.mid, t, w, 0.0, true)[0] - self.z0 * k
            });
            let pairs: Vec<Pair> = (self.z.iter())
                .map(|z| self.pair(*z, t))
                .collect::<Result<_, _>>()?;
            Ok(Cut {
                w0,
                neck_z: moments(b, self.mid, t, pairs[0].w, 0.0, true)[0] / k,
                pairs,
                fold: if self.half() {
                    self.pair(self.fold, t)?
                } else {
                    Pair::default()
                },
            })
        };
        let (real, thin) = (cut(self.sub.t.max(1e-3))?, cut(0.0)?);
        (self.real, self.thin) = (real, thin);
        Ok(())
    }

    fn gamma(&self, f: f64, skin: f64) -> c64 {
        let s = &self.sub;
        let deep = (crate::field::RHO / (PI * f * 1e9 * 4e-7 * PI)).sqrt() * 1e6;
        let rough = 1.0 + 2.0 / PI * (1.4 * (s.rough / deep).powi(2)).atan();
        let b = 2.0 * PI * f * 1e9 * s.er.sqrt() / C0;
        c(b * s.tand / 2.0 + skin * f.sqrt() * rough, b) * c(MM, 0.0)
    }

    /// The folded pair between places `a` and `b`, joined at `v`.
    fn folded(&self, a: usize, b: usize, v: usize, net: &mut Net) {
        let q = &self.stray;
        let z = [self.fold[0] * q[6].exp(), self.fold[1] * q[7].exp()];
        let len = self.fold_len * q[8].exp();
        (net.pairs).push(([a, v, b, v], z, len, self.real.fold.skin));
        net.lumps.push((a, b, [q[9], q[10]]));
    }

    /// The lines between places; ports are the first four (of one part, the
    /// first two).
    fn net(&self, of: Block) -> Net {
        let n = self.n;
        let (up, low) = (|i: usize| 4 + 2 * i, |i: usize| 5 + 2 * i);
        let q = &self.stray;
        let mut net = Net::default();
        if of != Block::All {
            let (_, runs) = self.block(of, &self.real);
            if of == Block::Long {
                net.one.push((0, 1, self.z0, long(&runs[0]) + q[11]));
            } else {
                net.one.push((0, 4, self.z0, long(&runs[0])));
                net.one.push((5, 1, self.z0, long(&runs[1])));
                self.folded(4, 5, 6, &mut net);
            }
            return net;
        }
        for i in 0..n {
            let k = i.min(n - 1 - i);
            let z = [self.z[k][0] * q[0].exp(), self.z[k][1] * q[1].exp()];
            let skin = self.real.pairs[k].skin;
            net.pairs.push((
                [up(i), up(i + 1), low(i), low(i + 1)],
                z,
                self.len * q[3].exp(),
                skin,
            ));
        }
        let one = &mut net.one;
        let r = self.runs(&self.real);
        // After the coupler's places the necks' far ends.
        let (first, last) = (6 + 2 * n, 10 + 2 * n);
        let neck = self.neck_len();
        for (i, end) in [up(0), low(0), up(n), low(n)].into_iter().enumerate() {
            let far = if i == 2 && self.half() { last } else { i };
            one.push((end, first + i, self.real.neck_z * q[2].exp(), neck));
            let more = if i == 1 && self.half() { q[11] } else { 0.0 };
            one.push((first + i, far, self.z0, long(&r[i]) - neck + more));
        }
        if self.half() {
            // In, out, and where the two are joined.
            let [a, b, v] = [last, last + 1, last + 2];
            one.push((b, 2, self.z0, long(&r[4])));
            self.folded(a, b, v, &mut net);
        }
        net.lumps.push((4, 5, [q[4], q[5]]));
        net.lumps.push((4 + 2 * n, 5 + 2 * n, [q[4], q[5]]));
        net
    }

    /// S at `f` GHz, the ports' lines included.
    pub fn s(&self, f: f64) -> S {
        let mut s = self.lines(f, Block::All);
        let r = &self.rest;
        if r.is_empty() {
            return s;
        }
        let k = r
            .partition_point(|v| v.0 < f)
            .clamp(1, (r.len() - 1).max(1));
        let (a, b) = (&r[k - 1], &r[k.min(r.len() - 1)]);
        let u = ((f - a.0) / (b.0 - a.0).max(1e-9)).clamp(0.0, 1.0);
        for (i, row) in s.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v += a.1[i][j] * c(1.0 - u, 0.0) + b.1[i][j] * c(u, 0.0);
            }
        }
        s
    }

    /// The same of lines and strays alone; of one part (ports 1 and 2).
    pub fn lines(&self, f: f64, of: Block) -> S {
        let Net { pairs, one, lumps } = self.net(of);
        let zero = c(0.0, 0.0);
        let n = 1
            + (pairs.iter().flat_map(|p| p.0))
                .chain(one.iter().map(|l| l.0.max(l.1)))
                .max()
                .unwrap_or(3)
                .max(3);
        let mut y = vec![vec![zero; n]; n];
        let line = |z: f64, len: f64, skin: f64| {
            let g = self.gamma(f, skin) * c(len, 0.0);
            // (exp of a and -a, a complex)
            let e = c(g.im.cos(), g.im.sin()) * c(g.re.exp(), 0.0);
            let i = c(1.0, 0.0) / e;
            let sh = (e - i) * c(0.5 * z, 0.0);
            ((e + i) * c(0.5, 0.0) / sh, c(1.0, 0.0) / sh)
        };
        for ([a, b, p, q], z, len, skin) in pairs {
            let ((ye, me), (yo, mo)) = (line(z[0], len, skin[0]), line(z[1], len, skin[1]));
            let h = c(0.5, 0.0);
            let (own, own_far) = ((ye + yo) * h, (me + mo) * h);
            let (cross, cross_far) = ((ye - yo) * h, (me - mo) * h);
            for (i, k, u, v) in [(a, b, p, q), (b, a, q, p), (p, q, a, b), (q, p, b, a)] {
                y[i][i] += own;
                y[i][k] -= own_far;
                y[i][u] += cross;
                y[i][v] -= cross_far;
            }
        }
        // (A line alone loses about what the middle of the folded pair's
        // two ways does.)
        let skin = self.real.pairs.first().map_or(0.0, |p| p.skin[0]);
        for (a, b, z, len) in one {
            let (t, m) = line(z, len, skin);
            y[a][a] += t;
            y[b][b] += t;
            y[a][b] -= m;
            y[b][a] -= m;
        }
        // (pF at so many GHz, siemens)
        let mut lump = |a: usize, b: usize, [own, across]: P| {
            let w = 2.0 * PI * f * 1e-3;
            let (g, m) = (c(0.0, w * own), c(0.0, w * across));
            for (i, k) in [(a, b), (b, a)] {
                y[i][i] += g + m;
                y[i][k] -= m;
            }
        };
        for (a, b, v) in lumps {
            lump(a, b, v);
        }
        crate::hybrid::scattered(y, self.z0)
    }

    /// Middle lines from the ports in: port 1's, port 2's, from the
    /// coupler's upper right end on, port 4's, and from the folded pair to
    /// port 3.
    fn runs(&self, cut: &Cut) -> [Vec<P>; 5] {
        let e = self.apart();
        let all = self.len * self.n as f64;
        let y = cut.pairs[0].off / 2.0;
        let one = vec![[-self.feed, e], [0.0, e], [0.0, y]];
        if !self.half() {
            let far = all + self.feed;
            return [
                one,
                vec![[-self.feed, -e], [0.0, -e], [0.0, -y]],
                vec![[far, e], [all, e], [all, y]],
                vec![[far, -e], [all, -e], [all, -y]],
                Vec::new(),
            ];
        }
        let (x1, x2) = (all + e, self.right());
        let q = cut.fold.off / 2.0;
        let on = vec![[all, y], [all, 2.0 * e + q], [x1, 2.0 * e + q]];
        let out = vec![[x1, 2.0 * e - q], [x1, e], [x2, e]];
        // The other half's line, longer by so much, in bends downward, under
        // the fourth port's: so the coupler's ends are all alike.
        let y2 = -3.0 * e;
        let more = self.extra + long(&on) + long(&out) - (-y2 - y) - x2;
        let room = ((x2 - e) / (2.0 * e)).floor().max(1.0);
        let n = (more / (5.0 * e)).ceil().clamp(1.0, room);
        let deep = more / (2.0 * n);
        let mut two = vec![[x2, y2]];
        let step = (x2 - e) / (2.0 * n);
        for i in 0..n as usize {
            let x = x2 - e / 2.0 - 2.0 * i as f64 * step;
            let b = x - step;
            two.extend([[x, y2], [x, y2 - deep], [b, y2 - deep], [b, y2]]);
        }
        two.extend([[0.0, y2], [0.0, -y]]);
        [one, two, on, vec![[x2, -e], [all, -e], [all, -y]], out]
    }

    /// One part's frame and its lines alone, from its first port.
    fn block(&self, of: Block, cut: &Cut) -> ([f64; 4], Vec<Vec<P>>) {
        let e = self.apart();
        let [_, mut two, on, _, out] = self.runs(cut);
        let x1 = out[0][0];
        if of == Block::Fold {
            let y = on[2][1];
            let from = x1 - e;
            return (
                [from, 0.0, self.right(), 3.0 * e],
                vec![vec![[from, y], [x1, y]], out],
            );
        }
        two.reverse();
        let from = e / 2.0;
        two[0] = [from, two[1][1]];
        two.remove(1);
        let low = two.iter().map(|p| p[1]).fold(0.0, f64::min);
        ([from, low - e, self.right(), -2.0 * e], vec![two])
    }

    /// Its coupler alone: the one whose halves are a quarter turn apart.
    pub fn coupler(&self) -> Wide {
        let mut w = self.clone();
        w.kind = Kind::Wide90;
        w.stray.truncate(6);
        w.rest.clear();
        w
    }

    /// The strays of a part, from S of it alone: the coupler's own, or those
    /// that make the part act as found between its two ports.
    pub fn learn_block(&mut self, of: Block, found: &[(f64, S)]) {
        self.rest.clear();
        if of == Block::All {
            let mut w = self.coupler();
            w.learn(found);
            self.stray[..6].copy_from_slice(&w.stray);
            return;
        }
        let at = if of == Block::Fold { 6..11 } else { 11..12 };
        let from = self.stray[at.clone()].to_vec();
        let miss = |x: &[f64]| {
            let mut w = self.clone();
            w.stray[at.clone()].copy_from_slice(x);
            let mut o: Vec<f64> = (found.iter())
                .flat_map(|(f, v)| {
                    let s = w.lines(*f, of);
                    [(0, 0), (1, 0), (1, 1)]
                        .map(|(a, b)| v[a][b] - s[a][b])
                        .into_iter()
                        .flat_map(|d| [d.re, d.im])
                })
                .collect();
            o.extend(x.iter().zip(&from).map(|(a, b)| 0.03 * (a - b)));
            o
        };
        let x = crate::coupler::least_squares(&miss, from.clone(), 40);
        self.stray[at].copy_from_slice(&x);
    }

    /// The strays that make it act as S found by a solve, port by port.
    pub fn learn(&mut self, found: &[(f64, S)]) {
        let from = self.stray.clone();
        let miss = |x: &[f64]| {
            let mut w = self.clone();
            w.stray = x.to_vec();
            // What should be small tells most.
            let mut o: Vec<f64> = (found.iter())
                .flat_map(|(f, v)| {
                    let s = w.lines(*f, Block::All);
                    (0..16).flat_map(move |i| {
                        let (a, b) = (i / 4, i % 4);
                        let d = v[a][b] - s[a][b];
                        let k = if a == b || a + b == 3 { 3.0 } else { 1.0 };
                        [k * d.re, k * d.im]
                    })
                })
                .collect();
            // (None of them large: what lines cannot say goes to `rest`.)
            let much = (x.iter().zip(&from).enumerate())
                .map(|(i, (a, b))| if i == 11 { 0.05 } else { 0.4 } * (a - b));
            o.extend(much);
            o
        };
        self.stray = crate::coupler::least_squares(&miss, from.clone(), 40);
        self.rest = (found.iter())
            .map(|(f, v)| {
                let mut d = self.lines(*f, Block::All);
                for (d, v) in d.iter_mut().flatten().zip(v.iter().flatten()) {
                    *d = *v - *d;
                }
                (*f, d)
            })
            .collect();
    }

    /// How long the necks are.
    fn neck_len(&self) -> f64 {
        self.neck.clamp(0.2, 0.8 * self.apart())
    }

    /// Between lines that should not hear each other.
    fn apart(&self) -> f64 {
        (2.5 * self.sub.h).max(3.5)
    }

    fn right(&self) -> f64 {
        self.len * self.n as f64 + 2.0 * self.apart() + self.fold_len + 1.0
    }

    pub fn plan(&self, thin: bool) -> Plan {
        self.plan_of(thin, Block::All)
    }

    fn plan_of(&self, thin: bool, of: Block) -> Plan {
        let cut = if thin { &self.thin } else { &self.real };
        let e = self.apart();
        let all = self.len * self.n as f64;
        let runs = self.runs(cut);
        let mut paths: Vec<(usize, u32, Vec<P>, f64)> = Vec::new();
        let half = self.half();
        // Ends squared off, so a line that leaves across is met in full.
        let square = |layer, net, x: f64, y: f64, w: f64, h: f64| {
            (layer, net, vec![[x - h, y], [x + h, y]], w)
        };
        if of == Block::All {
            for (i, r) in runs.iter().enumerate().filter(|r| !r.1.is_empty()) {
                let (layer, net) = [(0, 1), (1, 2), (0, 1), (1, 2), (1, 1)][i];
                if i == 4 {
                    paths.push((layer, net, r.clone(), cut.w0));
                    continue;
                }
                // (One goes on from the coupler, the others come to it.)
                let (line, neck) = parted(r, self.neck_len(), i == 2 && half);
                paths.push((layer, net, line, cut.w0));
                paths.push((layer, net, neck, cut.pairs[0].w));
            }
            for i in 0..self.n {
                let p = cut.pairs[i.min(self.n - 1 - i)];
                let (a, b) = (self.len * i as f64, self.len * (i + 1) as f64);
                for (l, s) in [(0, 0.5), (1, -0.5)] {
                    let y = s * p.off;
                    paths.push((l, 1 + l as u32, vec![[a, y], [b, y]], p.w));
                }
            }
            let end = cut.pairs[0];
            for x in [0.0, all] {
                paths.push(square(0, 1, x, end.off / 2.0, end.w, end.w / 2.0));
                paths.push(square(1, 2, x, -end.off / 2.0, end.w, end.w / 2.0));
            }
        } else {
            let layers: &[usize] = if of == Block::Fold { &[0, 1] } else { &[1] };
            for (l, r) in layers.iter().zip(self.block(of, cut).1) {
                paths.push((*l, 1, r, cut.w0));
            }
        }
        let mut via = None;
        if half && of != Block::Long {
            let (x1, y, p) = (all + e, 2.0 * e, cut.fold);
            let b = x1 + self.fold_len;
            for (l, s) in [(0, 0.5), (1, -0.5)] {
                let h = y + s * p.off;
                paths.push((l, 1, vec![[x1, h], [b, h]], p.w));
                // Both reach the via.
                let r = (p.off + p.w) / 2.0;
                paths.push((l, 1, vec![[b - 0.3, y - r], [b - 0.3, y + r]], 0.6));
            }
            paths.push(square(1, 1, x1, y - p.off / 2.0, p.w, cut.w0 / 2.0));
            via = Some([b - 0.3, y]);
        }
        let mut walls = Vec::new();
        let (frame, ports) = if of != Block::All {
            let f = self.block(of, cut).0;
            let y = [f[1], f[3]];
            (f, vec![(false, y, 1), (true, y, 1)])
        } else if half {
            let low = runs[1].iter().map(|p| p[1]).fold(0.0, f64::min);
            let f = [-self.feed, low - e, self.right(), 3.0 * e];
            walls.extend([[all + e / 2.0, f[2], 0.0], [e / 2.0, f[2], -2.0 * e]]);
            let ports = vec![
                (false, [0.0, f[3]], 1),
                (true, [f[1], -2.0 * e], 2),
                (true, [0.0, f[3]], 1),
                (true, [-2.0 * e, 0.0], 2),
            ];
            (f, ports)
        } else {
            let f = [-self.feed, -2.0 * e, all + self.feed, 2.0 * e];
            let (u, d) = ([0.0, f[3]], [f[1], 0.0]);
            let ports = vec![(false, u, 1), (false, d, 2), (true, u, 1), (true, d, 2)];
            (f, ports)
        };
        let mut copper = Vec::new();
        for (l, net) in [(0, 1), (1, 1), (1, 2)] {
            let q: Vec<Vec<P>> = (paths.iter())
                .filter(|p| (p.0, p.1) == (l, net))
                .map(|p| ribbon(&p.2, p.3))
                .collect();
            copper.extend(joined(q).into_iter().map(|q| (l, net, q)));
        }
        Plan {
            frame,
            copper,
            ports,
            walls,
            via,
            paths: paths.into_iter().map(|p| (p.2, p.3)).collect(),
        }
    }

    /// `real`: the copper as made (its thickness is the caller's), else
    /// sheets that act like it.
    fn build(&self, real: bool, of: Block) -> crate::fem3d::Model {
        use crate::antenna::{dbox, sheet};
        use crate::fem3d::{Copper, Fill, Mode, Model, Port, Shape, Sheet, Solid, Wall};
        let p = self.plan_of(!real, of);
        let (s, f) = (&self.sub, p.frame);
        let mut z = [(s.h + self.mid) / 2.0, (s.h - self.mid) / 2.0];
        let faces = z;
        if real {
            // Thickness is added upward.
            z[1] -= s.t;
        }
        let mut solids = vec![dbox([f[0], f[1], 0.0], [f[2], f[3], s.h], s.er, s.tand)];
        if let Some(v) = p.via {
            solids.push(Solid {
                shape: Shape::Cyl {
                    axis: 2,
                    c: v.map(|v| v * MM),
                    r: 0.15 * MM,
                    lo: faces[1] * MM,
                    hi: faces[0] * MM,
                },
                fill: Fill::Pec { net: 1 },
            });
        }
        let mut sheets: Vec<Sheet> = (p.copper.iter())
            .map(|(l, net, q)| sheet(z[*l], q, *net))
            .collect();
        for [a, b, y] in &p.walls {
            sheets.push(Sheet {
                axis: 1,
                at: y * MM,
                poly: [[*a, 0.0], [*b, 0.0], [*b, s.h], [*a, s.h]]
                    .map(|p| p.map(|v| v * MM))
                    .to_vec(),
                holes: Vec::new(),
                disc: None,
                net: 0,
            });
        }
        let ports = (p.ports.iter().enumerate())
            .map(|(i, (high, y, net))| Port {
                name: format!("P{}", i + 1),
                axis: 0,
                high: *high,
                lo: [y[0] * MM, 0.0],
                hi: [y[1] * MM, s.h * MM],
                mode: Mode::Tem { signal: *net },
                deembed: 0.0,
                passive: false,
            })
            .collect();
        Model {
            spec_ghz: None,
            lo: [f[0] * MM, f[1] * MM, 0.0],
            hi: [f[2] * MM, f[3] * MM, s.h * MM],
            walls: [Wall::Pec; 6],
            er: s.er,
            solids,
            sheets,
            ports,
            copper: Some(Copper {
                rough_um: s.rough,
                sigma: crate::filter_line::COPPER,
                walls: [false, false, false, false, true, true],
            }),
            lumped: Vec::new(),
        }
    }

    pub fn model(&self, of: Block) -> crate::fem3d::Model {
        self.build(false, of)
    }

    /// A grid with a line on every edge of the copper, however near two of
    /// them come: one that merges lines takes a twentieth of the copper. By
    /// the edges its cells are `fine` times the height between the planes.
    pub fn mesh(&self, hi: f64, of: Block, fine: f64) -> crate::fem3d::Mesh {
        let p = self.plan_of(true, of);
        let f = p.frame;
        let step = C0 / 1e6 / hi / self.sub.er.sqrt() / 7.0;
        let fine = fine * self.sub.h;
        let mut at = [vec![f[0], f[2]], vec![f[1], f[3]]];
        for q in p.copper.iter().flat_map(|c| &c.2) {
            (0..2).for_each(|k| at[k].push(q[k]));
        }
        for [a, b, y] in &p.walls {
            at[0].extend([*a, *b]);
            at[1].push(*y);
        }
        if let Some(v) = p.via {
            (0..2).for_each(|k| at[k].extend([v[k] - 0.15, v[k], v[k] + 0.15]));
        }
        let [x, y] = at.map(|mut v| {
            v.sort_by(f64::total_cmp);
            v.dedup_by(|a, b| (*a - *b).abs() < 2e-5);
            let mut o = vec![v[0]];
            for g in v.windows(2) {
                // Small by the copper's edges, twice as large each time away
                // from them: with one cell from edge to wall a line across
                // the board came out at 45 ohm, and sent back -20 dB.
                let half = (g[1] - g[0]) / 2.0;
                let (mut at, mut d) = (vec![0.0], fine);
                while d < step && at[at.len() - 1] + 1.5 * d < half {
                    at.push(at[at.len() - 1] + d);
                    d *= 2.0;
                }
                let end = at[at.len() - 1];
                let n = (2.0 * (half - end) / step.min(d)).ceil().max(1.0);
                let mid = (1..n as usize).map(|i| g[0] + end + 2.0 * (half - end) * i as f64 / n);
                o.extend(at.iter().skip(1).map(|a| g[0] + a));
                o.extend(mid);
                o.extend(at.iter().rev().map(|a| g[1] - a));
            }
            o.iter().map(|v| v * MM).collect::<Vec<f64>>()
        });
        let (h, m) = (self.sub.h, self.mid);
        let low = (h - m) / 2.0;
        let z = [0.0, 0.6 * low, low, low + m, h - 0.6 * low, h].map(|v| v * MM);
        crate::fem3d::grid_warped(&x, &y, &z, |p| p)
    }

    /// For HFSS: real copper.
    pub fn made(&self) -> crate::fem3d::Model {
        self.build(true, Block::All)
    }

    /// Ground vias: along the board's edge and in the rows between lines.
    pub fn fence(&self, hi: f64) -> Vec<P> {
        let p = self.plan(false);
        let f = p.frame;
        let step = (C0 / 1e6 / hi / self.sub.er.sqrt() / 10.0).clamp(0.8, 2.5);
        let m = 0.6;
        let mut rows: Vec<[P; 2]> = (p.walls.iter())
            .map(|w| [[w[0], w[2]], [w[1] - m, w[2]]])
            .collect();
        let (a, b) = ([f[0] + m, f[1] + m], [f[2] - m, f[3] - m]);
        rows.extend([
            [a, [b[0], a[1]]],
            [[a[0], b[1]], b],
            [a, [a[0], b[1]]],
            [[b[0], a[1]], b],
        ]);
        let mut o: Vec<P> = Vec::new();
        for [a, b] in rows {
            let n = (long(&[a, b]) / step).ceil().max(1.0) as usize;
            for i in 0..=n {
                let u = i as f64 / n as f64;
                let q = [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u];
                let clear = |w: f64| w / 2.0 + 0.3 + 0.4 * self.sub.h;
                let near = p.paths.iter().any(|(r, w)| {
                    (r.windows(2)).any(|s| crate::fdtd::seg_dist(q, s[0], s[1]) < clear(*w))
                });
                let twice = |v: &P| (v[0] - q[0]).hypot(v[1] - q[1]) < 0.7;
                if !near && !o.iter().any(twice) {
                    o.push(q);
                }
            }
        }
        o
    }

    pub fn to_board(&self, hi: f64) -> crate::Board {
        use crate::divider::{area, bare_board, corners, via};
        use crate::{LayerKind, Length, Net, StackLayer};
        let p = self.plan(false);
        let mut b = bare_board(&self.sub, &p.frame);
        let mm = Length::from_mm;
        let (foil, core) = (b.stackup.layers[0].clone(), b.stackup.layers[1].clone());
        let foil = |name: &str| StackLayer {
            name: name.into(),
            kind: LayerKind::Copper,
            ..foil.clone()
        };
        let core = |name: &str, h: f64| StackLayer {
            name: name.into(),
            thickness: mm(h),
            ..core.clone()
        };
        let h = (self.sub.h - self.mid) / 2.0;
        b.stackup.layers = vec![
            foil("Top"),
            core("Core 1", h),
            foil("Upper lines"),
            core("Between", self.mid),
            foil("Lower lines"),
            core("Core 2", h),
            foil("Bottom"),
        ];
        for name in ["A", "B"] {
            b.nets.push(Net {
                name: name.into(),
                ..Default::default()
            });
        }
        for (l, net, q) in p.copper {
            area(&mut b, 1 + l as u8, net, vec![q]);
        }
        for l in [0, 3] {
            area(&mut b, l, 0, vec![corners(&p.frame)]);
        }
        for v in self.fence(hi) {
            via(&mut b, v, 0.3, 0.6);
        }
        if let Some(v) = p.via {
            // Through the thin sheet alone.
            via(&mut b, v, 0.3, 0.6);
            if let Some(v) = b.geometry.vias.last_mut() {
                (v.net, v.from_layer, v.to_layer) = (Some(1), 1, 2);
            }
        }
        crate::connectivity::analyse(&mut b);
        b.rules = crate::rules::filled(&b);
        b
    }

    pub fn sizes(&self) -> Vec<(String, String)> {
        let pair = |p: &Pair, z: &P| {
            format!(
                "{:.3} mm wide, {:.3} mm aside ({:.1} and {:.1} ohm)",
                p.w, p.off, z[0], z[1]
            )
        };
        let f = self.plan(false).frame;
        let h = (self.sub.h - self.mid) / 2.0;
        let mut o = vec![
            (
                "Board".into(),
                format!("{:.1} x {:.1} mm", f[2] - f[0], f[3] - f[1]),
            ),
            (
                "Sheets".into(),
                format!("{h:.3}, {:.3} and {h:.3} mm", self.mid),
            ),
            (
                "Ports' lines".into(),
                format!("{:.3} mm wide", self.real.w0),
            ),
            (
                "Last bit to the coupler".into(),
                format!(
                    "{:.3} mm wide, {:.3} mm long",
                    self.real.pairs[0].w,
                    self.neck_len()
                ),
            ),
        ];
        let names: &[&str] = if self.n == 1 {
            &["Coupler"]
        } else {
            &["Outer sections", "Middle section"]
        };
        for ((n, p), z) in names.iter().zip(&self.real.pairs).zip(&self.z) {
            o.push(((*n).into(), pair(p, z)));
        }
        o.push(("Each section".into(), format!("{:.3} mm long", self.len)));
        if self.half() {
            o.push(("Folded pair".into(), pair(&self.real.fold, &self.fold)));
            o.push((
                "Folded pair, length".into(),
                format!("{:.3} mm", self.fold_len),
            ));
            o.push((
                "The other line".into(),
                format!("{:.3} mm longer", self.extra),
            ));
        }
        o
    }

    pub fn warnings(&self, least: f64) -> Vec<String> {
        let r = &self.real;
        let thin = (r.pairs.iter().map(|p| p.w))
            .chain(self.half().then_some(r.fold.w))
            .chain([r.w0])
            .fold(f64::MAX, f64::min);
        let mut o = Vec::new();
        if thin < least {
            o.push(format!(
                "Strips of {thin:.3} mm, narrower than {least} mm: planes farther apart, with the sheet between the strips as it is."
            ));
        }
        let mut more = self.clone();
        for z in &mut more.z {
            *z = [z[0] * 1.02, z[1] / 1.02];
        }
        if more.beyond() > 0.0 {
            o.push(format!(
                "The strips couple as much as {} mm between them lets them: a thinner sheet there would do better.",
                self.mid
            ));
        }
        if self.len < 2.0 * self.sub.h {
            o.push(
                "A section is hardly longer than the board is thick: corners will count for much. A thinner board."
                    .into(),
            );
        }
        o
    }
}

/// Outlines joined where they touch.
fn joined(q: Vec<Vec<P>>) -> Vec<Vec<P>> {
    use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
    use i_overlay::float::single::SingleFloatOverlay;
    let none: Vec<Vec<P>> = Vec::new();
    // One way round, all of them.
    let q: Vec<Vec<P>> = (q.into_iter())
        .map(|mut p| {
            let n = p.len();
            let two: f64 = (0..n)
                .map(|i| p[i][0] * p[(i + 1) % n][1] - p[(i + 1) % n][0] * p[i][1])
                .sum();
            if two < 0.0 {
                p.reverse();
            }
            p
        })
        .collect();
    let near = |v: f64| (v * 1e5).round() / 1e5;
    (q.overlay(&none, OverlayRule::Union, FillRule::NonZero)
        .into_iter())
    .filter_map(|s| s.into_iter().next())
    .map(|r| r.into_iter().map(|p| p.map(near)).collect())
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against a grid of the field, and one strip in the middle by Cohn.
    #[test]
    fn strips_impedances() {
        let k = 3f64.sqrt();
        let [e, o] = moments(1.0, 0.08, 0.0, 0.29, 0.04, false).map(|z| z / k);
        assert!((e - 127.0).abs() < 2.0 && (o - 21.5).abs() < 0.5, "{e} {o}");
        // Two at one place are one: half its impedance each... twice.
        let [e, _] = moments(1.524, 1e-3, 0.0, 1.0, 0.0, false).map(|z| z / k);
        assert!((e - 99.2).abs() < 0.6, "{e}");
        let [a, _] = moments(1.524, 0.0, 0.0, 1.0, 0.0, true).map(|z| z / k);
        assert!((a - 49.6).abs() < 0.3, "{a}");
    }

    #[test]
    fn a_ribbon_keeps_its_width() {
        let q = ribbon(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]], 1.0);
        assert!(q
            .iter()
            .any(|p| (p[0] - 9.5).abs() < 1e-9 && (p[1] - 0.5).abs() < 1e-9));
        assert!(!q.iter().any(|p| (p[0] - 10.5).abs() < 1e-9 && p[1] < 0.0));
    }

    /// Every edge of the copper on a line of the grid, near as two come.
    #[test]
    fn a_grid_on_every_edge() {
        for k in [Kind::Wide90, Kind::Wide180] {
            let mut w = Wide::new(&Ask::new(k)).unwrap();
            w.settle().unwrap();
            let m = w.mesh(4.0, Block::All, 9.0);
            for q in w.plan(true).copper.iter().flat_map(|c| &c.2) {
                for i in 0..2 {
                    let on = |n: &[f64; 3]| (n[i] / MM - q[i]).abs() < 3e-5;
                    assert!(m.nodes.iter().any(on), "{k:?} {q:?}");
                }
            }
            assert!(m.tets.len() < 80_000, "{}", m.tets.len());
        }
    }
}
