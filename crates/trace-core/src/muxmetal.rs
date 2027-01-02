//! Multiplexers of suspended stripline in milled metal channels: the common
//! port's line splits at each step between two bands into a low-pass and a
//! high-pass, the lower bands split again behind the low-pass. Every length
//! tuned together, as each filter loads the others.

use crate::filter::{Band, Shape};
use crate::filter_copper::descend;
use crate::filter_sss::{times, Channel, Spec, Suspended, M};
use faer::c64;

fn c(re: f64, im: f64) -> c64 {
    c64::new(re, im)
}

/// From a junction's corner to the filter's start, mm.
const NECK: f64 = 1.5;

/// What ends and neighbours do before any 3D solve of these, as others
/// turned out: a low-pass's (narrow line, patch, bridge), a high-pass's
/// (strip to the wall, overlap, and `Suspended::near`).
const LOW_ENDS: [f64; 3] = [0.1, 0.15, 0.43];
const HIGH_ENDS: [f64; 6] = [0.1, 0.27, 0.5, 2.3, -0.3, 0.3];

/// A band, GHz, and where its output is to be shut, as so many dB.
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    pub lo: f64,
    pub hi: f64,
    pub shut: Vec<[f64; 2]>,
    pub by: f64,
    /// The most its output may lose in the band, dB.
    pub lose: f64,
}

/// A step between two bands.
#[derive(Clone, Debug)]
pub struct Split {
    /// The bands under it go through this, the one over it through that.
    pub low: Suspended,
    pub high: Option<Suspended>,
}

#[derive(Clone, Debug)]
pub struct Metal {
    /// From the lowest band up.
    pub bands: Vec<Want>,
    /// From the highest step down.
    pub splits: Vec<Split>,
    pub z0: f64,
    /// The least return loss wanted, dB.
    pub back: f64,
    /// Each step's junction from its 3D solve; none: a point.
    pub tees: Vec<Option<Tee>>,
    /// How much longer than drawn each length acts, by 3D solves, mm.
    pub add: Vec<f64>,
}

/// A junction by its 3D solve: S of 3 ports (the one it is fed by, the
/// low-pass's, the high-pass's) at so many GHz.
#[derive(Clone, Debug)]
pub struct Tee {
    pub f: Vec<f64>,
    pub s: Vec<Vec<c64>>,
}

impl Tee {
    fn at(&self, f: f64) -> Vec<c64> {
        let n = self.f.len();
        let i = (self.f.partition_point(|v| *v <= f)).clamp(2, n - 2);
        // The cubic through four neighbours.
        let x = &self.f[i - 2..i + 2];
        let k: Vec<f64> = (0..4)
            .map(|a| {
                (0..4)
                    .filter(|b| *b != a)
                    .map(|b| (f - x[b]) / (x[a] - x[b]))
                    .product()
            })
            .collect();
        (0..9)
            .map(|q| (0..4).fold(c(0.0, 0.0), |v, a| v + self.s[i - 2 + a][q] * c(k[a], 0.0)))
            .collect()
    }

    /// With such admittances (times `z`) behind its two arms: its own, and
    /// each arm's voltage over the one at its feed.
    fn loaded(&self, f: f64, y: [c64; 2]) -> (c64, [c64; 2]) {
        let one = c(1.0, 0.0);
        let s = self.at(f);
        let g = y.map(|y| (one - y) / (one + y));
        // b2, b3 from a1 = 1, a2 = g2 b2, a3 = g3 b3.
        let (a, b) = (one - s[4] * g[0], s[5] * g[1] * c(-1.0, 0.0));
        let (p, d) = (s[7] * g[0] * c(-1.0, 0.0), one - s[8] * g[1]);
        let det = a * d - b * p;
        let (b2, b3) = ((s[3] * d - b * s[6]) / det, (a * s[6] - p * s[3]) / det);
        let r = s[0] + s[1] * g[0] * b2 + s[2] * g[1] * b3;
        let v = one + r;
        (
            (one - r) / v,
            [b2 * (one + g[0]) / v, b3 * (one + g[1]) / v],
        )
    }
}

/// A section's 3D solve: GHz, and S11, S21, S22.
pub type Seen = (Vec<f64>, Vec<[c64; 3]>);

/// What one step is made for: where between the bands, and the orders.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub low_to: f64,
    pub high_from: Option<f64>,
    pub orders: [usize; 2],
    /// The high-pass's channel, and the low-pass's width.
    pub channel: Channel,
    pub low_wide: f64,
    pub thin: f64,
    /// Width of the high-pass's strips that overlap, mm; 0 chooses it.
    pub strip: f64,
}

/// A section with the ports' lines at its ends.
fn whole(p: &Suspended, low: bool, f: f64, loss: bool) -> M {
    let l = p.lead_line(f, loss);
    let m = if low {
        p.low_pass(f, loss)
    } else {
        p.high_pass(f, loss)
    };
    times(times(l, m), l)
}

/// How far a section's calculation is from its 3D solve.
fn misses(p: &Suspended, low: bool, (f, s): &Seen, z0: f64) -> Vec<f64> {
    (f.iter().zip(s))
        .flat_map(|(f, s)| {
            let now = two(&whole(p, low, *f, true), z0);
            let d = [0, 1, 2].map(|k| now[k] - s[k]);
            d.into_iter().flat_map(|d| [d.re, d.im])
        })
        .collect()
}

/// The section with what its ends and neighbours do by its 3D solve.
fn by_ends(p: &Suspended, low: bool, seen: &Seen, z0: f64) -> Suspended {
    let set = |x: &[f64]| {
        let mut q = p.clone();
        if low {
            [q.ends[0], q.ends[1], q.ends[4]] = [x[0], x[1], x[2]];
        } else {
            [q.ends[2], q.ends[3]] = [x[0], x[1]];
            q.near = [x[2], x[3], x[4], x[5]];
        }
        q
    };
    let now = if low {
        vec![p.ends[0], p.ends[1], p.ends[4]]
    } else {
        [&p.ends[2..4], &p.near[..]].concat()
    };
    // As it knows itself now, and as others turned out.
    let others = if low {
        LOW_ENDS.to_vec()
    } else {
        HIGH_ENDS.to_vec()
    };
    let sum = |r: &[f64]| r.iter().map(|v| v * v).sum::<f64>();
    [now.clone(), others]
        .into_iter()
        .map(|x| descend(x, |x| misses(&set(x), low, seen, z0), |_| 0.1, 40))
        .min_by(|a, b| sum(&a.1).total_cmp(&sum(&b.1)))
        .map_or_else(|| set(&now), |(x, _)| set(&x))
}

/// S11, S21, S22.
fn two(m: &M, z0: f64) -> [c64; 3] {
    let (b, k) = (m[1] / c(z0, 0.0), m[2] * c(z0, 0.0));
    let d = m[0] + b + k + m[3];
    [
        (m[0] + b - k - m[3]) / d,
        c(2.0, 0.0) / d,
        (b - m[0] - k + m[3]) / d,
    ]
}

/// A, B, C, D of S11, S21, S22.
fn back(s: [c64; 3], z0: f64) -> M {
    let one = c(1.0, 0.0);
    let d = s[1] * c(2.0, 0.0);
    let (p, q) = (s[1] * s[1], c(z0, 0.0));
    [
        ((one + s[0]) * (one - s[2]) + p) / d,
        ((one + s[0]) * (one + s[2]) - p) / d * q,
        ((one - s[0]) * (one - s[2]) - p) / d / q,
        ((one - s[0]) * (one + s[2]) + p) / d,
    ]
}

/// All channels in one housing.
pub struct Housing {
    pub model: crate::fem3d::Model,
    /// The lines from the input's wall and to each band's, mm.
    pub leads: Vec<f64>,
    /// The channels, mm from the housing's corner.
    pub open: Vec<[f64; 4]>,
}

/// A place on the board and the way ahead from it.
#[derive(Clone, Copy, Debug)]
struct Pose {
    o: [f64; 2],
    d: [f64; 2],
}

impl Pose {
    /// So far ahead and to the left, turned left (1), right (-1) or not.
    fn on(self, x: f64, y: f64, turn: i32) -> Pose {
        let ([p, q], [a, b]) = (self.o, self.d);
        let t = f64::from(turn);
        Pose {
            o: [p + a * x - b * y, q + b * x + a * y],
            d: if turn == 0 { self.d } else { [-b * t, a * t] },
        }
    }

    fn back(self) -> Pose {
        Pose {
            o: self.o,
            d: self.d.map(|v| -v),
        }
    }

    /// A rectangle of its own axes on the board.
    fn rect(self, r: [f64; 4]) -> [f64; 4] {
        let (a, b) = (self.on(r[0], r[1], 0).o, self.on(r[2], r[3], 0).o);
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[0].max(b[0]),
            a[1].max(b[1]),
        ]
    }
}

/// What of a board is under none of these rectangles, as few rectangles.
fn closed(open: &[[f64; 4]], size: [f64; 2]) -> Vec<[f64; 4]> {
    let lines = |k: usize| {
        let mut v: Vec<f64> = vec![0.0, size[k]];
        v.extend(open.iter().flat_map(|r| [r[k], r[k + 2]]));
        v.sort_by(f64::total_cmp);
        v.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        v
    };
    let (x, y) = (lines(0), lines(1));
    let mut done: Vec<[f64; 4]> = Vec::new();
    let mut last: Vec<[f64; 4]> = Vec::new();
    for j in y.windows(2) {
        let mut row: Vec<[f64; 4]> = Vec::new();
        for i in x.windows(2) {
            let (cx, cy) = ((i[0] + i[1]) / 2.0, (j[0] + j[1]) / 2.0);
            if (open.iter()).any(|r| cx > r[0] && cx < r[2] && cy > r[1] && cy < r[3]) {
                continue;
            }
            match row.last_mut() {
                Some(r) if (r[2] - i[0]).abs() < 1e-9 => r[2] = i[1],
                _ => row.push([i[0], j[0], i[1], j[1]]),
            }
        }
        // On with those of the row before that are as wide.
        for r in &mut row {
            let same = |p: &[f64; 4]| (p[0] - r[0]).abs() + (p[2] - r[2]).abs() < 1e-9;
            if let Some(k) = last.iter().position(same) {
                r[1] = last.remove(k)[1];
            }
        }
        done.append(&mut last);
        last = row;
    }
    done.append(&mut last);
    done
}

/// S11 and the way to each output, the lowest band first.
pub type Out = (c64, Vec<c64>);

impl Metal {
    pub fn start(bands: Vec<Want>, steps: &[Step], z0: f64) -> Result<Metal, String> {
        let one = |s: &Step, low: bool| {
            Suspended::design(Spec {
                band: Band {
                    lo: s.high_from.unwrap_or(0.0),
                    hi: s.low_to,
                    order: if low { 0 } else { s.orders[1] },
                    shape: Shape::Chebyshev(0.05),
                },
                low: if low { s.orders[0] } else { 0 },
                z0,
                channel: if low {
                    Channel {
                        a: s.low_wide,
                        ..s.channel
                    }
                } else {
                    s.channel
                },
                thin: s.thin,
            })
        };
        let splits: Result<Vec<Split>, String> = (steps.iter())
            .map(|s| {
                Ok(Split {
                    low: {
                        let p = one(s, true);
                        let mut p = p.map_err(|e| format!("low-pass to {}: {e}", s.low_to))?;
                        [p.ends[0], p.ends[1], p.ends[4]] = LOW_ENDS;
                        p
                    },
                    high: match s.high_from {
                        Some(f) => {
                            let p = one(s, false);
                            let p = p.map_err(|e| format!("high-pass {f}: {e}"))?;
                            let mut p = if s.strip > 0.0 {
                                p.stripped(s.strip)
                            } else {
                                p
                            };
                            [p.ends[2], p.ends[3]] = [HIGH_ENDS[0], HIGH_ENDS[1]];
                            p.near.copy_from_slice(&HIGH_ENDS[2..]);
                            Some(p)
                        }
                        None => None,
                    },
                })
            })
            .collect();
        let mut m = Metal {
            bands,
            splits: splits?,
            z0,
            back: 18.0,
            tees: vec![None; steps.len()],
            add: Vec::new(),
        };
        m.add = vec![0.0; m.dials()];
        Ok(m)
    }

    pub fn s(&self, f: f64, loss: bool) -> Out {
        self.with(f, |_, p, low| whole(p, low, f, loss))
    }

    /// The network, each section (by its number) as `full` has it.
    fn with(&self, f: f64, full: impl Fn(usize, &Suspended, bool) -> M) -> Out {
        let z = c(self.z0, 0.0);
        let one = c(1.0, 0.0);
        let mut at = self.sections().len();
        // From the lowest step back: each arm's admittance, and how much of
        // the voltage at the step comes out behind it.
        let mut load = one / z;
        let mut ways: Vec<(c64, Option<c64>)> = Vec::new();
        let into = |m: &M, y: c64| {
            (
                (m[2] + m[3] * y) / (m[0] + m[1] * y),
                one / (m[0] + m[1] * y),
            )
        };
        for (s, tee) in self.splits.iter().zip(&self.tees).rev() {
            at -= 1 + usize::from(s.high.is_some());
            let (yl, vl) = into(&full(at, &s.low, true), load);
            let high = (s.high.as_ref()).map(|h| into(&full(at + 1, h, false), one / z));
            match (tee, high) {
                (Some(t), Some((yh, vh))) => {
                    let (y, [a, b]) = t.loaded(f, [yl * z, yh * z]);
                    load = y / z;
                    ways.push((vl * a, Some(vh * b)));
                }
                _ => {
                    load = yl + high.map_or(c(0.0, 0.0), |h| h.0);
                    ways.push((vl, high.map(|h| h.1)));
                }
            }
        }
        let s11 = (one - load * z) / (one + load * z);
        let mut v = one + s11;
        let mut out = Vec::new();
        for (low, high) in ways.iter().rev() {
            if let Some(h) = high {
                out.push(v * *h);
            }
            v *= *low;
        }
        out.push(v);
        out.reverse();
        (s11, out)
    }

    fn lengths(&mut self) -> Vec<&mut f64> {
        (self.splits.iter_mut())
            .flat_map(|s| std::iter::once(&mut s.low).chain(s.high.as_mut()))
            .flat_map(|p| p.over.iter_mut().chain(&mut p.stubs).chain(&mut p.low))
            .collect()
    }

    /// How many lengths.
    pub fn dials(&self) -> usize {
        self.clone().lengths().len()
    }

    /// The copper to draw: each length less what it acts longer by.
    pub fn drawn(&self) -> Metal {
        let mut m = self.clone();
        let add = self.add.clone();
        for (l, a) in m.lengths().into_iter().zip(&add) {
            *l -= a;
        }
        m.add = vec![0.0; add.len()];
        m
    }

    /// The junction of a step by itself: the channel of the filter before it
    /// runs into the two arms' one, which lies across. None: no high-pass
    /// there.
    pub fn junction(&self, step: usize) -> Option<crate::fem3d::Model> {
        use crate::antenna::{dbox, sheet};
        use crate::fem3d::{Copper, Fill, Mode, Model, Port, Shape, Solid, Wall};
        const MM: f64 = 1e-3;
        let split = self.splits.get(step)?;
        let (arm, over) = (&split.low, split.high.as_ref()?);
        let fed = if step > 0 {
            &self.splits[step - 1].low
        } else {
            arm
        };
        let (h, ain) = (arm.channel, fed.channel.a);
        let (low, high) = (arm.channel.a, over.channel.a);
        let a = low.max(high);
        let (long, half) = (NECK + a, ain / 2.0 + NECK);
        let (y0, y1) = ((h.b - h.d) / 2.0, (h.b + h.d) / 2.0);
        let mid = NECK + a / 2.0;
        // (Almost one width is one: a step of microns asks for a mesh as fine.)
        let wide = if (over.port / arm.port - 1.0).abs() < 0.05 {
            arm.port
        } else {
            over.port
        };
        let strip = |x0: f64, y0: f64, x1: f64, y1_: f64| {
            sheet(y1, &[[x0, y0], [x1, y0], [x1, y1_], [x0, y1_]], 1)
        };
        let port = |name: &str, axis: usize, high: bool| Port {
            name: name.into(),
            axis,
            high,
            lo: [0.0; 2],
            hi: [if axis == 0 { 2.0 * half } else { long } * MM, h.b * MM],
            mode: Mode::Tem { signal: 1 },
            deembed: 0.0,
            passive: false,
        };
        let metal = |lo: [f64; 2], hi: [f64; 2]| Solid {
            shape: Shape::Box {
                lo: [lo[0] * MM, lo[1] * MM, 0.0],
                hi: [hi[0] * MM, hi[1] * MM, h.b * MM],
            },
            fill: Fill::Pec { net: 0 },
        };
        Some(Model {
            spec_ghz: None,
            lo: [0.0; 3],
            hi: [long * MM, 2.0 * half * MM, h.b * MM],
            walls: [Wall::Pec; 6],
            er: 1.0,
            solids: [
                dbox([0.0, 0.0, y0], [long, 2.0 * half, y1], h.er, h.tand),
                metal([0.0, 0.0], [mid - low / 2.0, NECK]),
                metal([0.0, half + ain / 2.0], [mid - high / 2.0, 2.0 * half]),
            ]
            .into_iter()
            // (And the other side of the narrower arm.)
            .chain((low < a).then(|| metal([mid + low / 2.0, 0.0], [long, NECK])))
            .chain(
                (high < a).then(|| metal([mid + high / 2.0, half + ain / 2.0], [long, 2.0 * half])),
            )
            .collect(),
            sheets: vec![
                strip(
                    0.0,
                    half - fed.port / 2.0,
                    mid - arm.port / 2.0,
                    half + fed.port / 2.0,
                ),
                strip(mid - arm.port / 2.0, 0.0, mid + arm.port / 2.0, half),
                strip(mid - wide / 2.0, half, mid + wide / 2.0, 2.0 * half),
            ],
            ports: vec![
                port("IN", 0, false),
                port("LOW", 1, false),
                port("HIGH", 1, true),
            ],
            copper: Some(Copper {
                rough_um: h.rough,
                sigma: crate::filter_line::COPPER,
                walls: [true; 6],
            }),
            lumped: Vec::new(),
        })
    }

    /// All of it in one housing, as drawn: the channels milled into metal,
    /// one board through them, a port in a wall for the input and for each
    /// band (the lowest first).
    pub fn housing(&self) -> Housing {
        use crate::antenna::{dbox, sheet};
        use crate::fem3d::{Copper, Fill, Mode, Model, Port, Shape, Solid, Wall};
        const MM: f64 = 1e-3;
        // Metal left around, mm.
        const RIM: f64 = 3.0;
        let h = self.splits[0].low.channel;
        let mut open: Vec<[f64; 4]> = Vec::new();
        let mut copper: Vec<([f64; 4], bool, bool)> = Vec::new();
        // Where each port's line ends so far: its strip's and its channel's
        // width, and its face.
        let mut ends: Vec<(Pose, f64, f64, bool)> = Vec::new();
        let mut at = Pose {
            o: [0.0; 2],
            d: [1.0, 0.0],
        };
        let first = &self.splits[0].low;
        ends.push((at.back(), first.port, first.channel.a, true));
        let mut along = |p: &Suspended, at: Pose| -> (Pose, bool) {
            let (own, long) = p.copper();
            let half = p.channel.a / 2.0;
            open.push(at.rect([0.0, -half, long, half]));
            for (r, up, ground) in own {
                let r = [r[0], r[1] - half, r[2], r[3] - half];
                copper.push((at.rect(r), up, ground));
            }
            (at.on(long, 0.0, 0), p.over.len().is_multiple_of(2))
        };
        let mut outs = Vec::new();
        let mut joints = Vec::new();
        for (k, s) in self.splits.iter().enumerate() {
            let mut low = at;
            if let Some(high) = &s.high {
                let fed = if k > 0 {
                    &self.splits[k - 1].low
                } else {
                    &s.low
                };
                let (ain, a) = (fed.channel.a, s.low.channel.a.max(high.channel.a));
                let (half, mid) = (ain / 2.0 + NECK, NECK + a / 2.0);
                joints.push((at, k, half));
                low = at.on(mid, -half, -1);
                let (end, up) = along(high, at.on(mid, half, 1));
                outs.push((end, high.port, high.channel.a, up));
            }
            at = along(&s.low, low).0;
        }
        let last = &self.splits[self.splits.len() - 1].low;
        outs.push((at, last.port, last.channel.a, true));
        ends.extend(outs.into_iter().rev());
        for (at, k, half) in joints {
            let (s, fed) = (&self.splits[k], &self.splits[k.max(1) - 1].low);
            let Some(high) = &s.high else { continue };
            let (la, ha, ain) = (s.low.channel.a, high.channel.a, fed.channel.a);
            let mid = NECK + la.max(ha) / 2.0;
            let wide = if (high.port / s.low.port - 1.0).abs() < 0.05 {
                s.low.port
            } else {
                high.port
            };
            let (p, w) = (s.low.port / 2.0, wide / 2.0);
            open.push(at.rect([0.0, -ain / 2.0, mid + la.max(ha) / 2.0, ain / 2.0]));
            open.push(at.rect([mid - la / 2.0, -half, mid + la / 2.0, 0.0]));
            open.push(at.rect([mid - ha / 2.0, 0.0, mid + ha / 2.0, half]));
            for r in [
                [0.0, -fed.port / 2.0, mid - p, fed.port / 2.0],
                [mid - p, -half, mid + p, 0.0],
                [mid - w, 0.0, mid + w, half],
            ] {
                copper.push((at.rect(r), true, false));
            }
        }
        let mut lo = [f64::MAX; 2];
        let mut hi = [f64::MIN; 2];
        for r in &open {
            for k in 0..2 {
                lo[k] = lo[k].min(r[k]);
                hi[k] = hi[k].max(r[k + 2]);
            }
        }
        let (lo, hi) = (lo.map(|v| v - RIM), hi.map(|v| v + RIM));
        // Every line on to the wall ahead of it.
        let mut leads = Vec::new();
        for (e, strip, wide, up) in &ends {
            let k = usize::from(e.d[1] != 0.0);
            let wall = if e.d[k] > 0.0 { hi[k] } else { lo[k] };
            let long = (wall - e.o[k]).abs();
            leads.push(long);
            open.push(e.rect([0.0, -wide / 2.0, long, wide / 2.0]));
            copper.push((e.rect([0.0, -strip / 2.0, long, strip / 2.0]), *up, false));
        }
        // From the housing's corner.
        let shift = |r: &[f64; 4]| [r[0] - lo[0], r[1] - lo[1], r[2] - lo[0], r[3] - lo[1]];
        let size = [hi[0] - lo[0], hi[1] - lo[1]];
        let open: Vec<[f64; 4]> = open.iter().map(shift).collect();
        let copper: Vec<_> = (copper.iter())
            .map(|(r, u, g)| (shift(r), *u, *g))
            .collect();
        let net = first.nets(&copper);
        let (y0, y1) = ((h.b - h.d) / 2.0, (h.b + h.d) / 2.0);
        let mut solids = vec![dbox([0.0, 0.0, y0], [size[0], size[1], y1], h.er, h.tand)];
        solids.extend(closed(&open, size).iter().map(|r| Solid {
            shape: Shape::Box {
                lo: [r[0] * MM, r[1] * MM, 0.0],
                hi: [r[2] * MM, r[3] * MM, h.b * MM],
            },
            fill: Fill::Pec { net: 0 },
        }));
        let n = copper.len() - ends.len();
        let ports = (ends.iter().enumerate())
            .map(|(i, (e, _, wide, _))| {
                let axis = usize::from(e.d[1] != 0.0);
                let c = e.o[1 - axis] - lo[1 - axis];
                Port {
                    name: if i == 0 {
                        "IN".into()
                    } else {
                        format!("BAND{i}")
                    },
                    axis,
                    high: e.d[axis] > 0.0,
                    lo: [(c - wide / 2.0) * MM, 0.0],
                    hi: [(c + wide / 2.0) * MM, h.b * MM],
                    mode: Mode::Tem { signal: net[n + i] },
                    deembed: 0.0,
                    passive: false,
                }
            })
            .collect();
        let model = Model {
            spec_ghz: None,
            lo: [0.0; 3],
            hi: [size[0] * MM, size[1] * MM, h.b * MM],
            walls: [Wall::Pec; 6],
            er: 1.0,
            solids,
            sheets: (copper.iter().zip(&net))
                .map(|((r, up, _), n)| {
                    sheet(
                        if *up { y1 } else { y0 },
                        &[[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]],
                        *n,
                    )
                })
                .collect(),
            ports,
            copper: Some(Copper {
                rough_um: h.rough,
                sigma: crate::filter_line::COPPER,
                walls: [true; 6],
            }),
            lumped: Vec::new(),
        };
        Housing { model, leads, open }
    }

    /// Any answer for it with the lines to the housing's walls before and
    /// behind: a turn and a loss (they are as wide as the ports').
    pub fn with_leads(&self, leads: &[f64], f: f64, (s, t): Out) -> Out {
        let way = |p: &Suspended, mm: f64| two(&p.run_of_line(mm, f, true), self.z0)[1];
        let lines: Vec<&Suspended> = std::iter::once(&self.splits[self.splits.len() - 1].low)
            .chain(self.splits.iter().rev().filter_map(|s| s.high.as_ref()))
            .collect();
        let i = way(&self.splits[0].low, leads[0]);
        let t = (t.iter().zip(&lines).zip(&leads[1..]))
            .map(|((t, p), mm)| i * *t * way(p, *mm))
            .collect();
        (i * s * i, t)
    }

    /// The filters, in the order of the lengths, each with whether it is a
    /// low-pass.
    pub fn sections(&self) -> Vec<(&Suspended, bool)> {
        (self.splits.iter())
            .flat_map(|s| {
                std::iter::once((&s.low, true)).chain(s.high.as_ref().map(|h| (h, false)))
            })
            .collect()
    }

    /// What its sections learnt about their ends and neighbours, as one list.
    pub fn learnt(&self) -> Vec<f64> {
        (self.sections().iter())
            .flat_map(|(p, _)| p.ends.iter().chain(&p.near).copied().collect::<Vec<_>>())
            .collect()
    }

    /// Set again from such a list.
    pub fn recall(&mut self, learnt: &[f64]) {
        for (p, v) in self.filters().into_iter().zip(learnt.chunks_exact(9)) {
            p.ends.copy_from_slice(&v[..5]);
            p.near.copy_from_slice(&v[5..]);
        }
    }

    fn filters(&mut self) -> Vec<&mut Suspended> {
        (self.splits.iter_mut())
            .flat_map(|s| std::iter::once(&mut s.low).chain(s.high.as_mut()))
            .collect()
    }

    /// From 3D solves of each section as drawn: what its ends and neighbours
    /// do, a few values for all of its strips, and then how much longer each
    /// length acts. Gives what is left between the two, by section.
    pub fn learn(&mut self, seen: &[Seen]) -> Vec<f64> {
        let mut drawn = self.drawn();
        let parts: Vec<(Suspended, bool, &Seen)> = (drawn.sections().into_iter())
            .zip(seen)
            .map(|((p, low), s)| (p.clone(), low, s))
            .collect();
        let known = crate::reflectless::at_once(&parts, &|(p, low, seen)| {
            Some(by_ends(p, *low, seen, self.z0))
        });
        for (p, k) in drawn.filters().into_iter().zip(known) {
            if let Some(k) = k {
                *p = k;
            }
        }
        let mut add = Vec::new();
        let mut left = Vec::new();
        for ((p, low), (f, s)) in drawn.sections().into_iter().zip(seen) {
            let own: Vec<f64> = (p.over.iter().chain(&p.stubs).chain(&p.low))
                .copied()
                .collect();
            let at = |x: &[f64]| {
                let mut q = p.clone();
                let all = q.over.iter_mut().chain(&mut q.stubs).chain(&mut q.low);
                all.zip(x).for_each(|(l, x)| *l = (*l + x).max(0.02));
                q
            };
            let points = f.len() as f64;
            let off = |x: &[f64]| -> Vec<f64> {
                let mut r = misses(&at(x), low, &(f.clone(), s.clone()), self.z0);
                // Little for what little shows.
                r.extend((x.iter().zip(&own)).map(|(x, l)| 0.1 * points.sqrt() * x / l.max(1.0)));
                r
            };
            let starts: Vec<f64> = (-1..=1).map(|i| 0.03 * f64::from(i)).collect();
            let found = crate::reflectless::at_once(&starts, &|t: &f64| {
                let x = own.iter().map(|l| l * t).collect();
                Some(descend(x, off, |_| 0.15, 40))
            });
            let sum = |r: &[f64]| r.iter().map(|v| v * v).sum::<f64>();
            let best = (found.into_iter().flatten()).min_by(|a, b| sum(&a.1).total_cmp(&sum(&b.1)));
            let Some((x, r)) = best else { continue };
            left.push((sum(&r[..6 * f.len()]) / (3.0 * points)).sqrt());
            add.extend(x);
        }
        if add.len() == self.add.len() {
            // What was drawn acts as this, and that is where the next starts.
            let mut m = drawn;
            m.lengths().into_iter().zip(&add).for_each(|(l, a)| *l += a);
            m.add = add;
            *self = m;
        }
        left
    }

    /// Every length as one list, and set from one.
    pub fn sizes(&self) -> Vec<f64> {
        self.clone().lengths().into_iter().map(|l| *l).collect()
    }

    pub fn sized(&self, sizes: &[f64]) -> Metal {
        let mut m = self.clone();
        m.lengths()
            .into_iter()
            .zip(sizes)
            .for_each(|(l, s)| *l = *s);
        m
    }

    /// The whole from its parts' 3D solves: each section's calculation with
    /// what its solve says on top, smooth between the points solved.
    pub fn by_parts(&self, seen: &[Seen], f: f64) -> Out {
        let n = self.sections().len();
        self.with(f, |i, p, low| {
            let m = whole(p, low, f, true);
            let (at, s) = &seen[i.min(n - 1)];
            if f < at[0] || f > at[at.len() - 1] {
                return m;
            }
            let k = at.partition_point(|v| *v <= f).clamp(1, at.len() - 1);
            let t = (f - at[k - 1]) / (at[k] - at[k - 1]);
            let rest = |k: usize| {
                let was = two(&whole(p, low, at[k], true), self.z0);
                [0, 1, 2].map(|q| s[k][q] - was[q])
            };
            let (a, b) = (rest(k - 1), rest(k));
            let now = two(&m, self.z0);
            let s = [0, 1, 2].map(|q| now[q] + a[q] * c(1.0 - t, 0.0) + b[q] * c(t, 0.0));
            back(s, self.z0)
        })
    }

    fn turned(&self, x: &[f64]) -> Metal {
        let mut m = self.clone();
        for (l, x) in m.lengths().into_iter().zip(x) {
            *l *= x.exp();
        }
        m
    }

    /// The frequencies to look at, each with the band it is in and the
    /// outputs to be shut there.
    fn grid(&self, n: usize) -> Vec<(f64, Option<usize>, Vec<usize>)> {
        let close = |a: f64, b: f64, n: usize| {
            (0..n).map(move |i| {
                let t = std::f64::consts::PI * i as f64 / (n - 1) as f64;
                a + (b - a) * (1.0 - t.cos()) / 2.0
            })
        };
        let mut f: Vec<f64> = Vec::new();
        for b in &self.bands {
            f.extend(close(b.lo.max(0.1), b.hi, n));
            for s in &b.shut {
                f.extend(close(s[0].max(0.3), s[1], n / 2));
            }
        }
        f.sort_by(f64::total_cmp);
        f.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
        (f.into_iter())
            .map(|f| {
                let of = (self.bands.iter()).position(|b| f >= b.lo - 1e-6 && f <= b.hi + 1e-6);
                let shut = (self.bands.iter().enumerate())
                    .filter(|(_, b)| (b.shut.iter()).any(|s| f >= s[0] - 1e-6 && f <= s[1] + 1e-6))
                    .map(|(i, _)| i)
                    .collect();
                (f, of, shut)
            })
            .collect()
    }

    /// What one frequency misses.
    fn goals(&self, (f, of, shut): &(f64, Option<usize>, Vec<usize>)) -> Vec<f64> {
        let db = |v: c64| 20.0 * v.norm().max(1e-9).log10();
        let (s, t) = self.s(*f, true);
        let mut r = Vec::new();
        if let Some(k) = of {
            r.push(0.6 * (db(s) + self.back).max(0.0));
            r.push(4.0 * (-self.bands[*k].lose - db(t[*k])).max(0.0));
        }
        for k in shut {
            r.push(0.4 * (db(t[*k]) + self.bands[*k].by).max(0.0));
        }
        r
    }

    /// What lengths miss that cannot be made.
    fn held(&self) -> Vec<f64> {
        let mut r = Vec::new();
        for s in &self.drawn().splits {
            for p in std::iter::once(&s.low).chain(&s.high) {
                let least = 2.0 * p.spec.thin;
                let room = (p.channel.a - p.wide) / 2.0 - least;
                let all = p.over.iter().chain(&p.stubs).chain(&p.low);
                r.extend(all.map(|v| 3.0 * (least / v.max(1e-3)).ln().max(0.0)));
                r.extend(
                    p.stubs
                        .iter()
                        .map(|v| 3.0 * (v.max(1e-3) / room).ln().max(0.0)),
                );
            }
        }
        r
    }

    fn off(&self, grid: &[(f64, Option<usize>, Vec<usize>)]) -> Vec<f64> {
        let mut r = self.held();
        r.extend(grid.iter().flat_map(|g| self.goals(g)));
        r
    }

    /// Every length together, by so many frequencies to a band, and again
    /// with the peaks that stand between those, till none is left or `rounds`
    /// times. What is left of the goals.
    pub fn tune(&mut self, rounds: usize, each: usize) -> f64 {
        let mut grid = self.grid(each);
        let fine = self.grid(8 * each);
        let sum = |r: &[f64]| r.iter().map(|v| v * v).sum::<f64>();
        let over = |m: &Metal| {
            crate::reflectless::at_once(&fine, &|g: &(f64, Option<usize>, Vec<usize>)| {
                Some(sum(&m.goals(g)))
            })
        };
        let mut best = (f64::MAX, self.clone());
        for _ in 0..rounds {
            let base = self.clone();
            let off = |x: &[f64]| base.turned(x).off(&grid);
            let (x, _) = descend(vec![0.0; self.dials()], off, |_| 0.12, 25);
            *self = base.turned(&x);
            let now: Vec<f64> = (over(self).into_iter()).map(|v| v.unwrap_or(0.0)).collect();
            let all = now.iter().sum::<f64>() + sum(&self.held());
            if all < best.0 {
                best = (all, self.clone());
            }
            let mut more = 0;
            for i in 0..now.len() {
                let beside = |k: usize| now.get(k).copied().unwrap_or(0.0);
                let peak = now[i] >= beside(i + 1) && (i == 0 || now[i] >= beside(i - 1));
                let new = grid.iter().all(|g| (g.0 - fine[i].0).abs() > 1e-6);
                if peak && now[i] > 1e-3 && new {
                    grid.push(fine[i].clone());
                    more += 1;
                }
            }
            if all < 1e-2 {
                break;
            }
            if more == 0 && best.0 < all {
                break;
            }
        }
        *self = best.1;
        best.0
    }

    /// By band: the most reflected, the most and the middle loss, and the
    /// most that gets through where it is to be shut; dB.
    pub fn worst(&self, loss: bool) -> Vec<[f64; 4]> {
        self.worst_of(|f| self.s(f, loss))
    }

    /// The same of any answer for it.
    pub fn worst_of(&self, of: impl Fn(f64) -> Out + Sync) -> Vec<[f64; 4]> {
        let db = |v: c64| 20.0 * v.norm().max(1e-9).log10();
        let grid = self.grid(200);
        let all = crate::reflectless::at_once(&grid, &|g: &(f64, Option<usize>, Vec<usize>)| {
            Some(of(g.0))
        });
        (0..self.bands.len())
            .map(|k| {
                let (mut s, mut l, mut o) = (-99.0f64, Vec::new(), -199.0f64);
                for ((_, of, shut), v) in grid.iter().zip(&all) {
                    let Some((r, t)) = v else { continue };
                    if *of == Some(k) {
                        s = s.max(db(*r));
                        l.push(-db(t[k]));
                    }
                    if shut.contains(&k) {
                        o = o.max(db(t[k]));
                    }
                }
                l.sort_by(f64::total_cmp);
                [s, l[l.len() - 1], l[l.len() / 2], o]
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_bands_part_and_nothing_is_lost() {
        let want = |lo, hi, shut: [f64; 2], lose| Want {
            lo,
            hi,
            shut: vec![shut],
            by: 30.0,
            lose,
        };
        let step = Step {
            low_to: 1.95,
            high_from: Some(2.25),
            orders: [7, 7],
            low_wide: 12.0,
            channel: Channel {
                a: 14.0,
                b: 4.0,
                d: 0.127,
                er: 2.2,
                tand: 9e-4,
                rough: 0.0,
            },
            thin: 0.2,
            strip: 0.0,
        };
        let bands = vec![
            want(0.0, 1.8, [2.7, 4.0], 1.0),
            want(2.4, 4.0, [0.0, 1.5], 1.0),
        ];
        let mut m = Metal::start(bands, &[step], 50.0).unwrap();
        m.back = 15.0;
        // No loss: what goes in comes back or out of one of the two.
        for f in [0.7, 1.9, 2.1, 3.3] {
            let (s, t) = m.s(f, false);
            let sum = s.norm_sqr() + t.iter().map(|t| t.norm_sqr()).sum::<f64>();
            assert!((sum - 1.0).abs() < 1e-6, "{f}: {sum}");
        }
        // A section from its S again, and a junction that is a point.
        let (p, low) = m.sections()[0];
        let w = whole(p, low, 1.3, true);
        let again = back(two(&w, 50.0), 50.0);
        assert!((w[1] - again[1]).norm() < 1e-9 * w[1].norm());
        let (a, b) = (c(-1.0 / 3.0, 0.0), c(2.0 / 3.0, 0.0));
        let mut with = m.clone();
        with.tees[0] = Some(Tee {
            f: vec![0.0, 1.0, 2.0, 3.0, 4.0],
            s: vec![vec![a, b, b, b, a, b, b, b, a]; 5],
        });
        for f in [0.7, 1.9, 3.3] {
            let (x, y) = (m.s(f, true), with.s(f, true));
            assert!((x.0 - y.0).norm() < 1e-9);
            assert!((x.1[0] - y.1[0]).norm() < 1e-9 && (x.1[1] - y.1[1]).norm() < 1e-9);
        }
        let left = m.tune(6, 24);
        for b in m.worst(true) {
            println!("{b:.2?}");
            assert!(b[0] < -14.5 && b[1] < 1.1 && b[3] < -29.0, "{left} {b:?}");
        }
    }

    /// Ends and neighbours other than thought are found from S alone.
    #[test]
    fn a_section_learns_its_ends_and_neighbours() {
        let channel = Channel {
            a: 9.0,
            b: 3.0,
            d: 0.127,
            er: 2.2,
            tand: 9e-4,
            rough: 0.0,
        };
        let step = Step {
            low_to: 3.9,
            high_from: Some(4.1),
            orders: [7, 7],
            channel,
            low_wide: 7.5,
            thin: 0.15,
            strip: 0.0,
        };
        let m = Metal::start(Vec::new(), &[step], 50.0).unwrap();
        let mut real = m.clone();
        let now = m.learnt();
        let mut other = now.clone();
        (other[0], other[1], other[4]) = (0.1, 0.18, 0.4);
        other[9 + 2] = 0.05;
        other[9 + 5..].copy_from_slice(&[0.5, 2.0, -0.3, 0.4]);
        real.recall(&other);
        assert_eq!(real.learnt(), other);
        let seen: Vec<Seen> = (real.sections().iter())
            .map(|(p, low)| {
                let f: Vec<f64> = (0..20).map(|i| 1.0 + 0.4 * f64::from(i)).collect();
                let s = f.iter().map(|f| two(&whole(p, *low, *f, true), 50.0));
                let s = s.collect();
                (f, s)
            })
            .collect();
        let was = misses(m.sections()[1].0, false, &seen[1], 50.0);
        let was = (was.iter().map(|v| v * v).sum::<f64>() / 60.0).sqrt();
        let mut got = m.clone();
        let left = got.learn(&seen);
        assert!(
            was > 0.03 && left.iter().all(|v| *v < 0.01),
            "{was} {left:?}"
        );
    }
}
