//! Log-periodic dipole antennas on a board: each dipole's arms on opposite
//! sides, the feed two strips over each other, driven at the short end.
//!
//! Sized after Carrel's figures (each dipole `tau` times the one behind it,
//! `sigma` their spacing), then solved as wires: sinusoids on every dipole,
//! all coupled to all, joined by the feed line. So the long dipoles behind
//! the working ones have the currents they really have at 3/2 and 5/2 waves.

use crate::divider::outlines;
use crate::filter_copper::Rect;
use crate::filter_line::Sub;
use faer::prelude::*;
use faer::{c64, Mat};
use std::f64::consts::PI;

const MM: f64 = 1e-3;
/// Light, mm GHz.
const C: f64 = 299.792_458;
const Z_AIR: f64 = 376.730_313;

fn c(re: f64, im: f64) -> c64 {
    c64::new(re, im)
}

/// What is wanted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ask {
    /// The band, GHz.
    pub lo: f64,
    pub hi: f64,
    /// Each dipole's length over the one's behind it.
    pub tau: f64,
    /// Their distance over twice the longer one's length.
    pub sigma: f64,
    /// What feeds it, ohm.
    pub z0: f64,
    /// The board; `h` is its thickness, a strip of the feed on either side.
    pub sub: Sub,
    /// A dipole's length over its strip's width.
    pub slim: f64,
    /// The narrowest strip, mm.
    pub least: f64,
}

impl Default for Ask {
    fn default() -> Ask {
        Ask {
            lo: 1.0,
            hi: 6.0,
            tau: 0.88,
            sigma: 0.10,
            z0: 50.0,
            sub: Sub {
                strip: false,
                er: 3.66,
                tand: 0.0037,
                h: 0.762,
                t: 0.035,
                rough: 0.5,
                sigma: crate::filter_line::COPPER,
            },
            slim: 45.0,
            least: 0.3,
        }
    }
}

/// One dipole, mm: its place along the feed from the longest one, from the
/// middle to a tip, its strip's width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rod {
    pub x: f64,
    pub arm: f64,
    pub w: f64,
}

#[derive(Clone, Debug)]
pub struct Made {
    pub ask: Ask,
    /// The longest first.
    pub rods: Vec<Rod>,
    /// The feed's strips' width.
    pub boom: f64,
    /// The feed goes on behind the longest dipole and is shorted there, mm.
    pub tail: f64,
    /// And in front of the shortest one, to the port.
    pub nose: f64,
}

/// At one frequency.
#[derive(Clone, Debug)]
pub struct At {
    pub f: f64,
    pub s11: c64,
    /// Towards the short end: against a source of the same power spread
    /// evenly, all that is lost and sent back counted (`gain`) and not
    /// (`directivity`), dBi.
    pub gain: f64,
    pub directivity: f64,
    /// Over the strongest behind (within 60 degrees of straight back), dB.
    pub front_back: f64,
    /// Beam widths at half power, degrees: in the plane of the board and
    /// square to it.
    pub beam: [f64; 2],
    /// Of the power taken, what is sent out.
    pub efficiency: f64,
    /// Current at each dipole's middle, for 1 W.
    pub feed: Vec<c64>,
    currents: Vec<Vec<c64>>,
    step: Vec<f64>,
}

/// What the 3D solver says.
#[derive(Clone, Debug)]
pub struct Solved {
    pub s11: Vec<(f64, c64)>,
    /// At the one frequency asked for, dBi and dB.
    pub gain: f64,
    pub front_back: f64,
    /// How much S still moved in the last pass.
    pub moved: f64,
}

impl At {
    pub fn s11_db(&self) -> f64 {
        20.0 * size(self.s11).max(1e-9).log10()
    }

    pub fn vswr(&self) -> f64 {
        let r = size(self.s11).min(0.9999);
        (1.0 + r) / (1.0 - r)
    }
}

/// Every other dipole hangs on the feed the other way round.
fn turn(i: usize) -> f64 {
    if i.is_multiple_of(2) {
        1.0
    } else {
        -1.0
    }
}

fn size(v: c64) -> f64 {
    v.re.hypot(v.im)
}

/// Gauss points on -1..1.
const GAUSS: [(f64, f64); 6] = [
    (-0.932_469_514_203_152, 0.171_324_492_379_170),
    (-0.661_209_386_466_265, 0.360_761_573_048_139),
    (-0.238_619_186_083_197, 0.467_913_934_572_691),
    (0.238_619_186_083_197, 0.467_913_934_572_691),
    (0.661_209_386_466_265, 0.360_761_573_048_139),
    (0.932_469_514_203_152, 0.171_324_492_379_170),
];

/// Integral over the triangle-like half sinusoid of e^{-jkR}/R, from a
/// point at `z0` and `rho` aside: `up` rises from `a` to `b`, else falls.
/// In u, z = z0 + rho sinh u, the peak at the point is gone.
fn reach(k: f64, z0: f64, rho: f64, a: f64, b: f64, up: bool) -> c64 {
    let (ua, ub) = (((a - z0) / rho).asinh(), ((b - z0) / rho).asinh());
    let (m, h) = ((ua + ub) / 2.0, (ub - ua) / 2.0);
    let d = b - a;
    let mut o = c(0.0, 0.0);
    for (x, w) in GAUSS {
        let u = m + h * x;
        let z = z0 + rho * u.sinh();
        let r = rho * u.cosh();
        let s = (k * if up { z - a } else { b - z }).sin() / (k * d).sin();
        o += c((k * r).cos(), -(k * r).sin()) * c(w * h * s, 0.0);
    }
    o
}

/// How much less voltage a strip's charge makes for the board it lies on,
/// per charge a length, times 2 pi eps0. The board under the strip counts by
/// its flux across, beside it by its flux along; a strip narrower than the
/// board is thick sees half a space of it, out to that thickness.
fn helped(er: f64, h: f64, w: f64) -> f64 {
    if er <= 1.0 {
        return 0.0;
    }
    let most = (er - 1.0) / (er + 1.0);
    let thin = 2.0 * PI * ((1.0 - 1.0 / er) / 4.0 + (er - 1.0) / (PI * PI)) * h / w;
    most * (thin / most).ln_1p()
}

/// The feed: impedance, permittivity it acts with, loss (neper per mm at 1
/// GHz, of the copper and of the board).
#[derive(Clone, Copy, Debug)]
struct Feed {
    z: f64,
    e: f64,
    copper: f64,
    board: f64,
}

impl Made {
    /// Two strips over each other: a plane halfway between them changes
    /// nothing, so each is a microstrip over half the board.
    fn feed(&self) -> Option<Feed> {
        let s = &self.ask.sub;
        let half = Sub {
            h: s.h / 2.0,
            strip: false,
            ..*s
        };
        let l = half.line(self.boom)?;
        let rs = (PI * 1e9 * 4e-7 * PI / s.sigma).sqrt();
        Some(Feed {
            z: 2.0 * l.z0,
            e: l.eeff,
            copper: rs / (self.boom * MM) / (2.0 * l.z0) * MM * 1.3,
            board: PI / C * l.eeff.sqrt() * s.tand * s.er * (l.eeff - 1.0)
                / (l.eeff * (s.er - 1.0).max(1e-9)),
        })
    }

    pub fn feed_ohms(&self) -> f64 {
        self.feed().map_or(0.0, |f| f.z)
    }

    /// All of it over the band.
    pub fn over(&self, f: &[f64]) -> Vec<At> {
        let Some(line) = self.feed() else {
            return Vec::new();
        };
        crate::reflectless::at_once(f, &|f| self.one(*f, &line))
            .into_iter()
            .flatten()
            .collect()
    }

    pub fn at(&self, f: f64) -> Option<At> {
        self.one(f, &self.feed()?)
    }

    /// How many sinusoids on half of a dipole.
    fn cuts(&self, f: f64, arm: f64) -> usize {
        ((arm * f / C * 12.0).ceil() as usize).max(3)
    }

    /// The dipoles as wires: currents for a volt at the middle of one after
    /// the other. Currents are alike on both arms, so half of them are told.
    fn wires(&self, f: f64) -> (Vec<usize>, Mat<c64>) {
        let k = 2.0 * PI * f / C;
        let s = &self.ask.sub;
        let cuts: Vec<usize> = self.rods.iter().map(|r| self.cuts(f, r.arm)).collect();
        let mut from = vec![0];
        for n in &cuts {
            from.push(from[from.len() - 1] + n);
        }
        let all = from[self.rods.len()];
        let rs = (PI * f * 1e9 * 4e-7 * PI / s.sigma).sqrt();
        let mut m: Mat<c64> = Mat::zeros(all, all);
        for (i, a) in self.rods.iter().enumerate() {
            let da = a.arm / cuts[i] as f64;
            for (j, b) in self.rods.iter().enumerate() {
                let db = b.arm / cuts[j] as f64;
                let rho = if i == j {
                    a.w / 4.0
                } else {
                    // (Its own width counts between near ones hardly at all.)
                    (a.x - b.x).abs()
                };
                // What the points of `b` do to each sinusoid of `a`.
                let n = cuts[j] as i64;
                let seen: Vec<Vec<c64>> = (0..cuts[i])
                    .map(|p| {
                        let z = p as f64 * da;
                        (-n..=n)
                            .map(|q| {
                                let z0 = q as f64 * db;
                                reach(k, z0, rho, z - da, z, true)
                                    + reach(k, z0, rho, z, z + da, false)
                            })
                            .collect()
                    })
                    .collect();
                let amp = c(0.0, Z_AIR / (4.0 * PI) / (k * db).sin());
                let turn = c(-2.0 * (k * db).cos(), 0.0);
                for (p, g) in seen.iter().enumerate() {
                    let one = |q: i64| {
                        let at = |q: i64| g[(q + n) as usize];
                        at(q - 1) + at(q + 1) + turn * at(q)
                    };
                    for q in 0..cuts[j] {
                        let q0 = q as i64;
                        let mut v = one(q0);
                        if q > 0 {
                            v += one(-q0);
                        }
                        m[(from[i] + p, from[j] + q)] = v * amp;
                    }
                }
            }
            // The copper's loss, crowded at the strip's edges, and the board.
            let r = 1.5 * rs / (2.0 * a.w) * da;
            let less = helped(s.er, s.h, a.w);
            // Charge is j I'/w; its voltage goes down by `less`.
            let x = Z_AIR / (2.0 * PI) * less / (k * da);
            let board = c(x * s.tand, x);
            for p in 0..cuts[i] {
                let at = from[i] + p;
                m[(at, at)] += c(r * 2.0 / 3.0, 0.0) + board * c(2.0, 0.0);
                // (The middle one has a neighbour on either side.)
                let side = if p == 0 { 2.0 } else { 1.0 };
                let v = c(r / 6.0, 0.0) - board;
                if p + 1 < cuts[i] {
                    m[(at, at + 1)] += v * c(side, 0.0);
                }
                if p > 0 {
                    m[(at, at - 1)] += v;
                }
            }
        }
        let n = self.rods.len();
        let mut rhs: Mat<c64> = Mat::zeros(all, n);
        for i in 0..n {
            rhs[(from[i], i)] = c(1.0, 0.0);
        }
        (from, m.partial_piv_lu().solve(&rhs))
    }

    /// The dipoles' own admittances, each at its middle, and what a volt on
    /// each (all others shorted) sends ahead.
    fn known(&self, f: f64) -> (Mat<c64>, Vec<c64>) {
        let n = self.rods.len();
        let k = 2.0 * PI * f / C;
        let (from, per_volt) = self.wires(f);
        let ahead = (0..n)
            .map(|j| {
                let mut sum = c(0.0, 0.0);
                for (i, r) in self.rods.iter().enumerate() {
                    let d = r.arm / (from[i + 1] - from[i]) as f64;
                    let own = 2.0 * (1.0 - (k * d).cos()) / (k * (k * d).sin());
                    let mut line = per_volt[(from[i], j)];
                    for p in from[i] + 1..from[i + 1] {
                        line += per_volt[(p, j)] * c(2.0, 0.0);
                    }
                    let p = k * r.x;
                    sum += line * c(p.cos(), p.sin()) * c(own, 0.0);
                }
                sum * c(turn(j), 0.0)
            })
            .collect();
        (Mat::from_fn(n, n, |i, j| per_volt[(from[i], j)]), ahead)
    }

    /// Reflection at the port and the gain ahead, dB, against what the
    /// others with it have.
    fn quick(&self, f: f64, line: &Feed, of: &(Mat<c64>, Vec<c64>)) -> [f64; 2] {
        let (zin, v) = self.fed(f, line, &of.0);
        let e = (of.1.iter().enumerate()).fold(c(0.0, 0.0), |s, (j, a)| s + *a * v[(j, 0)]);
        // |E|^2 for 1 W: E goes with k.
        let g = (size(e) * f).powi(2) / zin.re.max(1e-12);
        let r = size(self.back(zin));
        [r, 10.0 * (g * (1.0 - r * r)).max(1e-30).log10()]
    }

    /// Impedance at the port and the voltages along the feed for 1 A there.
    fn fed(&self, f: f64, line: &Feed, own: &Mat<c64>) -> (c64, Mat<c64>) {
        let n = self.rods.len();
        let g = c(
            line.copper * f.sqrt() + line.board * f,
            2.0 * PI * f / C * line.e.sqrt(),
        );
        let y0 = 1.0 / line.z;
        let two = |len: f64| {
            // e^{-g l}: y11 = y0 coth, y12 = -y0 / sinh.
            let e = c((-g.re * len).exp(), 0.0) * c((g.im * len).cos(), -(g.im * len).sin());
            let d = c(1.0, 0.0) - e * e;
            (
                (c(1.0, 0.0) + e * e) / d * c(y0, 0.0),
                c(-2.0 * y0, 0.0) * e / d,
            )
        };
        let mut y: Mat<c64> = Mat::zeros(n + 1, n + 1);
        for i in 0..n {
            for j in 0..n {
                y[(i, j)] = own[(i, j)] * c(turn(i) * turn(j), 0.0);
            }
        }
        if self.tail > 0.0 {
            y[(0, 0)] += two(self.tail).0;
        }
        for i in 0..n {
            let len = if i + 1 < n {
                self.rods[i + 1].x - self.rods[i].x
            } else {
                self.nose
            };
            let (own, over) = two(len.max(1e-3));
            y[(i, i)] += own;
            y[(i + 1, i + 1)] += own;
            y[(i, i + 1)] += over;
            y[(i + 1, i)] += over;
        }
        let mut rhs: Mat<c64> = Mat::zeros(n + 1, 1);
        rhs[(n, 0)] = c(1.0, 0.0);
        let v = y.partial_piv_lu().solve(&rhs);
        (v[(n, 0)], v)
    }

    fn back(&self, zin: c64) -> c64 {
        let z0 = c(self.ask.z0, 0.0);
        (zin - z0) / (zin + z0)
    }

    fn one(&self, f: f64, line: &Feed) -> Option<At> {
        let n = self.rods.len();
        let (from, per_volt) = self.wires(f);
        let own = Mat::from_fn(n, n, |i, j| per_volt[(from[i], j)]);
        let (zin, v) = self.fed(f, line, &own);
        let s11 = self.back(zin);
        // For 1 W in (peak values).
        let scale = (2.0 / zin.re.max(1e-12)).sqrt();
        let currents: Vec<Vec<c64>> = (0..n)
            .map(|i| {
                (from[i]..from[i + 1])
                    .map(|p| {
                        (0..n).fold(c(0.0, 0.0), |s, j| {
                            s + per_volt[(p, j)] * v[(j, 0)] * c(turn(j) * scale, 0.0)
                        })
                    })
                    .collect()
            })
            .collect();
        let step = (self.rods.iter().zip(&currents))
            .map(|(r, i)| r.arm / i.len() as f64)
            .collect();
        let mut o = At {
            f,
            s11,
            gain: 0.0,
            directivity: 0.0,
            front_back: 0.0,
            beam: [0.0; 2],
            efficiency: 0.0,
            feed: currents.iter().map(|i| i[0]).collect(),
            currents,
            step,
        };
        self.look(&mut o);
        o.s11.re.is_finite().then_some(o)
    }

    /// Power per steradian for 1 W in: `along` is the cosine to the beam,
    /// `beside` to the dipoles.
    fn sent(&self, o: &At, along: f64, beside: f64) -> f64 {
        let k = 2.0 * PI * o.f / C;
        let sin2 = 1.0 - beside * beside;
        if sin2 < 1e-9 {
            return 0.0;
        }
        let mut sum = c(0.0, 0.0);
        for (i, r) in self.rods.iter().enumerate() {
            let d = o.step[i];
            // A sinusoid's own pattern.
            let own = 2.0 * ((k * d * beside).cos() - (k * d).cos()) / (k * (k * d).sin() * sin2);
            let mut line = o.currents[i][0];
            for (n, v) in o.currents[i].iter().enumerate().skip(1) {
                line += *v * c(2.0 * (k * n as f64 * d * beside).cos(), 0.0);
            }
            let p = k * r.x * along;
            sum += line * c(p.cos(), p.sin()) * c(own, 0.0);
        }
        // E = j Z k / 4 pi * sin * that; U = E^2 / 2 Z.
        let e = Z_AIR * k / (4.0 * PI) * sin2.sqrt() * size(sum);
        e * e / (2.0 * Z_AIR)
    }

    /// dBi (what comes back at the port not counted) at `deg` off the beam:
    /// in the board's plane or square to it.
    pub fn cut(&self, o: &At, across: bool, deg: f64) -> f64 {
        let t = deg.to_radians();
        let u = self.sent(o, t.cos(), if across { 0.0 } else { t.sin() });
        10.0 * (4.0 * PI * u).max(1e-12).log10()
    }

    fn look(&self, o: &mut At) {
        // All that goes out: over the angle to the dipoles and round them.
        let (nt, np) = (48, 48);
        let mut out = 0.0;
        for i in 0..nt {
            let b = -1.0 + (f64::from(i) + 0.5) * 2.0 / f64::from(nt);
            let s = (1.0 - b * b).sqrt();
            for j in 0..np {
                // (Above and below the board alike.)
                let p = (f64::from(j) + 0.5) * PI / f64::from(np);
                out += self.sent(o, s * p.cos(), b);
            }
        }
        out *= 2.0 / f64::from(nt) * 2.0 * PI / f64::from(np);
        let ahead = self.cut(o, false, 0.0);
        o.efficiency = out;
        o.directivity = ahead - 10.0 * out.max(1e-12).log10();
        let took = 1.0 - size(o.s11).powi(2);
        o.gain = ahead + 10.0 * took.max(1e-9).log10();
        let back = (0..=12)
            .flat_map(|i| [(false, i), (true, i)])
            .map(|(a, i)| self.cut(o, a, 180.0 - 5.0 * f64::from(i)))
            .fold(-99.0, f64::max);
        o.front_back = ahead - back;
        for (k, across) in [false, true].into_iter().enumerate() {
            let mut last = ahead;
            let half = (1..=180).find_map(|i| {
                let d = f64::from(i);
                let now = self.cut(o, across, d);
                let hit = now < ahead - 3.0103;
                let t = d - (ahead - 3.0103 - now) / (last - now);
                last = now;
                hit.then_some(t)
            });
            o.beam[k] = 2.0 * half.unwrap_or(180.0);
        }
    }

    /// Frequencies over the band, evenly in the logarithm.
    pub fn sweep(&self, n: usize) -> Vec<f64> {
        let r = (self.ask.hi / self.ask.lo).ln();
        (0..n)
            .map(|i| self.ask.lo * (r * i as f64 / (n - 1).max(1) as f64).exp())
            .collect()
    }

    /// How many frequencies tell all of the band: several a dipole.
    pub fn points(&self) -> usize {
        (self.rods.len() * 4).clamp(41, 161)
    }

    /// The worst standing wave ratio, the least and the most gain.
    pub fn worst(of: &[At]) -> [f64; 3] {
        of.iter().fold([1.0, 99.0, -99.0], |w, a| {
            [w[0].max(a.vswr()), w[1].min(a.gain), w[2].max(a.gain)]
        })
    }

    /// From the longest dipole's tail to the port, and tip to tip, mm.
    pub fn size(&self) -> [f64; 2] {
        let last = self.rods[self.rods.len() - 1];
        [
            self.tail + last.x + self.nose + self.boom / 2.0,
            2.0 * self.rods[0].arm,
        ]
    }

    pub fn sizes(&self) -> Vec<(String, String)> {
        let [l, w] = self.size();
        let mut v = vec![
            ("Dipoles".to_string(), format!("{}", self.rods.len())),
            ("Length x width".into(), format!("{l:.1} x {w:.1} mm")),
            (
                "Feed strips".into(),
                format!("{:.2} mm wide, {:.0} ohm", self.boom, self.feed_ohms()),
            ),
            ("Shorted behind".into(), format!("{:.2} mm", self.tail)),
        ];
        for (i, r) in self.rods.iter().enumerate() {
            v.push((
                format!("Dipole {}", i + 1),
                format!("at {:.2}, arm {:.2}, wide {:.2} mm", r.x, r.arm, r.w),
            ));
        }
        v
    }

    /// Copper on the top (0) and the bottom, mm; the beam goes to +x.
    pub fn copper(&self) -> [Vec<Rect>; 2] {
        let b = self.boom / 2.0;
        let end = self.rods[self.rods.len() - 1].x + self.nose;
        [1.0, -1.0].map(|side| {
            let mut o = vec![[-self.tail, -b, end, b]];
            for (i, r) in self.rods.iter().enumerate() {
                let up = side * if i.is_multiple_of(2) { 1.0 } else { -1.0 };
                let (p, q) = (up * r.arm, 0.0);
                o.push([r.x - r.w / 2.0, p.min(q), r.x + r.w / 2.0, p.max(q)]);
            }
            o
        })
    }

    /// The board: x and y from and to, mm.
    pub fn frame(&self) -> Rect {
        let end = self.rods[self.rods.len() - 1].x + self.nose;
        let m = 3.0;
        let y = self.rods[0].arm + m;
        [-self.tail.max(self.rods[0].w / 2.0) - m, -y, end, y]
    }

    /// For the 3D solver and HFSS.
    pub fn model(&self) -> crate::fem3d::Model {
        use crate::antenna::{dbox, sheet};
        use crate::fem3d::{Copper, Lumped, Model, Wall};
        let s = &self.ask.sub;
        let f = self.frame();
        let air = 0.25 * C / self.ask.lo;
        let mut sheets = Vec::new();
        for (k, of) in self.copper().into_iter().enumerate() {
            let nets = vec![1; of.len()];
            for ring in outlines(&of, &nets, 1) {
                sheets.push(sheet([s.h, 0.0][k], &ring, k as u32 + 1));
            }
        }
        // The short behind.
        if self.tail > 0.0 {
            let mut q = sheet(0.0, &[], 1);
            (q.axis, q.at) = (0, -self.tail * MM);
            let b = self.boom / 2.0 * MM;
            q.poly = vec![[-b, 0.0], [b, 0.0], [b, s.h * MM], [-b, s.h * MM]];
            sheets.push(q);
            for q in &mut sheets {
                q.net = 1;
            }
        }
        let b = self.boom / 2.0;
        Model {
            spec_ghz: None,
            lo: [(f[0] - air) * MM, (f[1] - air) * MM, -air * MM],
            hi: [(f[2] + air) * MM, (f[3] + air) * MM, (s.h + air) * MM],
            walls: [Wall::Radiation; 6],
            er: 1.0,
            solids: vec![dbox([f[0], f[1], 0.0], [f[2], f[3], s.h], s.er, s.tand)],
            sheets,
            ports: Vec::new(),
            copper: Some(Copper {
                rough_um: s.rough,
                sigma: s.sigma,
                walls: [false; 6],
            }),
            lumped: vec![Lumped {
                film: false,
                name: "P1".into(),
                axis: 0,
                z: f[2] * MM,
                lo: [-b * MM, 0.0],
                hi: [b * MM, s.h * MM],
                dir: 1,
                r: self.ask.z0,
            }],
        }
    }

    /// The solver's start: lines along every strip's edges, and across them
    /// lines that lean in from tip to tip as the dipoles get shorter. (Lines
    /// square to the board's sides would need ten times the cells, or lose
    /// most of the dipoles.)
    fn mesh(&self) -> crate::fem3d::Mesh {
        let m = self.model();
        let f = self.frame();
        let wave = C / self.ask.hi;
        // From a to b, each step up to 2.4 times the last, none over `most`.
        let out = |a: f64, b: f64, first: f64, most: f64| -> Vec<f64> {
            let (d, mut at, mut step) = ((b - a).abs(), vec![0.0], first);
            while at[at.len() - 1] < d {
                at.push(at[at.len() - 1] + step);
                step = (step * 2.4).min(most);
            }
            let k = d / at[at.len() - 1];
            at[1..]
                .iter()
                .map(|v| a + (b - a).signum() * v * k)
                .collect()
        };
        let most = wave / 3.0;
        let last = self.rods[self.rods.len() - 1];
        let mut x = vec![f[0], -self.tail, f[2]];
        for r in &self.rods {
            x.extend([r.x - r.w / 2.0, r.x + r.w / 2.0]);
        }
        x.sort_by(f64::total_cmp);
        x.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        let mut fine = Vec::new();
        for w in x.windows(2) {
            let n = ((w[1] - w[0]) / (wave / 6.0)).ceil().max(1.0);
            fine.extend((0..n as usize).map(|i| w[0] + (w[1] - w[0]) * i as f64 / n));
        }
        fine.push(f[2]);
        let (lo, hi) = (m.lo.map(|v| v / MM), m.hi.map(|v| v / MM));
        fine.extend(out(f[0], lo[0], wave / 12.0, most));
        fine.extend(out(f[2], hi[0], last.w.max(1.0) * 2.0, most));
        let s = self.ask.sub.h;
        let mut z = vec![0.0, s];
        z.extend(out(0.0, lo[2], 1.5 * s, most));
        z.extend(out(s, hi[2], 1.5 * s, most));
        // Across: 0..1 over the feed, 1..2 along the arms, 2..3 on to the
        // board's side, 3..4 to the wall.
        // (Square over each strip, leaning only between them.)
        let tips: Vec<[f64; 2]> = (self.rods.iter())
            .flat_map(|r| [[r.x - r.w / 2.0, r.arm], [r.x + r.w / 2.0, r.arm]])
            .collect();
        let arm = |x: f64| {
            if x <= tips[0][0] {
                return tips[0][1];
            }
            (tips.windows(2))
                .find(|w| x <= w[1][0] + 1e-9)
                .map_or(last.arm, |w| {
                    let t = ((x - w[0][0]) / (w[1][0] - w[0][0])).clamp(0.0, 1.0);
                    w[0][1] + (w[1][1] - w[0][1]) * t
                })
        };
        let b = self.boom / 2.0;
        let long = self.rods[0].arm;
        let own = |t: f64| vec![b + (long - b) * t];
        let mut across = vec![0.0, b];
        for t in out(0.0, 1.0, (1.5 * self.boom / long).min(0.3), 0.3) {
            across.extend(own(t));
        }
        let beside = long + (f[3] - long) / 2.0;
        across.extend([beside, f[3]]);
        across.extend(out(f[3], hi[1], wave / 12.0, most));
        let mut y: Vec<f64> = across.iter().map(|v| -v).chain(across.clone()).collect();
        for v in [&mut fine, &mut y, &mut z] {
            v.sort_by(f64::total_cmp);
            v.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        }
        crate::fem3d::grid_warped(&fine, &y, &z, |[x, y, z]| {
            let (a, t) = (arm(x), y.abs());
            let at = if t <= b {
                t
            } else if t <= long * (1.0 - 1e-9) {
                b + (a - b) * (t - b) / (long - b)
            } else if t <= f[3] {
                a + (f[3] - a) * (t - long) / (f[3] - long)
            } else {
                t
            };
            // (Nodes meant for an edge are on it to the last bit.)
            [x * MM, at.copysign(y) * MM, z * MM]
        })
    }

    pub fn setup(&self, unknowns: usize) -> crate::fem3d::Setup {
        let start = (unknowns > 0).then(|| self.mesh());
        crate::fem3d::Setup {
            start,
            f_adapt: self.ask.hi,
            sweep: self.sweep(41),
            max_unknowns: unknowns,
            max_passes: 12,
            z_ref: Some(self.ask.z0),
            delta_s: 0.02,
            ..Default::default()
        }
    }

    /// The full-wave solver on the copper, its gain at `at` GHz.
    pub fn solve(
        &self,
        unknowns: usize,
        at: f64,
        progress: impl FnMut(&str) -> bool,
    ) -> Result<Solved, String> {
        use crate::{farfield, fem3d};
        let model = self.model();
        let mut set = self.setup(unknowns);
        set.sweep.push(at);
        set.sweep.sort_by(f64::total_cmp);
        set.fields = Some(fem3d::FieldAsk {
            f_ghz: at,
            port: 0,
            points: 2_000_000,
            weights: Vec::new(),
            each: None,
            planes: Vec::new(),
        });
        let sol = fem3d::solve(&model, &set, progress)?;
        let s11: Vec<(f64, c64)> = (sol.f.iter().zip(&sol.s))
            .map(|(f, s)| (*f, s[0]))
            .collect();
        let near = s11
            .iter()
            .min_by(|a, b| (a.0 - at).abs().total_cmp(&(b.0 - at).abs()));
        let g = sol.fields.as_ref().ok_or("no fields kept")?;
        let ff = farfield::compute(&model, g, near.map(|s| size(s.1)), 5.0)?;
        let to = |theta: f64, phi: f64| {
            let near = |v: &[f64], x: f64| {
                let d = |i: &usize| (v[*i] - x).abs();
                (0..v.len())
                    .min_by(|a, b| d(a).total_cmp(&d(b)))
                    .unwrap_or(0)
            };
            let k = near(&ff.theta, theta) * ff.phi.len() + near(&ff.phi, phi);
            farfield::db(ff.realised_gain(k))
        };
        // The beam goes to +x.
        let gain = to(90.0, 0.0);
        let back = (-12..=12)
            .map(|i| 5.0 * f64::from(i))
            .flat_map(|d| [to(90.0, 180.0 + d), to(90.0 + d, 180.0)])
            .fold(-99.0, f64::max);
        Ok(Solved {
            s11,
            gain,
            front_back: gain - back,
            moved: sol.passes.last().and_then(|p| p.delta_s).unwrap_or(1.0),
        })
    }

    pub fn script(&self, name: &str) -> crate::hfss::Export {
        let mut setup = self.setup(600_000);
        setup.f_adapt = self.ask.hi;
        setup.also = vec![self.ask.lo, (self.ask.lo * self.ask.hi).sqrt()];
        let n = 201;
        setup.sweep = (0..n)
            .map(|i| {
                let t = f64::from(i) / f64::from(n - 1);
                self.ask.lo * 0.9 + (self.ask.hi * 1.05 - self.ask.lo * 0.9) * t
            })
            .collect();
        let opt = crate::hfss::Options {
            name: name.into(),
            ..Default::default()
        };
        crate::hfss::script_with(&self.model(), &setup, "Trace: log-periodic antenna", &opt)
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut v = Vec::new();
        let a = &self.ask;
        let last = self.rods[self.rods.len() - 1];
        if last.arm < 1.5 * self.boom {
            v.push("The shortest dipoles are little longer than the feed is wide: a thinner board gives a narrower feed.".into());
        }
        if self.rods.iter().filter(|r| r.w <= a.least * 1.001).count() > 2 {
            v.push("The shortest dipoles are as narrow as allowed.".into());
        }
        if a.sigma < 0.05 || a.tau < 0.8 {
            v.push("With so few dipoles at work the gain is low and uneven.".into());
        }
        v
    }

    /// As a board. The feed's two strips are one net: they meet behind.
    pub fn to_board(&self) -> crate::Board {
        use crate::divider::{area, bare_board, via};
        let mut b = bare_board(&self.ask.sub, &self.frame());
        b.nets[0].name = "RF".into();
        for (k, of) in self.copper().into_iter().enumerate() {
            for ring in outlines(&of, &vec![1; of.len()], 1) {
                area(&mut b, k as u8, 0, vec![ring]);
            }
        }
        if self.tail > 0.0 {
            let d = 0.3;
            let n = (self.boom / 0.8).floor().max(1.0) as usize;
            for i in 0..n {
                let y = self.boom * ((i as f64 + 0.5) / n as f64 - 0.5);
                via(&mut b, [-self.tail + d, y], d, 0.5);
            }
        }
        crate::connectivity::analyse(&mut b);
        b.rules = crate::rules::filled(&b);
        b
    }

    /// S11 as a .s1p file.
    pub fn touchstone(&self, of: &[(f64, c64)]) -> String {
        use std::fmt::Write;
        let mut o = format!(
            "! Log-periodic antenna designed in Trace\n# GHz S RI R {}\n",
            self.ask.z0
        );
        for (f, s) in of {
            let _ = writeln!(o, "{f:.6} {:.7} {:.7}", s.re, s.im);
        }
        o
    }
}

/// Sizes for a band; the feed's width and its short for the best match.
pub fn design(ask: &Ask) -> Result<Made, String> {
    let a = ask;
    if !(a.lo > 0.01 && a.hi > 1.05 * a.lo && a.hi < 60.0 && a.hi < 60.0 * a.lo) {
        return Err("The band must go up, from above 10 MHz to below 60 GHz.".into());
    }
    if !(0.7..=0.97).contains(&a.tau) || !(0.03..=0.25).contains(&a.sigma) {
        return Err("tau from 0.7 to 0.97, sigma from 0.03 to 0.25.".into());
    }
    if a.sub.h <= 0.0 || a.sub.er < 1.0 || a.slim < 5.0 || a.least <= 0.0 || a.z0 <= 0.0 {
        return Err("The board's thickness and the strips must be above 0.".into());
    }
    // How much longer a wave is than on the strip: the charge's voltage goes
    // down against that of the bare strip.
    let slow = |len: f64| {
        let w = (len / a.slim).max(a.least);
        let bare = (len / (w / 4.0)).ln() - 1.0;
        (1.0 - helped(a.sub.er, a.sub.h, w) / bare).max(0.3).sqrt()
    };
    // Carrel: the working dipoles span this much of the band.
    let flat = 4.0 * a.sigma / (1.0 - a.tau);
    let work = 1.1 + 7.7 * (1.0 - a.tau).powi(2) * flat;
    let mut len = 0.5 * C / a.lo;
    let least = 0.5 * C / a.hi / work;
    let mut rods = Vec::new();
    let mut x = 0.0;
    loop {
        let l = len * slow(len);
        // (To the micrometre, half a width too.)
        let to = |v: f64, by: f64| (v / by).round() * by;
        rods.push(Rod {
            x: to(x, 0.001),
            arm: to(l / 2.0, 0.001),
            w: to((len / a.slim).max(a.least), 0.002),
        });
        if len < least || rods.len() >= 80 {
            break;
        }
        x += 2.0 * a.sigma * len;
        len *= a.tau;
    }
    if rods.len() >= 80 {
        return Err("More than 80 dipoles: a smaller tau or a narrower band.".into());
    }
    let last = rods[rods.len() - 1];
    let mut m = Made {
        ask: *a,
        rods,
        boom: 1.0,
        tail: 0.0,
        nose: (2.0 * last.w).max(1.0),
    };
    // The dipoles once; then feed lines are quick to try.
    let f = m.sweep(m.points());
    let own = crate::reflectless::at_once(&f, &|f| m.known(*f));
    let half = Sub {
        h: a.sub.h / 2.0,
        strip: false,
        ..a.sub
    };
    let quarter = 0.25 * C / a.lo;
    let mut tries: Vec<(Made, Feed)> = Vec::new();
    for i in 0..12 {
        let z = a.z0 * (0.95 + 0.08 * f64::from(i));
        let Some(w) = half.width(z / 2.0) else {
            continue;
        };
        m.boom = (w * 100.0).round() / 100.0;
        let Some(line) = m.feed() else {
            continue;
        };
        for t in 1..=30 {
            m.tail = (quarter * 0.03 * f64::from(t) * 10.0).round() / 10.0;
            tries.push((m.clone(), line));
        }
    }
    let miss = crate::reflectless::at_once(&tries, &|(m, line)| {
        let v: Vec<[f64; 2]> = (f.iter().zip(&own))
            .map(|(f, k)| m.quick(*f, line, k))
            .collect();
        // The worst match and a little of all; and no holes in the gain.
        let n = v.len() as f64;
        let mean = |k: usize| v.iter().map(|v| v[k]).sum::<f64>() / n;
        let worst = v.iter().map(|v| v[0]).fold(0.0, f64::max);
        let hole = mean(1) - v.iter().map(|v| v[1]).fold(f64::MAX, f64::min);
        worst + 0.3 * mean(0) + 0.05 * hole
    });
    let best = (miss.into_iter().zip(tries))
        .filter(|(miss, _)| miss.is_finite())
        .min_by(|a, b| a.0.total_cmp(&b.0));
    best.map(|b| b.1 .0)
        .ok_or("No feed line fits this board.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wires(rods: Vec<Rod>) -> Made {
        Made {
            ask: Ask {
                sub: Sub {
                    er: 1.0,
                    tand: 0.0,
                    sigma: 1e15,
                    ..Ask::default().sub
                },
                ..Default::default()
            },
            rods,
            boom: 1.0,
            tail: 0.0,
            nose: 1.0,
        }
    }

    /// Half a wave of thin wire is 73 + j42.5 ohm; two of them half a wave
    /// apart hear -12.5 - j29.9 of each other.
    #[test]
    fn half_a_wave_as_in_the_books() {
        let l = C / 4.0;
        let rod = |x| Rod {
            x,
            arm: l,
            w: 0.004,
        };
        let m = wires(vec![rod(0.0), rod(2.0 * l)]);
        let (from, y) = m.wires(1.0);
        let y = Mat::from_fn(2, 2, |i, j| y[(from[i], j)]);
        let one: Mat<c64> = Mat::identity(2, 2);
        let z = y.partial_piv_lu().solve(&one);
        let (own, over) = (z[(0, 0)], z[(0, 1)]);
        assert!(
            (own.re - 74.5).abs() < 3.0 && (own.im - 43.0).abs() < 3.0,
            "{own:?}"
        );
        assert!(
            (over.re + 12.5).abs() < 2.5 && (over.im + 29.9).abs() < 1.0,
            "{over:?}"
        );
    }

    /// What goes in comes out: with nothing lost, the pattern holds all.
    #[test]
    fn all_is_sent_out() {
        let mut m = design(&Ask {
            hi: 2.5,
            ..Default::default()
        })
        .unwrap();
        m.ask.sub.sigma = 1e15;
        m.ask.sub.tand = 0.0;
        for f in [1.1, 1.7, 2.4] {
            let a = m.at(f).unwrap();
            assert!((a.efficiency - 1.0).abs() < 0.02, "{f}: {}", a.efficiency);
        }
    }

    /// Gain and match over the band, for air and wire: Carrel's figures (as
    /// corrected later) say 7 to 8 dBi for tau 0.9, sigma 0.15.
    #[test]
    fn a_band_of_two_octaves() {
        let m = design(&Ask {
            lo: 1.0,
            hi: 4.0,
            tau: 0.9,
            sigma: 0.15,
            ..Default::default()
        })
        .unwrap();
        let v = m.over(&m.sweep(m.points()));
        let w = Made::worst(&v);
        assert!(w[0] < 2.2, "{w:?}");
        assert!(w[1] > 6.0 && w[2] < 9.5, "{w:?}");
        let back: Vec<f64> = v.iter().map(|a| a.front_back).collect();
        let mean = back.iter().sum::<f64>() / back.len() as f64;
        assert!(mean > 14.0 && back.iter().all(|b| *b > 5.0), "{back:.1?}");
        assert_eq!(m.model().lumped.len(), 1);
    }

    /// All the copper is in the start mesh.
    #[test]
    fn no_dipole_is_lost() {
        let m = design(&Ask {
            lo: 2.0,
            hi: 5.0,
            tau: 0.85,
            sigma: 0.09,
            ..Default::default()
        })
        .unwrap();
        let (mesh, h) = (m.mesh(), m.ask.sub.h * MM);
        assert!(mesh.tets.len() < 70_000, "{}", mesh.tets.len());
        let model = m.model();
        for (k, z) in [(0, h), (1, 0.0)] {
            let of = &m.copper()[k];
            let sheet = model
                .sheets
                .iter()
                .find(|s| s.axis == 2 && s.at == z)
                .unwrap();
            // As the solver has it: a face is copper when its corners and
            // the middles of its sides are.
            let on = |p: [f64; 3]| crate::fem3d::on_sheet(sheet, p, 1e-10);
            let mut seen = 0.0;
            for t in &mesh.tets {
                let q: Vec<[f64; 3]> = (t.iter().map(|i| mesh.nodes[*i as usize]))
                    .filter(|p| (p[2] - z).abs() < 1e-9)
                    .collect();
                if let [a, b, c] = q[..] {
                    let mid = |a: [f64; 3], b: [f64; 3]| [0, 1, 2].map(|i| (a[i] + b[i]) / 2.0);
                    if [a, b, c, mid(a, b), mid(b, c), mid(a, c)]
                        .iter()
                        .all(|p| on(*p))
                    {
                        let d = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                        // (A face belongs to two.)
                        seen += d.abs() / 4.0 / MM / MM;
                    }
                }
            }
            let rods: f64 = m.rods.iter().map(|r| (r.arm - m.boom / 2.0) * r.w).sum();
            let all = rods + (of[0][2] - of[0][0]) * m.boom;
            assert!((seen / all - 1.0).abs() < 0.01, "{seen} of {all}");
        }
    }

    /// `LO= HI= TAU= SIGMA= ER= H=`
    #[test]
    #[ignore]
    fn print_one() {
        let v = |k: &str, d: f64| std::env::var(k).map_or(d, |t| t.parse().unwrap());
        let mut a = Ask {
            lo: v("LO", 1.0),
            hi: v("HI", 6.0),
            tau: v("TAU", 0.88),
            sigma: v("SIGMA", 0.1),
            ..Default::default()
        };
        a.sub.er = v("ER", 3.66);
        a.sub.h = v("H", 0.762);
        let t = std::time::Instant::now();
        let m = design(&a).unwrap();
        println!("{:.1} s", t.elapsed().as_secs_f64());
        for (k, v) in m.sizes() {
            println!("{k:<18} {v}");
        }
        let o = m.over(&m.sweep(m.points()));
        println!("{:?}", Made::worst(&o));
        for a in o.iter().step_by(3) {
            println!(
                "{:.3} GHz  vswr {:.2} gain {:.2} dir {:.2} fb {:.1} beam {:.0} {:.0} eff {:.2}",
                a.f,
                a.vswr(),
                a.gain,
                a.directivity,
                a.front_back,
                a.beam[0],
                a.beam[1],
                a.efficiency
            );
        }
    }
}
