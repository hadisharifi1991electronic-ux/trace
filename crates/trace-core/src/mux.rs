//! Multiplexers in microstrip: one common port, a filter for each band, all
//! hung on one junction and tuned together. A band from DC up is a low-pass
//! of narrow lines and open stubs. Any other begins with strips coupled
//! across a gap, so that it is open to the bands under its own all the way
//! down to DC, and goes on with stubs to ground.

use crate::divider::{area, bare_board, islands, outlines, via};
use crate::filter_copper::{descend, Rect};
use crate::filter_line::{Modes, Strips, Sub};
use crate::filter_sss::{times, M};
use faer::c64;
use std::f64::consts::PI;
use std::sync::Arc;

const C0: f64 = 299_792_458.0;

fn c(re: f64, im: f64) -> c64 {
    c64::new(re, im)
}

fn one() -> c64 {
    c(1.0, 0.0)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    /// GHz; from 0: a low-pass.
    pub lo: f64,
    pub hi: f64,
    /// How many stubs.
    pub order: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub bands: Vec<Channel>,
    pub sub: Sub,
    pub z0: f64,
    /// The narrowest strip and the finest gap, mm.
    pub thin: f64,
    pub gap: f64,
    /// The widest strip, mm.
    pub wide: f64,
    pub via: f64,
    /// How far each output is to be cut off from the others' bands, dB.
    pub apart: f64,
    /// The same just over the last band, from 1.18 to 1.56 of its end, dB.
    pub over: f64,
}

impl Default for Ask {
    fn default() -> Ask {
        let of = |lo, hi, order| Channel { lo, hi, order };
        Ask {
            bands: vec![of(0.0, 1.9, 5), of(2.4, 4.0, 5)],
            sub: Sub {
                strip: false,
                er: 3.66,
                tand: 0.0037,
                h: 0.508,
                t: 0.035,
                rough: 0.0,
                sigma: crate::filter_line::COPPER,
            },
            z0: 50.0,
            thin: 0.2,
            gap: 0.15,
            wide: 4.0,
            via: 0.4,
            apart: 45.0,
            over: 30.0,
        }
    }
}

/// Lines of any width: the field solver's answers at some, smoothly joined.
#[derive(Clone, Debug)]
struct Widths {
    ln_w: Vec<f64>,
    /// Capacitance with and without the board, loss tangent and conductor
    /// loss, each by width.
    of: Vec<[f64; 4]>,
    rough: f64,
}

impl Widths {
    fn new(sub: &Sub, lo: f64, hi: f64) -> Option<Widths> {
        const N: usize = 24;
        let ln_w: Vec<f64> = (0..N)
            .map(|i| lo.ln() + (hi / lo).ln() * i as f64 / (N - 1) as f64)
            .collect();
        let of = crate::reflectless::at_once(&ln_w, &|w| {
            let l = sub.line(w.exp())?;
            let k = l.eeff.sqrt() / (C0 * l.z0);
            let ac = sub.skin() * l.r_ghz / (2.0 * l.z0);
            Some([k, k / l.eeff, l.tan_eff, ac])
        });
        Some(Widths {
            of: of.into_iter().collect::<Option<_>>()?,
            ln_w,
            rough: sub.rough,
        })
    }

    fn at(&self, w: f64) -> [f64; 4] {
        let n = self.ln_w.len();
        let step = self.ln_w[1] - self.ln_w[0];
        let u = ((w.ln() - self.ln_w[0]) / step).clamp(0.0, (n - 1) as f64);
        let i = (u as usize).clamp(1, n - 3);
        let t = u - i as f64;
        // The cubic through four neighbours.
        let k = [
            -t * (t - 1.0) * (t - 2.0) / 6.0,
            (t + 1.0) * (t - 1.0) * (t - 2.0) / 2.0,
            -(t + 1.0) * t * (t - 2.0) / 2.0,
            (t + 1.0) * t * (t - 1.0) / 6.0,
        ];
        std::array::from_fn(|q| (0..4).map(|j| k[j] * self.of[i - 1 + j][q]).sum())
    }

    fn modes(&self, w: f64) -> Modes {
        let [k, a, tan, ac] = self.at(w);
        Modes::new(1, &[k], &[a], tan, ac, self.rough)
    }

    fn eeff(&self, w: f64) -> f64 {
        let v = self.at(w);
        v[0] / v[1]
    }
}

/// A strip: width and length, mm.
pub type Strip = [f64; 2];

/// One band's filter, from the junction out: the coupled strips if it has
/// them, then line, stub, line, stub ... A line's length runs between the
/// middles of the stubs, a stub's from the middle of the line.
#[derive(Clone, Debug, PartialEq)]
pub struct Arm {
    /// Two strips from the junction with one between them that goes on:
    /// the width of each, the gaps, the length they share.
    pub couple: Option<[f64; 3]>,
    pub lines: Vec<Strip>,
    pub stubs: Vec<Strip>,
}

impl Arm {
    /// Its stubs end on the ground.
    pub fn grounded(&self) -> bool {
        self.couple.is_some()
    }
}

#[derive(Clone, Debug)]
pub struct Made {
    pub ask: Ask,
    pub arms: Vec<Arm>,
    /// Width of the ports' lines.
    pub port: f64,
    /// What a field solver found each dimension to count as, as the
    /// logarithm of how much more than its copper; in `dials`' order.
    pub known: Vec<f64>,
    /// What the calculation, so corrected, still misses the files by.
    pub miss: f64,
    /// And that itself, arm by arm (none: no arm was solved): GHz and what
    /// S11, S22 of the arm alone are more than calculated, and S12, S21 as a
    /// share of themselves: so each is smooth from point to point.
    pub rest: Vec<Rest>,
    /// What a solve of the whole is more than all that, by frequency.
    pub over: Arc<Vec<(f64, S)>>,
    /// How a field solver found this very copper's S to move: GHz, then by
    /// dial the change of S11, S21 ... per share of the dimension.
    pub slopes: Vec<(f64, Vec<Vec<c64>>)>,
    /// Sizes to stay near, and by what share: what was learnt from a solve
    /// holds about there, and a longer step has to be learnt again.
    pub near: Option<(Vec<f64>, f64)>,
    /// Up to where it is looked at, GHz.
    far: f64,
    widths: Arc<Widths>,
    pairs: Option<Arc<Strips>>,
}

/// What a design has to hold at its worst frequency.
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    /// Return loss at the common port, at least, dB.
    pub refl: f64,
    /// Loss in each band, at most, dB (the last one for any band after it).
    pub loss: Vec<f64>,
    /// Every output from the others' bands, at least, dB.
    pub apart: f64,
    /// Each band wider by this share of its ends, for a shift.
    pub slack: f64,
    /// Etching and laminate, of which every corner counts: a strip's width
    /// off by so much, mm, and the permittivity by this share. 0: as drawn.
    pub etch: f64,
    pub er: f64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            refl: 15.0,
            loss: vec![1.0, 1.6],
            apart: 40.0,
            slack: 0.004,
            etch: 0.0,
            er: 0.0,
        }
    }
}

/// One corner of the tolerances.
#[derive(Clone)]
struct Corner {
    etch: f64,
    er: f64,
    sub: Sub,
    widths: Arc<Widths>,
    pairs: Option<Arc<Strips>>,
}

/// Scattering between all the ports, the common one first, row by row.
pub type S = Vec<c64>;

/// What a 3D solve or HFSS gave for a design: GHz and S.
pub type Run = (Made, Vec<f64>, Vec<S>);

pub type Rest = Arc<Vec<(f64, [c64; 4])>>;

struct Ready {
    arms: Vec<Vec<Piece>>,
    /// `Made::rest` and how long the common line is with that arm alone.
    rest: Vec<(f64, Rest)>,
    over: Arc<Vec<(f64, S)>>,
    lead: Modes,
    /// The common port's line, mm.
    long: f64,
}

enum Piece {
    Line(Modes, f64),
    /// Open, its end's fringe in the length.
    Open(Modes, f64),
    /// To ground through so much, henry.
    Shorted(Modes, f64, f64),
    /// The strips, the length, and what an open end adds.
    Couple(Arc<Modes>, f64),
}

/// The line to each output, mm.
const LEAD: f64 = 4.0;
/// Board past the copper, mm.
const EDGE: f64 = 2.0;

impl Made {
    pub fn design(ask: &Ask) -> Result<Made, String> {
        let mut m = Made::start(ask)?;
        m.tune(240);
        Ok(m)
    }

    /// The design with these dimensions, in `dials`' order.
    pub fn built(ask: &Ask, sizes: &[f64]) -> Result<Made, String> {
        let m = Made::start(ask)?;
        let n = m.dials().len();
        if sizes.len() != n || sizes.iter().any(|v| !(v.is_finite() && *v > 0.0)) {
            return Err(format!("This multiplexer has {n} dimensions, all above 0."));
        }
        Ok(m.with(sizes))
    }

    pub(crate) fn start(ask: &Ask) -> Result<Made, String> {
        let b = &ask.bands;
        if !(2..=3).contains(&b.len()) {
            return Err("Two or three bands hang on one junction.".into());
        }
        if ask.sub.strip {
            return Err("A multiplexer is microstrip, not stripline.".into());
        }
        for w in b {
            if !(w.lo >= 0.0 && w.hi > w.lo && (1..=9).contains(&w.order)) {
                return Err("Each band needs LO/HI in GHz and one to nine stubs.".into());
            }
            if w.lo > 0.0 && w.hi / w.lo > 2.4 {
                return Err(format!(
                    "{} to {} GHz is more than stubs to ground can pass: up to 2.4 times.",
                    w.lo, w.hi
                ));
            }
        }
        if b.windows(2).any(|w| w[1].lo < 1.05 * w[0].hi) {
            return Err(
                "The bands go from the lowest up, each 5 % over the end of the one before.".into(),
            );
        }
        let s = &ask.sub;
        if !(s.h > 0.0 && s.er >= 1.0 && ask.thin > 0.0 && ask.gap > 0.0 && ask.wide > ask.thin) {
            return Err("The board, the strips and the gap must be positive.".into());
        }
        let port = s
            .width(ask.z0)
            .ok_or("No strip here has the ports' ohms.")?;
        let widths = Widths::new(s, 0.7 * ask.thin, 1.3 * ask.wide.max(port))
            .ok_or("The field solver gave no answer.")?;
        let pairs = if b.iter().any(|b| b.lo > 0.0) {
            let w = ask.thin.max(0.5 * s.h).min(ask.wide);
            Some(Arc::new(
                Strips::new(*s, w).ok_or("The field solver gave no answer.")?,
            ))
        } else {
            None
        };
        let quarter = |f: f64, w: f64| C0 / (4e6 * f * widths.eeff(w).sqrt());
        let arms = (b.iter())
            .map(|b| {
                let n = b.order;
                if b.lo <= 0.0 {
                    let (w, q) = (1.6 * ask.thin, quarter(b.hi, ask.thin));
                    let next = 1.35 * b.hi;
                    return Arm {
                        couple: None,
                        lines: (0..=n)
                            .map(|i| [w, q * if i == 0 || i == n { 0.3 } else { 0.5 }])
                            .collect(),
                        stubs: (0..n)
                            .map(|i| {
                                // Their notches one after the other over the edge.
                                let f = next * (1.0 + 0.25 * ((i * 2) % n) as f64);
                                [1.5f64.min(ask.wide), quarter(f, 1.5)]
                            })
                            .collect(),
                    };
                }
                let f0 = (b.lo + b.hi) / 2.0;
                let q = quarter(f0, port);
                Arm {
                    couple: pairs.as_ref().map(|p| [p.w, 1.2 * ask.gap, 0.9 * q]),
                    lines: (0..n)
                        .map(|i| [port, if i == 0 { 0.25 * q } else { q }])
                        .collect(),
                    stubs: vec![[(1.2 * port).min(ask.wide), q]; n],
                }
            })
            .collect();
        let mut m = Made {
            ask: ask.clone(),
            arms,
            port,
            known: Vec::new(),
            miss: 0.0,
            rest: Vec::new(),
            over: Arc::default(),
            slopes: Vec::new(),
            near: None,
            far: 1.4 * b[b.len() - 1].hi,
            widths: Arc::new(widths),
            pairs,
        };
        m.known = vec![0.0; m.dials().len()];
        Ok(m)
    }

    /// One arm on the junction and nothing else: half the size to solve.
    pub fn alone(&self, k: usize) -> Made {
        let count = |a: &Arm| {
            let c = if a.couple.is_some() { 2 } else { 0 };
            c + 2 * (a.lines.len() + a.stubs.len())
        };
        let from: usize = self.arms[..k].iter().map(count).sum();
        let mut m = self.clone();
        m.arms = vec![self.arms[k].clone()];
        m.ask.bands = vec![self.ask.bands[k].clone()];
        m.known = self.known[from..from + count(&self.arms[k])].to_vec();
        m.slopes.clear();
        m.rest.clear();
        m.over = Arc::default();
        m.near = None;
        m
    }

    /// Every dimension, arm by arm: the coupled strips' gap and length, the
    /// lines, the stubs.
    pub fn dials(&self) -> Vec<f64> {
        let mut v = Vec::new();
        for a in &self.arms {
            v.extend(a.couple.iter().flat_map(|c| [c[1], c[2]]));
            v.extend(a.lines.iter().chain(&a.stubs).flatten());
        }
        v
    }

    /// The same with these dimensions.
    pub fn with(&self, x: &[f64]) -> Made {
        let mut m = self.clone();
        let mut x = x.iter().copied();
        for a in &mut m.arms {
            if let Some(c) = &mut a.couple {
                for v in &mut c[1..] {
                    *v = x.next().unwrap_or(*v);
                }
            }
            for v in a.lines.iter_mut().chain(&mut a.stubs).flatten() {
                *v = x.next().unwrap_or(*v);
            }
        }
        m
    }

    /// Holes at the end of a stub so wide.
    fn holes(&self, w: f64) -> usize {
        ((w / (2.0 * self.ask.via)) as usize).clamp(1, 3)
    }

    fn ready(&self) -> Ready {
        let x: Vec<f64> = (self.dials().iter().zip(&self.known))
            .map(|(v, k)| v * k.exp())
            .collect();
        let seen = self.with(&x);
        let s = &self.ask.sub;
        let end = |w: f64| s.open_end(w, self.widths.eeff(w));
        let arms = (seen.arms.iter().zip(&self.arms))
            .map(|(a, drawn)| {
                let mut v = Vec::new();
                if let (Some([w, g, l]), Some(p)) = (a.couple, &self.pairs) {
                    v.push(Piece::Couple(p.modes(&[g, g]), l + end(w)));
                }
                for (i, [w, l]) in a.lines.iter().enumerate() {
                    v.push(Piece::Line(self.widths.modes(*w), *l));
                    let Some([w, l]) = a.stubs.get(i) else {
                        continue;
                    };
                    let m = self.widths.modes(*w);
                    v.push(if a.grounded() {
                        let n = self.holes(drawn.stubs[i][0]) as f64;
                        Piece::Shorted(m, *l, s.via(self.ask.via) / n)
                    } else {
                        Piece::Open(m, l + end(*w))
                    });
                }
                v.push(Piece::Line(self.widths.modes(self.port), LEAD));
                v
            })
            .collect();
        let rest = (self.rest.iter().enumerate())
            .map(|(k, r)| (self.alone(k).common(), r.clone()))
            .collect();
        Ready {
            arms,
            rest,
            over: self.over.clone(),
            lead: self.widths.modes(self.port),
            long: self.common(),
        }
    }

    /// How far down the common port's line runs: past the stubs on its side.
    fn common(&self) -> f64 {
        let side = self.arms.iter().take(2);
        let most = side
            .flat_map(|a| (a.stubs.iter().enumerate()).filter(|(i, _)| self.down(*i)))
            .fold(0.0, |m: f64, (_, s)| m.max(s[1]));
        most + self.ask.via + EDGE
    }

    /// Does the stub hang on the common port's side? Of two arms every other
    /// one; of three all of them, clear of the arm that goes up.
    fn down(&self, stub: usize) -> bool {
        self.arms.len() > 2 || stub % 2 == 1
    }

    /// The copper, from the junction at 0, 0: the common port's line comes
    /// from below, the first arm goes left, the next right, a third up.
    pub fn plan(&self) -> Plan {
        let (p, d) = (self.port, self.ask.via);
        let mut top: Vec<Rect> = Vec::new();
        let mut vias = Vec::new();
        let mut ends = Vec::new();
        let down = self.common();
        top.push([-p / 2.0, -down, p / 2.0, p / 2.0]);
        for (k, a) in self.arms.iter().enumerate() {
            // Along the arm and to its side, as x and y.
            let at = |u: f64, v: f64| match k {
                0 => [-u, v],
                1 => [u, v],
                _ => [-v, u],
            };
            let turn = |r: Rect| {
                let (a, b) = (at(r[0], r[1]), at(r[2], r[3]));
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[0].max(b[0]),
                    a[1].max(b[1]),
                ]
            };
            let mut u = 0.0;
            if let Some([w, g, l]) = a.couple {
                let (x, out) = (p / 2.0, 1.5 * w + g);
                // The bar both outer strips leave.
                top.push(turn(if k < 2 {
                    [-x, -out, x, out]
                } else {
                    [0.0, -out, p, out]
                }));
                let x = if k < 2 { x } else { p };
                top.push(turn([x, w / 2.0 + g, x + g + l, out]));
                top.push(turn([x, -out, x + g + l, -w / 2.0 - g]));
                top.push(turn([x + g, -w / 2.0, x + g + l, w / 2.0]));
                u = x + g + l;
            }
            for (i, [w, l]) in a.lines.iter().enumerate() {
                top.push(turn([u, -w / 2.0, u + l, w / 2.0]));
                u += l;
                let Some([w, l]) = a.stubs.get(i) else {
                    continue;
                };
                let s = if self.down(i) == (k < 2) && (k < 2 || i % 2 == 0) {
                    -1.0
                } else {
                    1.0
                };
                let end = if a.grounded() {
                    let n = self.holes(*w);
                    for j in 0..n {
                        let x = u + w * ((j as f64 + 0.5) / n as f64 - 0.5);
                        vias.push(at(x, s * l));
                    }
                    let pad = w.max(d + 0.4) / 2.0;
                    let (a, b) = (s * (l - d / 2.0 - 0.2), s * (l + d / 2.0 + 0.2));
                    top.push(turn([u - pad, a.min(b), u + pad, a.max(b)]));
                    s * (l + d / 2.0 + 0.2)
                } else {
                    s * l
                };
                top.push(turn([u - w / 2.0, end.min(0.0), u + w / 2.0, end.max(0.0)]));
            }
            top.push(turn([u, -p / 2.0, u + LEAD, p / 2.0]));
            ends.push(at(u + LEAD, 0.0));
        }
        let all = |i: usize, f: fn(f64, f64) -> f64| top.iter().map(|r| r[i]).fold(0.0, f);
        let (x0, x1, y1) = (all(0, f64::min), all(2, f64::max), all(3, f64::max));
        // The board ends at the ports.
        let top_edge = if self.arms.len() > 2 { y1 } else { y1 + EDGE };
        let mut ports = vec![([0.0, -down], false)];
        ports.extend(ends.iter().enumerate().map(|(k, e)| (*e, k < 2)));
        Plan {
            frame: [x0, -down, x1, top_edge],
            top,
            vias,
            ports,
        }
    }

    /// The 3D model: the copper as sheets, each via a square post of the
    /// round one's inductance.
    pub fn model(&self) -> crate::fem3d::Model {
        self.solid(false)
    }

    fn solid(&self, round: bool) -> crate::fem3d::Model {
        use crate::antenna::{dbox, sheet};
        use crate::fem3d::{Copper, Fill, Lumped, Model, Shape, Solid, Wall};
        const MM: f64 = 1e-3;
        let (mut p, s) = (self.plan(), &self.ask.sub);
        // To the nanometre, as the copper's outline comes back: two points
        // that are one must not part.
        let nm = |v: &mut f64| *v = (*v * 1e6).round() / 1e6;
        p.top.iter_mut().flatten().for_each(nm);
        p.vias.iter_mut().flatten().for_each(nm);
        p.frame.iter_mut().for_each(nm);
        p.ports.iter_mut().flat_map(|p| &mut p.0).for_each(nm);
        let f = p.frame;
        let quad = [[f[0], f[1]], [f[2], f[1]], [f[2], f[3]], [f[0], f[3]]];
        let mut sheets = vec![sheet(0.0, &quad, 0)];
        let nets = islands(&p.top);
        for k in 0..=nets.iter().copied().max().unwrap_or(0) {
            for ring in outlines(&p.top, &nets, k) {
                sheets.push(sheet(s.h, &ring, k + 1));
            }
        }
        let mut solids = vec![dbox([f[0], f[1], 0.0], [f[2], f[3], s.h], s.er, s.tand)];
        for v in &p.vias {
            let on = (p.top.iter().zip(&nets))
                .find(|(r, _)| r[0] <= v[0] && v[0] <= r[2] && r[1] <= v[1] && v[1] <= r[3])
                .map_or(0, |n| n.1 + 1);
            let shape = if round {
                Shape::Cyl {
                    axis: 2,
                    c: v.map(|v| v * MM),
                    r: self.ask.via / 2.0 * MM,
                    lo: 0.0,
                    hi: s.h * MM,
                }
            } else {
                let a = 0.425 * self.ask.via;
                let (lo, hi) = ([v[0] - a, v[1] - a, 0.0], [v[0] + a, v[1] + a, s.h]);
                dbox(lo, hi, 1.0, 0.0).shape
            };
            solids.push(Solid {
                shape,
                fill: Fill::Pec { net: on },
            });
        }
        let mut half = self.port / 2.0;
        nm(&mut half);
        let lumped = (p.ports.iter().enumerate())
            .map(|(i, (at, side))| {
                let (across, along) = if *side {
                    (at[1], at[0])
                } else {
                    (at[0], at[1])
                };
                Lumped {
                    film: false,
                    name: format!("P{}", i + 1),
                    axis: usize::from(!side),
                    z: along * MM,
                    lo: [(across - half) * MM, 0.0],
                    hi: [(across + half) * MM, s.h * MM],
                    dir: 1,
                    r: self.ask.z0,
                }
            })
            .collect();
        let (air, high) = (4.0 * s.h.max(1.0), (10.0 * s.h).max(8.0));
        let side = Wall::Radiation;
        Model {
            spec_ghz: None,
            lo: [(f[0] - air) * MM, (f[1] - air) * MM, 0.0],
            hi: [(f[2] + air) * MM, (f[3] + air) * MM, (s.h + high) * MM],
            walls: [side, side, side, side, Wall::Pec, side],
            er: 1.0,
            solids,
            sheets,
            ports: Vec::new(),
            copper: Some(Copper {
                rough_um: s.rough,
                sigma: s.sigma,
                walls: [false, false, false, false, true, false],
            }),
            lumped,
        }
    }

    pub fn setup(&self, unknowns: usize) -> crate::fem3d::Setup {
        let b = &self.ask.bands;
        let top = b.last().map_or(1.0, |b| b.hi);
        crate::fem3d::Setup {
            start: (unknowns > 0).then(|| {
                // (Most of the room is for what the solver adds itself.)
                let m = self.model();
                (m.layered(top, unknowns * 2 / 5)).unwrap_or_else(|| m.every_edge(top, unknowns))
            }),
            f_adapt: top,
            also: if b.len() == 1 && b[0].lo > 0.0 {
                vec![b[0].lo]
            } else {
                b.iter().rev().skip(1).map(|b| b.hi).collect()
            },
            // (Nothing near zero: the solver loses its digits there.)
            sweep: (3..=140).map(|i| self.far * f64::from(i) / 140.0).collect(),
            max_unknowns: unknowns,
            max_passes: 12,
            z_ref: Some(self.ask.z0),
            order: 2,
            delta_s: 0.01,
            ..Default::default()
        }
    }

    /// The HFSS script: round vias, copper of its own thickness.
    pub fn script(&self, name: &str) -> crate::hfss::Export {
        let mut setup = self.setup(0);
        setup.max_unknowns = 600_000;
        setup.sweep = (1..=561).map(|i| self.far * f64::from(i) / 561.0).collect();
        let opt = crate::hfss::Options {
            name: name.into(),
            copper: self.ask.sub.t,
            thick: true,
            ..Default::default()
        };
        crate::hfss::script_with(&self.solid(true), &setup, "Trace: multiplexer", &opt)
    }

    pub fn to_board(&self) -> crate::Board {
        let p = self.plan();
        let mut b = bare_board(&self.ask.sub, &p.frame);
        let nets = islands(&p.top);
        let has = |k: u32, v: &[f64; 2]| {
            (p.top.iter().zip(&nets)).any(|(r, n)| {
                *n == k && r[0] <= v[0] && v[0] <= r[2] && r[1] <= v[1] && v[1] <= r[3]
            })
        };
        for k in 0..=nets.iter().copied().max().unwrap_or(0) {
            // What has a via is ground itself.
            let net = if p.vias.iter().any(|v| has(k, v)) {
                0
            } else {
                b.nets.push(crate::Net {
                    name: format!("RF{}", b.nets.len()),
                    ..Default::default()
                });
                b.nets.len() as u32 - 1
            };
            for ring in outlines(&p.top, &nets, k) {
                area(&mut b, 0, net, vec![ring]);
            }
        }
        area(&mut b, 1, 0, vec![crate::divider::corners(&p.frame)]);
        for v in &p.vias {
            via(&mut b, *v, self.ask.via, self.ask.via + 0.4);
        }
        crate::connectivity::analyse(&mut b);
        b.rules = crate::rules::filled(&b);
        b
    }

    pub fn label(&self) -> &'static str {
        match self.arms.len() {
            1 => "Filter of a multiplexer",
            2 => "Diplexer",
            _ => "Triplexer",
        }
    }

    /// The dimensions as (what, value).
    pub fn sizes(&self) -> Vec<(String, String)> {
        let mut v = Vec::new();
        let f = self.plan().frame;
        v.push((
            "Board".to_string(),
            format!("{:.1} x {:.1} mm", f[2] - f[0], f[3] - f[1]),
        ));
        v.push(("Ports' lines".into(), format!("{:.3} mm wide", self.port)));
        for (k, a) in self.arms.iter().enumerate() {
            let n = k + 1;
            if let Some([w, g, l]) = a.couple {
                let what = format!("{w:.3} mm wide, gaps {g:.3}, {l:.3} long");
                v.push((format!("Band {n}, three strips"), what));
            }
            for (i, q) in a.lines.iter().enumerate() {
                let size = |q: &Strip| format!("{:.3} x {:.3} mm", q[0], q[1]);
                v.push((format!("Band {n}, line {}", i + 1), size(q)));
                if let Some(s) = a.stubs.get(i) {
                    let end = if a.grounded() {
                        format!(", {} via(s)", self.holes(s[0]))
                    } else {
                        String::new()
                    };
                    v.push((format!("Band {n}, stub {}", i + 1), size(s) + &end));
                }
            }
        }
        v
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut v = Vec::new();
        let far = self.far;
        let f: Vec<f64> = (1..=800).map(|i| far * f64::from(i) / 800.0).collect();
        for (k, w) in self.worst(&f, &self.sweep(&f, true)).iter().enumerate() {
            if w[0] > -10.0 {
                v.push(format!(
                    "Band {} reflects {:.1} dB at worst: more stubs, or more room between the bands.",
                    k + 1,
                    w[0]
                ));
            }
        }
        let fine = (self.arms.iter().filter_map(|a| a.couple)).fold(1e9, |m: f64, c| m.min(c[1]));
        if fine < 0.1 {
            v.push(format!("The coupled strips' gaps are only {fine:.3} mm."));
        }
        v
    }

    pub fn touchstone(&self, f: &[f64], s: &[S]) -> String {
        use std::fmt::Write;
        let n = self.arms.len() + 1;
        let mut o = format!(
            "! {} designed in Trace; port 1 is the common one\n# GHz S RI R {}\n",
            self.label(),
            self.ask.z0
        );
        for (f, s) in f.iter().zip(s) {
            for (i, row) in s.chunks(n).enumerate() {
                let _ = write!(
                    o,
                    "{}",
                    if i == 0 {
                        format!("{f:.6}")
                    } else {
                        String::new()
                    }
                );
                for v in row {
                    let _ = write!(o, " {:.7} {:.7}", v.re, v.im);
                }
                o.push('\n');
            }
        }
        o
    }

    /// The same copper as the 3D solver has it: sheets, whose edges on a
    /// mesh of `Model::layered`'s count for as much as copper so thick.
    pub fn as_solver(&self) -> Option<Made> {
        let mut m = self.clone();
        m.ask.sub.t = 0.065 * self.ask.sub.h;
        m.widths = Arc::new(Widths::new(
            &m.ask.sub,
            0.7 * self.ask.thin,
            1.3 * self.ask.wide.max(self.port),
        )?);
        if let Some(p) = &self.pairs {
            m.pairs = Some(Arc::new(Strips::new(m.ask.sub, p.w)?));
        }
        Some(m)
    }

    /// Fewest unknowns whose start mesh has every edge of the copper in it:
    /// with half of them the fine gaps came out as other gaps, and a band
    /// that passes looked shut.
    pub fn enough(&self) -> usize {
        let top = self.ask.bands.last().map_or(1.0, |b| b.hi);
        if self.model().layered(top, 100_000).is_some() {
            return 250_000;
        }
        let m = self.model().every_edge(top, 50_000_000);
        // (As `every_edge` counts them.)
        (m.tets.len() as f64 * 6.4 / 0.85 / 1e4).ceil() as usize * 10_000
    }

    /// Each arm solved in 3D by itself, one after the other, point by point.
    /// `have`: what is solved already of these very arms, if anything; `done`
    /// is told of an arm's run after every point, so that a stop loses one.
    pub fn solve_arms(
        &self,
        unknowns: usize,
        have: &[Run],
        say: &mut dyn FnMut(&str) -> bool,
        done: &mut dyn FnMut(usize, &Run) -> Result<(), String>,
    ) -> Result<Vec<Run>, String> {
        let mut out: Vec<Run> = Vec::new();
        for k in 0..self.arms.len() {
            let m = self.alone(k);
            let mut n = unknowns.max(m.enough());
            if let Some(b) = crate::fem3d::free_memory() {
                n = n.min((b as f64 / 13_000.0) as usize);
            }
            let (mut of, mut f, mut s) = match have.get(k) {
                Some(r) => r.clone(),
                None => (
                    m.as_solver().ok_or("The field solver gave no answer.")?,
                    vec![],
                    vec![],
                ),
            };
            let all = m.points();
            let left: Vec<f64> = (all.iter().copied())
                .filter(|p| f.iter().all(|f| (f - p).abs() > 1e-6))
                .collect();
            if !left.is_empty() {
                let model = m.model();
                let mut setup = m.setup(0);
                // One mesh for all: refined where the field of one point
                // asks for it, the copper's edges counted for less than in
                // `as_solver`, and only some of them.
                let top = self.ask.bands.last().map_or(1.0, |b| b.hi);
                setup.start =
                    Some((model.layered(top, n)).unwrap_or_else(|| model.every_edge(top, n)));
                setup.max_passes = 1;
                setup.max_unknowns = usize::MAX;
                setup.also = vec![];
                setup.interp_tol = 0.0;
                setup.iterative = Some(false);
                setup.slopes = true;
                for (i, p) in left.iter().enumerate() {
                    let at = all.len() - left.len() + i + 1;
                    let head = format!("band {}, point {at} of {}", k + 1, all.len());
                    if !say(&format!("{head}: {p:.3} GHz")) {
                        return Err("stopped".into());
                    }
                    (setup.f_adapt, setup.sweep) = (*p, vec![*p]);
                    let sol =
                        crate::fem3d::solve(&model, &setup, |l| say(&format!("{head}: {l}")))?;
                    let j = (sol.f.iter().position(|g| (g - p).abs() < 1e-9))
                        .ok_or("The solver left a point out.")?;
                    let to = f.partition_point(|f| f < p);
                    f.insert(to, *p);
                    s.insert(to, sol.s[j].clone());
                    if let Some(t) = &sol.slopes {
                        of.slopes.extend(m.by_dial(t));
                        of.slopes.sort_by(|a, b| a.0.total_cmp(&b.0));
                    }
                    let run = (of, f, s);
                    done(k, &run)?;
                    (of, f, s) = run;
                }
            }
            out.push((of, f, s));
        }
        Ok(out)
    }

    /// The solver's slopes by node as slopes by dial: each edge of copper,
    /// each via and the board's sides go where the dial takes them, the
    /// mesh between them smoothly along.
    fn by_dial(&self, s: &crate::fem3d::Slopes) -> Vec<(f64, Vec<Vec<c64>>)> {
        let net = Net::new(&s.nodes, &s.tets);
        let dials: Vec<usize> = (0..self.dials().len()).collect();
        let n = self.arms.len() + 1;
        // (S j1: the pair 0 j of the upper triangle by columns.)
        let pair = |j: usize| j * (j + 1) / 2;
        let got = crate::reflectless::at_once(&dials, &|k| {
            let v = self.motion(*k, &s.nodes, &net);
            (s.at.iter())
                .map(|(_, g)| {
                    (0..n)
                        .map(|j| {
                            (g[pair(j)].iter().zip(&v))
                                .map(|(g, v)| g[0] * v[0] + g[1] * v[1])
                                .sum()
                        })
                        .collect()
                })
                .collect::<Vec<Vec<c64>>>()
        });
        (s.at.iter().enumerate())
            .map(|(i, (f, _))| (*f, got.iter().map(|g| g[i].clone()).collect()))
            .collect()
    }

    /// Where the nodes of a mesh of `model` go along x and y, metres per
    /// share of the dial.
    fn motion(&self, dial: usize, nodes: &[[f64; 3]], net: &Net) -> Vec<[f64; 2]> {
        const STEP: f64 = 1e-4;
        let mut x = self.dials();
        x[dial] *= 1.0 + STEP;
        let (a, b) = (self.plan(), self.with(&x).plan());
        let (h, tol) = (self.ask.sub.h, 1e-5);
        let by = |to: f64, from: f64| (to - from) / STEP * 1e-3;
        let half = 0.425 * self.ask.via;
        let p = self.port / 2.0;
        let fixed: Vec<[Option<f64>; 2]> = (nodes.iter())
            .map(|q| {
                let q = q.map(|v| v * 1e3);
                let on = |v: f64, at: f64| (v - at).abs() < tol;
                // A via, or a port's face: as a whole.
                for (v, w) in a.vias.iter().zip(&b.vias) {
                    let near = |i: usize| (q[i] - v[i]).abs() < half + tol;
                    if near(0) && near(1) && q[2] < h + tol {
                        return [0, 1].map(|i| Some(by(w[i], v[i])));
                    }
                }
                for ((v, side), (w, _)) in a.ports.iter().zip(&b.ports) {
                    let (i, j) = if *side { (0, 1) } else { (1, 0) };
                    if on(q[i], v[i]) && (q[j] - v[j]).abs() < p + tol && q[2] < h + tol {
                        return [0, 1].map(|i| Some(by(w[i], v[i])));
                    }
                }
                let mut out = [None; 2];
                // The board's sides, and the walls of the air beyond.
                for i in 0..2 {
                    if q[i] < a.frame[i] + tol {
                        out[i] = Some(by(b.frame[i], a.frame[i]));
                    } else if q[i] > a.frame[i + 2] - tol {
                        out[i] = Some(by(b.frame[i + 2], a.frame[i + 2]));
                    }
                }
                if !on(q[2], h) {
                    return out;
                }
                // The copper's outline: an edge that is not inside another
                // of its pieces.
                let lost = (a.top.iter())
                    .any(|r| (0..2).all(|i| q[i] > r[i] + tol && q[i] < r[i + 2] - tol));
                if lost {
                    return out;
                }
                for i in 0..2 {
                    let o = 1 - i;
                    let (mut sum, mut n) = (0.0, 0.0);
                    for (r, s) in a.top.iter().zip(&b.top) {
                        if q[o] < r[o] - tol || q[o] > r[o + 2] + tol {
                            continue;
                        }
                        for e in [i, i + 2] {
                            if on(q[i], r[e]) {
                                sum += by(s[e], r[e]);
                                n += 1.0;
                            }
                        }
                    }
                    if n > 0.0 && out[i].is_none() {
                        out[i] = Some(sum / n);
                    }
                }
                out
            })
            .collect();
        let v = [0, 1].map(|i| net.smooth(&fixed.iter().map(|f| f[i]).collect::<Vec<_>>()));
        (0..nodes.len()).map(|k| [v[0][k], v[1][k]]).collect()
    }

    /// Where one arm is solved, GHz: closest in its band and at its edges.
    fn points(&self) -> Vec<f64> {
        let Some(b) = self.ask.bands.first() else {
            return vec![];
        };
        let some = |lo: f64, hi: f64, n: usize| {
            (0..n).map(move |i| lo + (hi - lo) * (i as f64 + 0.5) / n as f64)
        };
        let (from, to) = (
            if b.lo > 0.0 { 0.9 * b.lo } else { 0.05 * b.hi },
            1.12 * b.hi,
        );
        some(0.45 * from, from, if b.lo > 0.0 { 2 } else { 0 })
            .chain(some(from, to, 13))
            .chain(some(to, self.far.max(1.2 * to), 2))
            .collect()
    }

    /// The response its arms' own solves stand for: the calculation of this
    /// copper as the solver had it, each arm's dimensions counting as its
    /// solve shows, joined at the junction. And what that leaves unexplained
    /// of the solves (S as a size, rms).
    pub fn as_solved(&self, runs: &[Run], f: &[f64]) -> Option<(Vec<S>, f64)> {
        let mut m = self.as_solver()?;
        let got: Vec<(Vec<f64>, f64)> = (runs.iter().enumerate())
            .map(|(k, r)| self.alone(k).learn(&[r]))
            .collect();
        let miss = got.iter().map(|g| g.1).fold(0.0, f64::max);
        m.rest = (runs.iter().zip(&got))
            .map(|(r, g)| left_of(r, &g.0))
            .collect();
        m.known = got.into_iter().flat_map(|g| g.0).collect();
        Some((m.sweep(f, true), miss))
    }

    /// The whole at the very points its arms were solved at, each arm as
    /// solved; an arm that was not solved at a point as its solve shows it.
    /// What the calculation leaves unexplained of an arm is in it so.
    pub fn joined(&self, runs: &[Run]) -> Option<(Vec<f64>, Vec<S>)> {
        let z = c(self.ask.z0, 0.0);
        let known = (runs.iter().enumerate())
            .flat_map(|(k, r)| self.alone(k).learn(&[r]).0)
            .collect();
        let mut own = self.as_solver()?;
        own.known = known;
        let own = own.ready();
        let leads: Vec<Ready> = runs.iter().map(|r| r.0.ready()).collect();
        let mut f: Vec<f64> = runs.iter().flat_map(|r| r.1.iter().copied()).collect();
        f.sort_by(f64::total_cmp);
        f.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        let s = (f.iter())
            .map(|f| {
                let arms: Vec<M> = (runs.iter().enumerate())
                    .map(|(k, r)| {
                        let Some(i) = r.1.iter().position(|g| (g - f).abs() < 1e-6) else {
                            return (own.arms[k].iter())
                                .fold([one(), c(0.0, 0.0), c(0.0, 0.0), one()], |m, p| {
                                    times(m, p.abcd(*f, true))
                                });
                        };
                        // (The common line off it.)
                        let m = chain(&r.2[i], z);
                        let l = along(&leads[k].lead, leads[k].long, *f, true);
                        times([l[3], -l[1], -l[2], l[0]], m)
                    })
                    .collect();
                star(&along(&own.lead, own.long, *f, true), &arms, z)
            })
            .collect();
        Some((f, s))
    }

    /// What `runs` of this very set of ports show each dimension to count
    /// as, and what is left unexplained. (Each run has its own copper; what
    /// is learnt of a dimension is taken to hold for one near it.)
    fn learn(&self, runs: &[&Run]) -> (Vec<f64>, f64) {
        let n = self.arms.len() + 1;
        let miss = |x: &[f64], pull: f64| -> Vec<f64> {
            let mut out = Vec::new();
            for (of, f, s) in runs {
                let mut m = of.clone();
                m.known = x.to_vec();
                let own = m.sweep(f, true);
                let near = (f.iter().zip(&own).zip(s)).filter(|((f, _), _)| **f <= self.far);
                for ((_, a), b) in near {
                    for i in 0..n {
                        let d = a[i * n] - b[i * n];
                        out.extend([d.re, d.im]);
                    }
                }
            }
            let k = (out.len() as f64).sqrt();
            out.iter_mut().for_each(|v| *v /= k);
            // And how each dimension moves it, where the solver said.
            let mut more = Vec::new();
            for (of, _, _) in runs.iter().filter(|r| !r.0.slopes.is_empty()) {
                let f: Vec<f64> = (of.slopes.iter().map(|s| s.0))
                    .filter(|f| *f <= self.far)
                    .collect();
                let mut m = of.clone();
                m.known = x.to_vec();
                for (d, ours) in m.moved(&f).iter().enumerate() {
                    for (s, at) in ours.iter().zip(&of.slopes) {
                        for (a, b) in s.iter().zip(&at.1[d]) {
                            let d = (a - b) * MOVE;
                            more.extend([d.re, d.im]);
                        }
                    }
                }
            }
            let k = (more.len().max(1) as f64).sqrt();
            out.extend(more.iter().map(|v| v / k));
            out.extend(x.iter().map(|v| pull * v));
            out
        };
        let mut x = self.known.clone();
        for pull in [0.3, 0.1] {
            x = descend(x, |x| miss(x, pull), |_| 0.04, 40).0;
        }
        // (Of S itself: its slopes are not in it.)
        let mut left = 0.0;
        let mut n = 0.0;
        for (of, f, s) in runs {
            let mut m = of.clone();
            m.known = x.clone();
            for ((f, a), b) in f.iter().zip(m.sweep(f, true)).zip(s) {
                if *f <= self.far {
                    let k = self.arms.len() + 1;
                    left += (0..k)
                        .map(|i| (a[i * k] - b[i * k]).norm_sqr())
                        .sum::<f64>();
                    n += 2.0 * k as f64;
                }
            }
        }
        let left = (left / f64::max(n, 1.0)).sqrt();
        (x, left)
    }

    /// `slopes` as text: GHz, the dial from 0, and each port's S j1 change,
    /// real and imaginary.
    pub fn slopes_text(&self) -> String {
        let mut o =
            String::from("# GHz dial, d S11 re im, d S21 re im ... per share of the dimension\n");
        for (f, by) in &self.slopes {
            for (k, s) in by.iter().enumerate() {
                o += &format!("{f:.9} {k}");
                s.iter()
                    .for_each(|v| o += &format!(" {:.6e} {:.6e}", v.re, v.im));
                o.push('\n');
            }
        }
        o
    }

    pub fn read_slopes(&mut self, text: &str) -> Result<(), String> {
        let (n, ports) = (self.dials().len(), self.arms.len() + 1);
        let mut out: Vec<(f64, Vec<Vec<c64>>)> = Vec::new();
        for l in text.lines().filter(|l| !l.starts_with('#')) {
            let v: Vec<f64> = l
                .split_whitespace()
                .filter_map(|v| v.parse().ok())
                .collect();
            if v.len() != 2 + 2 * ports {
                return Err("The slopes are of another design.".into());
            }
            if v[1] == 0.0 {
                out.push((v[0], Vec::new()));
            }
            if let Some(o) = out.last_mut() {
                o.1.push(v[2..].chunks(2).map(|v| c(v[0], v[1])).collect());
            }
        }
        if out.iter().any(|o| o.1.len() != n) {
            return Err("The slopes are of another design.".into());
        }
        self.slopes = out;
        Ok(())
    }

    /// How this design's own S11, S21 ... move with each dial, per share
    /// of it: by dial, by frequency.
    pub fn moved(&self, f: &[f64]) -> Vec<Vec<Vec<c64>>> {
        const STEP: f64 = 1e-4;
        let n = self.arms.len() + 1;
        let was = self.sweep(f, false);
        let x = self.dials();
        (0..x.len())
            .map(|k| {
                let mut y = x.clone();
                y[k] *= 1.0 + STEP;
                (self.with(&y).sweep(f, false).iter().zip(&was))
                    .map(|(a, b)| (0..n).map(|i| (a[i * n] - b[i * n]) / STEP).collect())
                    .collect()
            })
            .collect()
    }

    /// Changed so that the calculation, as the files show it to be wrong,
    /// has the response again.
    pub fn corrected(&self, runs: &[Run]) -> Made {
        let mut m = self.clone();
        (m.known, m.miss) = self.learn(&runs.iter().collect::<Vec<_>>());
        m.settle(120);
        m
    }

    /// The same from arms solved alone: round by round, arm by arm.
    pub fn corrected_by_arms(&self, rounds: &[Vec<Run>]) -> Made {
        let mut m = self.told_by_arms(rounds);
        m.settle(120);
        m
    }

    /// What the arms' solves show, the dimensions as they are.
    fn told_by_arms(&self, rounds: &[Vec<Run>]) -> Made {
        let k: Vec<usize> = (0..self.arms.len()).collect();
        let got = crate::reflectless::at_once(&k, &|k| {
            let runs: Vec<&Run> = rounds.iter().filter_map(|r| r.get(*k)).collect();
            self.alone(*k).learn(&runs)
        });
        let mut m = self.clone();
        m.miss = got.iter().map(|g| g.1).fold(0.0, f64::max);
        if let Some(last) = rounds.last() {
            m.rest = (last.iter().zip(&got))
                .map(|(r, g)| left_of(r, &g.0))
                .collect();
        }
        m.known = got.into_iter().flat_map(|g| g.0).collect();
        m
    }

    /// The same, and then by a solve or a measurement of the whole at these
    /// very dimensions: what it shows beyond the arms' own is small, so each
    /// dimension counts for a little more or less, and what that leaves of S
    /// is carried along as it is.
    pub fn corrected_by_both(&self, rounds: &[Vec<Run>], f: &[f64], s: &[S]) -> Made {
        let mut m = self.told_by_arms(rounds);
        let n = self.arms.len() + 1;
        let (lo, hi) = (0.02 * self.far, 0.97 * self.far);
        let step = (f.len() / 260).max(1);
        let some: Vec<usize> = (0..f.len())
            .step_by(step)
            .filter(|i| (lo..hi).contains(&f[*i]))
            .collect();
        let at: Vec<f64> = some.iter().map(|i| f[*i]).collect();
        let was = m.known.clone();
        let k = ((at.len() * 2 * n) as f64).sqrt();
        let off = |x: &[f64]| -> Vec<f64> {
            let mut t = m.clone();
            t.known = was.iter().zip(x).map(|(a, b)| a + b).collect();
            let own = t.sweep(&at, true);
            let mut out = Vec::with_capacity(at.len() * 2 * n + x.len());
            for (o, i) in own.iter().zip(&some) {
                for j in 0..n {
                    let d = (o[j * n] - s[*i][j * n]) / k;
                    out.extend([d.re, d.im]);
                }
            }
            out.extend(x.iter().map(|v| 0.3 * v));
            out
        };
        let x = descend(vec![0.0; was.len()], off, |_| 0.02, 40).0;
        m.known = was.iter().zip(&x).map(|(a, b)| a + b).collect();
        let own = m.sweep(f, true);
        let more: Vec<(f64, S)> = (f.iter().zip(s).zip(&own))
            .map(|((f, s), o)| (*f, s.iter().zip(o).map(|(a, b)| a - b).collect()))
            .collect();
        m.miss = {
            let v: Vec<f64> = (some.iter())
                .flat_map(|i| (0..n).map(|j| more[*i].1[j * n].norm_sqr()))
                .collect();
            (v.iter().sum::<f64>() / v.len().max(1) as f64).sqrt()
        };
        m.over = Arc::new(more);
        m.settle(120);
        m
    }

    /// How well the solves before foresaw the last round's: arm by arm, per
    /// frequency, the size of what S is off in reflection and in passing.
    pub fn foreseen(&self, rounds: &[Vec<Run>]) -> Vec<Vec<(f64, [f64; 4])>> {
        let Some((last, before)) = rounds.split_last().filter(|r| !r.1.is_empty()) else {
            return Vec::new();
        };
        let n = self.arms.len().min(last.len());
        let k: Vec<usize> = (0..n).collect();
        crate::reflectless::at_once(&k, &|k| {
            let runs: Vec<&Run> = before.iter().filter_map(|r| r.get(*k)).collect();
            let (of, f, s) = &last[*k];
            let mut m = of.clone();
            m.known = self.alone(*k).learn(&runs).0;
            let wide = m.arms.len() + 1;
            let (was, g, t) = runs[runs.len() - 1];
            let mut w = was.clone();
            w.known = m.known.clone();
            let w = w.sweep(f, true);
            (f.iter().zip(m.sweep(f, true)).zip(s).zip(&w))
                .map(|(((f, a), b), w)| {
                    let d = [0, wide].map(|i| (a[i] - b[i]).norm());
                    let j = g.iter().position(|g| (g - f).abs() < 1e-6);
                    let e = [0, wide]
                        .map(|i| j.map_or(f64::NAN, |j| (a[i] + t[j][i] - w[i] - b[i]).norm()));
                    (*f, [d[0], d[1], e[0], e[1]])
                })
                .collect()
        })
    }

    /// Scattering at `f` GHz, port 1 the common one.
    pub fn s(&self, f: f64, loss: bool) -> S {
        self.ready().s(f, self.ask.z0, loss)
    }

    pub fn sweep(&self, f: &[f64], loss: bool) -> Vec<S> {
        let r = self.ready();
        f.iter().map(|f| r.s(*f, self.ask.z0, loss)).collect()
    }

    /// Where to judge it: in each band, the ports it is for.
    fn grid(&self) -> Vec<(Option<usize>, f64)> {
        const N: usize = 44;
        let mut v = Vec::new();
        for (k, b) in self.ask.bands.iter().enumerate() {
            let lo = if b.lo > 0.0 { b.lo } else { 0.05 * b.hi };
            // (Closer at the edges, where it is hard.)
            v.extend((0..N).map(|i| {
                let t = (1.0 - (PI * i as f64 / (N - 1) as f64).cos()) / 2.0;
                (Some(k), lo + (b.hi - lo) * t)
            }));
        }
        // Over the last band nothing is to come out for a while.
        let top = self.ask.bands.last().map_or(1.0, |b| b.hi);
        v.extend((0..20).map(|i| (None, top * (1.18 + 0.02 * f64::from(i)))));
        v
    }

    fn off(&self, grid: &[(Option<usize>, f64)], goal: f64) -> Vec<f64> {
        let n = self.arms.len() + 1;
        let r = self.ready();
        let mut out = Vec::new();
        for (k, f) in grid {
            let s = r.s(*f, self.ask.z0, false);
            if k.is_some() {
                out.push((s[0].norm() / goal).powi(2));
            }
            let want = if k.is_some() {
                self.ask.apart + 2.0
            } else {
                self.ask.over
            };
            for j in (1..n).filter(|j| k.is_none_or(|k| *j != k + 1)) {
                let db = 20.0 * s[j * n].norm().max(1e-9).log10();
                out.push(0.5 * (db + want).max(0.0));
            }
        }
        out.extend(self.fence());
        out
    }

    /// How far each dimension is outside what can be drawn.
    fn fence(&self) -> Vec<f64> {
        let mut out = Vec::new();
        let a = &self.ask;
        let far =
            |v: f64, lo: f64, hi: f64| 40.0 * ((lo / v).ln().max(0.0) + (v / hi).ln().max(0.0));
        for (q, b) in self.arms.iter().zip(&a.bands) {
            // A line much over a quarter wave rings under the band.
            let f0 = if q.grounded() {
                (b.lo + b.hi) / 2.0
            } else {
                b.hi
            };
            let long = C0 / (4e6 * f0 * self.widths.eeff(self.port).sqrt()) * 1.12;
            if let Some([_, g, l]) = q.couple {
                out.push(far(g, a.gap, 1e3));
                out.push(far(l, 2.0, long));
            }
            for (i, [w, l]) in q.lines.iter().enumerate() {
                let side = |i: Option<usize>| i.and_then(|i| q.stubs.get(i)).map_or(0.0, |s| s[0]);
                let room = (side(i.checked_sub(1)) + side(Some(i))) / 2.0 + 0.8;
                // (Beside the coupled strips' ends no wider than between them.)
                let most = q.couple.filter(|_| i == 0).map_or(a.wide, |c| c[0]);
                out.push(far(*w, a.thin, most));
                out.push(far(*l, room, long));
            }
            for [w, l] in &q.stubs {
                out.push(far(*w, a.thin, a.wide));
                out.push(far(*l, 1.5, long));
            }
        }
        if let Some((of, by)) = &self.near {
            for (v, was) in self.dials().iter().zip(of) {
                out.push(far(*v, was * (-by).exp(), was * by.exp()));
                out.push(0.1 * (v / was).ln() / by);
            }
        }
        out
    }

    /// Where on a fine sweep it is worst: each peak of what `off` counts.
    fn peaks(&self) -> (Vec<(Option<usize>, f64)>, f64) {
        const N: usize = 500;
        let r = self.ready();
        let n = self.arms.len() + 1;
        let (mut out, mut most) = (Vec::new(), 0.0f64);
        for (k, b) in self.ask.bands.iter().enumerate() {
            let lo = if b.lo > 0.0 { b.lo } else { 0.02 * b.hi };
            let v: Vec<[f64; 2]> = (0..=N)
                .map(|i| {
                    let f = lo + (b.hi - lo) * i as f64 / N as f64;
                    let s = r.s(f, self.ask.z0, false);
                    let leak = (1..n)
                        .filter(|j| *j != k + 1)
                        .map(|j| s[j * n].norm())
                        .fold(0.0, f64::max);
                    let much = leak * 10f64.powf(self.ask.apart / 20.0);
                    [f, (s[0].norm() / 0.15).max(0.5 * much)]
                })
                .collect();
            for (i, q) in v.iter().enumerate() {
                let l = i.checked_sub(1).map_or(0.0, |i| v[i][1]);
                if q[1] > 0.7 && q[1] >= l && q[1] >= v.get(i + 1).map_or(0.0, |v| v[1]) {
                    out.push((Some(k), q[0]));
                }
                most = most.max(q[1]);
            }
        }
        (out, most)
    }

    /// From a few starts at once, the best kept.
    fn tune(&mut self, rounds: usize) {
        let from: Vec<[f64; 3]> = vec![
            [1.0, 1.0, 1.0],
            [1.8, 1.0, 1.0],
            [1.3, 0.75, 1.3],
            [2.4, 0.6, 1.0],
        ];
        let got = crate::reflectless::at_once(&from, &|k| {
            let mut m = self.clone();
            for a in m.arms.iter_mut() {
                let g = a.grounded();
                for s in &mut a.stubs {
                    s[0] = (s[0] * k[if g { 0 } else { 2 }]).min(self.ask.wide);
                }
                if g {
                    a.lines.iter_mut().for_each(|l| l[0] *= k[1]);
                }
            }
            m.settle(rounds);
            let worst = m.peaks().1;
            (m, worst)
        });
        if let Some((m, _)) = got.into_iter().min_by(|a, b| a.1.total_cmp(&b.1)) {
            *self = m;
        }
    }

    fn settle(&mut self, rounds: usize) {
        let mut grid = self.grid();
        // Towards less and less reflection.
        for goal in [0.3, 0.2, 0.15, 0.12, 0.1, 0.1] {
            let base = self.clone();
            let x0 = base.dials();
            let set = |x: &[f64]| {
                let v: Vec<f64> = x0.iter().zip(x).map(|(a, x)| a * x.exp()).collect();
                base.with(&v)
            };
            let x = descend(
                vec![0.0; x0.len()],
                |x| set(x).off(&grid, goal),
                |_| 0.12,
                rounds / 6,
            );
            *self = set(&x.0);
            grid.extend(self.peaks().0);
        }
        // To the micrometre, as it is drawn.
        let v: Vec<f64> = (self.dials().iter())
            .map(|v| (v * 1e3).round() / 1e3)
            .collect();
        *self = self.with(&v);
    }

    /// The corners `lim` asks for, the drawn one first.
    fn corners(&self, lim: &Limits) -> Vec<Corner> {
        let mut out = vec![Corner {
            etch: 0.0,
            er: 0.0,
            sub: self.ask.sub,
            widths: self.widths.clone(),
            pairs: self.pairs.clone(),
        }];
        let two = |v: f64| if v > 0.0 { vec![-v, v] } else { vec![0.0] };
        if lim.etch <= 0.0 && lim.er <= 0.0 {
            return out;
        }
        for er in two(lim.er) {
            let mut sub = self.ask.sub;
            sub.er *= 1.0 + er;
            let (lo, hi) = (0.7 * self.ask.thin, 1.3 * self.ask.wide.max(self.port));
            let Some(widths) = Widths::new(&sub, lo - lim.etch, hi + lim.etch) else {
                continue;
            };
            let widths = Arc::new(widths);
            for etch in two(lim.etch) {
                let pairs = match &self.pairs {
                    Some(p) => match Strips::new(sub, p.w + etch) {
                        Some(p) => Some(Arc::new(p)),
                        None => continue,
                    },
                    None => None,
                };
                out.push(Corner {
                    etch,
                    er,
                    sub,
                    widths: widths.clone(),
                    pairs,
                });
            }
        }
        out
    }

    /// The same copper as it comes out at a corner.
    fn made_at(&self, k: &Corner) -> Made {
        let mut m = self.clone();
        m.ask.sub = k.sub;
        (m.widths, m.pairs) = (k.widths.clone(), k.pairs.clone());
        m.port += k.etch;
        for a in &mut m.arms {
            if let Some(q) = &mut a.couple {
                q[0] += k.etch;
                q[1] = (q[1] - k.etch).max(0.01);
            }
            for s in a.lines.iter_mut().chain(&mut a.stubs) {
                s[0] += k.etch;
            }
        }
        m
    }

    /// Each demand's share of its limit at one frequency (over 1: missed).
    fn shares(&self, r: &Ready, lim: &Limits, k: Option<usize>, f: f64, out: &mut Vec<f64>) {
        let n = self.arms.len() + 1;
        let s = r.s(f, self.ask.z0, true);
        let half = |v: c64, down: f64| (v.norm() * 10f64.powf(down / 20.0)).sqrt();
        if let Some(k) = k {
            out.push(s[0].norm() * 10f64.powf(lim.refl / 20.0));
            let most = lim.loss.get(k).or(lim.loss.last()).copied().unwrap_or(3.0);
            out.push(-20.0 * s[(k + 1) * n].norm().max(1e-9).log10() / most.max(1e-3));
        }
        let down = if k.is_some() {
            lim.apart
        } else {
            self.ask.over
        };
        for j in (1..n).filter(|j| k.is_none_or(|k| *j != k + 1)) {
            out.push(half(s[j * n], down));
        }
    }

    /// The bands with the slack at their ends, `each` points in every one.
    fn slack_grid(&self, lim: &Limits, each: usize) -> Vec<(Option<usize>, f64)> {
        let mut v = Vec::new();
        for (k, b) in self.ask.bands.iter().enumerate() {
            let hi = b.hi * (1.0 + lim.slack);
            let lo = if b.lo > 0.0 {
                b.lo * (1.0 - lim.slack)
            } else {
                0.03 * hi
            };
            v.extend((0..each).map(|i| {
                let t = (1.0 - (PI * i as f64 / (each - 1) as f64).cos()) / 2.0;
                (Some(k), lo + (hi - lo) * t)
            }));
        }
        let top = self.ask.bands.last().map_or(1.0, |b| b.hi);
        v.extend((0..=each / 4).map(|i| {
            let t = i as f64 / (each / 4) as f64;
            (None, top * (1.18 + 0.38 * t))
        }));
        v
    }

    /// The worst share of a limit over all of the bands and corners (under
    /// 1: every demand is met), and at each corner.
    pub fn share(&self, lim: &Limits) -> (f64, Vec<([f64; 2], f64)>) {
        let v = self.share_at(lim, &self.corners(lim));
        (v.iter().map(|v| v.1).fold(0.0, f64::max), v)
    }

    fn share_at(&self, lim: &Limits, at: &[Corner]) -> Vec<([f64; 2], f64)> {
        let grid = self.slack_grid(lim, 320);
        (at.iter())
            .map(|k| {
                let m = self.made_at(k);
                let r = m.ready();
                let mut v = Vec::new();
                for (b, f) in &grid {
                    m.shares(&r, lim, *b, *f, &mut v);
                }
                ([k.etch, k.er], v.into_iter().fold(0.0, f64::max))
            })
            .collect()
    }

    /// The worst demand pushed down: the shares' p-norm with p doubled from
    /// stage to stage, each stage by least squares.
    fn press(&mut self, lim: &Limits, at: &[Corner], stages: &[i32], rounds: usize) {
        let worst = |m: &Made| m.share_at(lim, at).iter().map(|v| v.1).fold(0.0, f64::max);
        let coarse = self.slack_grid(lim, 48);
        let fine = self.slack_grid(lim, 320);
        let mut best = (self.clone(), worst(self));
        for p in stages {
            let base = best.0.clone();
            // The coarse points, and where a fine sweep is near the worst.
            let grids: Vec<Vec<(Option<usize>, f64)>> = (at.iter())
                .map(|k| {
                    let m = base.made_at(k);
                    let r = m.ready();
                    let v: Vec<f64> = (fine.iter())
                        .map(|(b, f)| {
                            let mut v = Vec::new();
                            m.shares(&r, lim, *b, *f, &mut v);
                            v.into_iter().fold(0.0, f64::max)
                        })
                        .collect();
                    let peak = |i: usize| {
                        let l = i.checked_sub(1).map_or(0.0, |i| v[i]);
                        v[i] > 0.6 * best.1
                            && v[i] >= l
                            && v[i] >= v.get(i + 1).copied().unwrap_or(0.0)
                    };
                    let more = (0..fine.len()).filter(|i| peak(*i)).map(|i| fine[i]);
                    coarse.iter().copied().chain(more).collect()
                })
                .collect();
            let x0 = base.dials();
            let set = |x: &[f64]| {
                let v: Vec<f64> = x0.iter().zip(x).map(|(a, x)| a * x.exp()).collect();
                base.with(&v)
            };
            let top = best.1.max(1e-6);
            let off = |x: &[f64]| {
                let m = set(x);
                let mut out = Vec::new();
                for (k, g) in at.iter().zip(&grids) {
                    let q = m.made_at(k);
                    let r = q.ready();
                    let mut v = Vec::new();
                    for (b, f) in g {
                        q.shares(&r, lim, *b, *f, &mut v);
                    }
                    out.extend(v.iter().map(|u| (u / top).powf(f64::from(*p) / 2.0)));
                }
                out.extend(m.fence());
                out
            };
            let x = descend(vec![0.0; x0.len()], off, |_| 0.05, rounds).0;
            let new = set(&x);
            let much = worst(&new);
            let drawn = |m: &Made| m.fence().iter().all(|v| *v < 0.4);
            if much < best.1 && (drawn(&new) || !drawn(&best.0)) {
                best = (new, much);
            }
        }
        *self = best.0;
        let v: Vec<f64> = (self.dials().iter())
            .map(|v| (v * 1e3).round() / 1e3)
            .collect();
        *self = self.with(&v);
    }

    /// The best worst case from many starts: this design and `starts` more
    /// about it, each tuned towards bands a little wider and further apart,
    /// then the best few pressed at every corner of the tolerances. `say`
    /// hears of it and stops it with false.
    pub fn search(
        &self,
        lim: &Limits,
        starts: usize,
        say: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Made, String> {
        let drawn = self.corners(&Limits {
            etch: 0.0,
            er: 0.0,
            ..lim.clone()
        });
        let all = self.corners(lim);
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut chance = move || {
            seed ^= seed >> 12;
            seed ^= seed << 25;
            seed ^= seed >> 27;
            (seed.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut from: Vec<(Made, bool)> = vec![(self.clone(), false)];
        for i in 0..starts {
            let mut m = self.clone();
            let most = self.near.as_ref().map_or(0.3, |n| n.1.min(0.3));
            let far = most * (i as f64 / starts.max(1) as f64);
            let v: Vec<f64> = (m.dials().iter())
                .map(|v| v * (far * (2.0 * chance() - 1.0)).exp())
                .collect();
            m = m.with(&v);
            m.ask.apart = lim.apart + 1.0 + 14.0 * chance();
            for b in &mut m.ask.bands {
                b.hi *= 1.0 + if b.lo > 0.0 { 0.05 } else { 0.01 } * chance();
                b.lo *= 1.0 - 0.008 * chance();
            }
            from.push((m, true));
        }
        let mut got: Vec<(Made, f64)> = Vec::new();
        let n = from.len();
        for some in from.chunks(4) {
            let v = crate::reflectless::at_once(some, &|(m, tune)| {
                let mut m = m.clone();
                if *tune {
                    m.settle(60);
                }
                m.ask = self.ask.clone();
                m.press(lim, &drawn, &[6, 16], 8);
                let u = m
                    .share_at(lim, &all)
                    .iter()
                    .map(|v| v.1)
                    .fold(0.0, f64::max);
                (m, u)
            });
            got.extend(v);
            got.sort_by(|a, b| a.1.total_cmp(&b.1));
            let best = got.first().map_or(f64::MAX, |g| g.1);
            if !say(&format!(
                "{} of {n} starts: the worst demand at {:.0} % of its limit",
                got.len().min(n),
                100.0 * best
            )) {
                return Err("stopped".into());
            }
        }
        got.truncate(4);
        let mut last = crate::reflectless::at_once(&got, &|(m, _)| {
            let mut m = m.clone();
            m.press(lim, &all, &[8, 16, 32, 64], 12);
            let u = m
                .share_at(lim, &all)
                .iter()
                .map(|v| v.1)
                .fold(0.0, f64::max);
            (m, u)
        });
        last.extend(got);
        let (m, u) = (last.into_iter())
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .ok_or("Nothing was found.")?;
        say(&format!(
            "the worst demand at {:.0} % of its limit",
            100.0 * u
        ));
        Ok(m)
    }

    /// The worst in each band: reflection at the common port, loss, how far
    /// the other outputs are, dB.
    pub fn worst(&self, f: &[f64], s: &[S]) -> Vec<[f64; 3]> {
        let n = self.arms.len() + 1;
        let db = |v: c64| 20.0 * v.norm().max(1e-9).log10();
        (self.ask.bands.iter().enumerate())
            .map(|(k, b)| {
                (f.iter().zip(s))
                    .filter(|(f, _)| **f >= b.lo - 1e-9 && **f <= b.hi + 1e-9)
                    .fold([-200.0, 0.0, 200.0], |w: [f64; 3], (_, s)| {
                        let near = (1..n)
                            .filter(|j| *j != k + 1)
                            .map(|j| -db(s[j * n]))
                            .fold(200.0, f64::min);
                        [
                            w[0].max(db(s[0])),
                            w[1].max(-db(s[(k + 1) * n])),
                            w[2].min(near),
                        ]
                    })
            })
            .collect()
    }

    /// The phase of each band's own way through: the least and the most group
    /// delay (ns) in the band, and how far the phase is at most from a straight
    /// line (degrees).
    pub fn phases(&self, f: &[f64], s: &[S]) -> Vec<[f64; 3]> {
        let n = self.arms.len() + 1;
        (self.ask.bands.iter().enumerate())
            .map(|(k, b)| {
                let (f, s): (Vec<f64>, Vec<c64>) = (f.iter().zip(s))
                    .filter(|(f, _)| **f >= b.lo - 1e-9 && **f <= b.hi + 1e-9)
                    .map(|(f, s)| (*f, s[(k + 1) * n]))
                    .unzip();
                if f.len() < 3 {
                    return [f64::NAN; 3];
                }
                let late = delays(&f, &s);
                let mut turn = vec![0.0];
                for w in s.windows(2) {
                    turn.push(turn[turn.len() - 1] + (w[1] * w[0].conj()).arg());
                }
                let of = f.len() as f64;
                let (mf, mt) = (f.iter().sum::<f64>() / of, turn.iter().sum::<f64>() / of);
                let up: f64 = f.iter().zip(&turn).map(|(f, t)| (f - mf) * (t - mt)).sum();
                let by = up / f.iter().map(|f| (f - mf).powi(2)).sum::<f64>();
                [
                    late.iter().map(|v| v.1).fold(f64::MAX, f64::min),
                    late.iter().map(|v| v.1).fold(f64::MIN, f64::max),
                    (f.iter().zip(&turn))
                        .map(|(f, t)| (t - mt - by * (f - mf)).abs().to_degrees())
                        .fold(0.0, f64::max),
                ]
            })
            .collect()
    }
}

/// The group delay of one S over frequency (GHz), ns, between its points.
pub fn delays(f: &[f64], s: &[c64]) -> Vec<(f64, f64)> {
    (f.windows(2).zip(s.windows(2)))
        .map(|(f, s)| {
            let t = -(s[1] * s[0].conj()).arg() / (2.0 * std::f64::consts::PI * (f[1] - f[0]));
            ((f[0] + f[1]) / 2.0, t)
        })
        .collect()
}

/// What a slope counts for beside S itself: a change of a dimension by so
/// much.
const MOVE: f64 = 0.05;

/// A mesh's nodes and their neighbours, to move the ones between smoothly.
struct Net {
    ptr: Vec<usize>,
    to: Vec<u32>,
    by: Vec<f64>,
}

impl Net {
    fn new(nodes: &[[f64; 3]], tets: &[[u32; 4]]) -> Net {
        let mut e: Vec<(u32, u32)> = Vec::with_capacity(12 * tets.len());
        for t in tets {
            for a in t {
                e.extend(t.iter().filter(|b| *b != a).map(|b| (*a, *b)));
            }
        }
        e.sort_unstable();
        e.dedup();
        let mut ptr = vec![0usize; nodes.len() + 1];
        for (a, _) in &e {
            ptr[*a as usize + 1] += 1;
        }
        (0..nodes.len()).for_each(|i| ptr[i + 1] += ptr[i]);
        // (Near ones pull more.)
        let by = (e.iter())
            .map(|(a, b)| {
                let (p, q) = (nodes[*a as usize], nodes[*b as usize]);
                1e-3 / (0..3)
                    .map(|i| (p[i] - q[i]).powi(2))
                    .sum::<f64>()
                    .sqrt()
                    .max(1e-9)
            })
            .collect();
        Net {
            ptr,
            to: e.into_iter().map(|e| e.1).collect(),
            by,
        }
    }

    /// Every node's value from the fixed ones: the mean of its neighbours'.
    fn smooth(&self, fixed: &[Option<f64>]) -> Vec<f64> {
        let n = fixed.len();
        let mut x: Vec<f64> = fixed.iter().map(|v| v.unwrap_or(0.0)).collect();
        let at = |i: usize| self.ptr[i]..self.ptr[i + 1];
        let sum: Vec<f64> = (0..n)
            .map(|i| self.by[at(i)].iter().sum::<f64>().max(1e-300))
            .collect();
        // Conjugate gradients on the free nodes, scaled by their sums.
        let times = |v: &[f64]| -> Vec<f64> {
            (0..n)
                .map(|i| {
                    if fixed[i].is_some() {
                        return 0.0;
                    }
                    let near: f64 = at(i).map(|k| self.by[k] * v[self.to[k] as usize]).sum();
                    sum[i] * v[i] - near
                })
                .collect()
        };
        let mut r: Vec<f64> = times(&x).iter().map(|v| -v).collect();
        let mut z: Vec<f64> = r.iter().zip(&sum).map(|(r, s)| r / s).collect();
        let mut p = z.clone();
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        let mut rz = dot(&r, &z);
        let first = rz;
        for _ in 0..600 {
            if rz <= 1e-14 * first || rz <= 0.0 {
                break;
            }
            let q = times(&p);
            let a = rz / dot(&p, &q);
            for i in 0..n {
                x[i] += a * p[i];
                r[i] -= a * q[i];
                z[i] = r[i] / sum[i];
            }
            let new = dot(&r, &z);
            let b = new / rz;
            rz = new;
            (0..n).for_each(|i| p[i] = z[i] + b * p[i]);
        }
        x
    }
}

impl Ready {
    fn s(&self, f: f64, z0: f64, loss: bool) -> S {
        let z = c(z0, 0.0);
        // Each arm from the junction to its port; then the common line.
        let m: Vec<M> = (self.arms.iter().enumerate())
            .map(|(k, a)| {
                let m = (a.iter()).fold([one(), c(0.0, 0.0), c(0.0, 0.0), one()], |m, p| {
                    times(m, p.abcd(f, loss))
                });
                let Some((long, rest)) = self.rest.get(k) else {
                    return m;
                };
                let Some(more) = between(rest, f) else {
                    return m;
                };
                let l = along(&self.lead, *long, f, loss);
                let mut s = waves(&times(l, m), z);
                (s[0], s[3]) = (s[0] + more[0], s[3] + more[3]);
                (s[1], s[2]) = (s[1] * (one() + more[1]), s[2] * (one() + more[2]));
                times([l[3], -l[1], -l[2], l[0]], chain(&s, z))
            })
            .collect();
        let mut s = star(&along(&self.lead, self.long, f, loss), &m, z);
        let i = self.over.partition_point(|r| r.0 <= f);
        if let (Some(b), Some(a)) = (
            self.over.get(i),
            i.checked_sub(1).and_then(|i| self.over.get(i)),
        ) {
            let t = (f - a.0) / (b.0 - a.0);
            for (v, (p, q)) in s.iter_mut().zip(a.1.iter().zip(&b.1)) {
                *v += p * (1.0 - t) + q * t;
            }
        }
        s
    }
}

/// What a solve of one arm is more than its calculation with these `known`.
fn left_of(run: &Run, known: &[f64]) -> Rest {
    let (of, f, s) = run;
    let mut m = of.clone();
    m.known = known.to_vec();
    m.rest.clear();
    let own = m.sweep(f, true);
    let v = (f.iter().zip(s).zip(&own))
        .map(|((f, s), o)| {
            let of = |i: usize| if [0, 3].contains(&i) { one() } else { o[i] };
            (*f, std::array::from_fn(|i| (s[i] - o[i]) / of(i)))
        })
        .collect();
    Arc::new(v)
}

/// `Made::rest` at a frequency; nothing outside of where it is known.
fn between(rest: &[(f64, [c64; 4])], f: f64) -> Option<[c64; 4]> {
    let i = rest.partition_point(|r| r.0 <= f);
    if i == rest.len() && rest.last().is_some_and(|r| r.0 == f) {
        return rest.last().map(|r| r.1);
    }
    let (b, a) = (rest.get(i)?, rest.get(i.checked_sub(1)?)?);
    let t = (f - a.0) / (b.0 - a.0);
    Some(std::array::from_fn(|k| a.1[k] * (1.0 - t) + b.1[k] * t))
}

/// A two-port's chain from S11, S12, S21, S22, and back.
fn chain(s: &[c64], z: c64) -> M {
    let (a, b) = (one() + s[0], one() - s[0]);
    let (d, e) = (one() + s[3], one() - s[3]);
    let (x, t) = (s[1] * s[2], s[2] * 2.0);
    [
        (a * e + x) / t,
        z * (a * d - x) / t,
        (b * e - x) / (z * t),
        (b * d + x) / t,
    ]
}

fn waves(m: &M, z: c64) -> [c64; 4] {
    let (b, k) = (m[1] / z, m[2] * z);
    let d = m[0] + b + k + m[3];
    let two = c(2.0, 0.0);
    [
        (m[0] + b - k - m[3]) / d,
        two * (m[0] * m[3] - m[1] * m[2]) / d,
        two / d,
        (b + m[3] - m[0] - k) / d,
    ]
}

/// All ports' S from the common port's line and the arms, each from the
/// junction out.
fn star(lead: &M, arms: &[M], z: c64) -> S {
    let all: Vec<&M> = std::iter::once(lead).chain(arms).collect();
    let n = all.len();
    // What the junction sees into each, its port on the end.
    let y: Vec<c64> = (all.iter())
        .map(|m| (m[2] * z + m[3]) / (m[0] * z + m[1]))
        .collect();
    let sum = y.iter().fold(c(0.0, 0.0), |a, b| a + b);
    let mut s = vec![c(0.0, 0.0); n * n];
    for j in 0..n {
        // A wave of one volt into port j: turned about, its arm ends on
        // the others' admittance.
        let q = all[j];
        let t = sum - y[j];
        let (a, b, cc, d) = (q[3], q[1], q[2], q[0]);
        let (top, low) = (a + b * t, cc + d * t);
        let yin = low / top;
        let r = (one() - yin * z) / (one() + yin * z);
        s[j * n + j] = r;
        let v = (one() + r) / top;
        for (i, m) in all.iter().enumerate() {
            if i != j {
                s[i * n + j] = v / (m[0] + m[1] / z);
            }
        }
    }
    s
}

fn along(m: &Modes, len: f64, f: f64, loss: bool) -> M {
    let (n, t) = m.y(len.max(1e-6), f, loss);
    from_y(n[0], t[0], n[0])
}

fn from_y(y11: c64, y21: c64, y22: c64) -> M {
    let k = c(-1.0, 0.0) / y21;
    [y22 * k, k, (y11 * y22 - y21 * y21) * k, y11 * k]
}

/// What is drawn, mm.
#[derive(Clone, Debug)]
pub struct Plan {
    pub frame: Rect,
    pub top: Vec<Rect>,
    /// To ground, each `Ask::via` wide.
    pub vias: Vec<[f64; 2]>,
    /// Where each port is, and whether on the board's left or right edge.
    pub ports: Vec<([f64; 2], bool)>,
}

/// All ports' S from a Touchstone file, port 1 the common one.
pub fn from_network(n: &crate::touchstone::Network, ports: usize) -> Result<Vec<S>, String> {
    if n.ports != ports {
        return Err(format!("the file has {} ports, not {ports}", n.ports));
    }
    let one = |v: &Vec<_>| v.iter().map(|v: &crate::fdtd::Cx| c(v.re, v.im)).collect();
    Ok(n.s.iter().map(one).collect())
}

fn shunt(y: c64) -> M {
    [one(), c(0.0, 0.0), y, one()]
}

impl Piece {
    fn abcd(&self, f: f64, loss: bool) -> M {
        match self {
            Piece::Line(m, l) => along(m, *l, f, loss),
            Piece::Open(m, l) => {
                let q = along(m, *l, f, loss);
                shunt(q[2] / q[0])
            }
            Piece::Shorted(m, l, henry) => {
                let q = along(m, *l, f, loss);
                let x = c(0.0, 2e9 * PI * f * henry);
                shunt((q[2] * x + q[3]) / (q[0] * x + q[1]))
            }
            Piece::Couple(m, l) => {
                // In: strips 0 and 2 at the near end. Out: strip 1 at the
                // far one. Open: 1 near, 0 and 2 far, alike.
                let (n, t) = m.y(l.max(1e-6), f, loss);
                let outer = |v: &[c64]| v[0] + v[2] + v[6] + v[8];
                let cross = |v: &[c64]| v[1] + v[7];
                // (in, open far pair, open near middle, out)
                let (aa, ab, am, ao) = (outer(&n), outer(&t), cross(&n), cross(&t));
                let (bb, bm, bo) = (outer(&n), cross(&t), cross(&n));
                let (mm, mo, oo) = (n[4], t[4], n[4]);
                let det = bb * mm - bm * bm;
                let cut = |u: [c64; 2], v: [c64; 2]| {
                    (u[0] * (mm * v[0] - bm * v[1]) + u[1] * (bb * v[1] - bm * v[0])) / det
                };
                let (p, q) = ([ab, am], [bo, mo]);
                from_y(aa - cut(p, p), ao - cut(p, q), oo - cut(q, q))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diplexer_parts_two_bands() {
        let m = Made::design(&Ask::default()).unwrap();
        let f: Vec<f64> = (1..=560).map(|i| 0.01 * f64::from(i)).collect();
        let s = m.sweep(&f, true);
        for w in m.worst(&f, &s) {
            assert!(w[0] < -14.0 && w[1] < 2.0 && w[2] > 34.0, "{w:?}");
        }
        // Some length more at a port: that much later, no less straight.
        let far: Vec<S> = (f.iter().zip(&s))
            .map(|(f, s)| {
                let w = c64::from_polar(1.0, -2.0 * std::f64::consts::PI * f * 0.5);
                s.iter().map(|v| v * w).collect()
            })
            .collect();
        for (a, b) in m.phases(&f, &s).iter().zip(m.phases(&f, &far)) {
            assert!(a[0] > 0.1 && a[1] >= a[0] && a[1] < 10.0, "{a:?}");
            assert!((b[0] - a[0] - 0.5).abs() < 1e-6 && (b[1] - a[1] - 0.5).abs() < 1e-6);
            assert!((b[2] - a[2]).abs() < 1e-6);
        }
        // Each way the same, and nothing out that did not go in.
        for s in m.sweep(&f, false) {
            for i in 0..3 {
                let all: f64 = (0..3).map(|j| s[i * 3 + j].norm().powi(2)).sum();
                assert!((all - 1.0).abs() < 1e-6, "{all}");
                for j in 0..i {
                    assert!((s[i * 3 + j] - s[j * 3 + i]).norm() < 1e-7);
                }
            }
        }
        // Its arms alone, joined, are the whole; and what is off in them is
        // found again.
        let mut run = Vec::new();
        for k in 0..2 {
            // (As a solver would have the copper: sheets.)
            let of = m.alone(k).as_solver().unwrap();
            let mut one = of.clone();
            one.known.iter_mut().for_each(|v| *v = 0.02);
            run.push((of, f.clone(), one.sweep(&f, true)));
        }
        let (at, whole) = m.joined(&run).unwrap();
        let mut off = m.as_solver().unwrap();
        off.known.iter_mut().for_each(|v| *v = 0.02);
        let (seen, miss) = m.as_solved(&run, &f).unwrap();
        assert!(miss < 0.02, "{miss}");
        for (a, b) in whole.iter().zip(off.sweep(&at, true)) {
            assert!(a.iter().zip(&b).all(|(a, b)| (a - b).norm() < 1e-6));
        }
        // (S as a size: in dB a hair at a steep edge is much.)
        let real = off.sweep(&f, true);
        let apart: f64 = (seen.iter().zip(&real))
            .map(|(a, b)| {
                (0..3)
                    .map(|i| (a[i * 3] - b[i * 3]).norm_sqr())
                    .sum::<f64>()
            })
            .sum();
        let apart = (apart / (3 * f.len()) as f64).sqrt();
        assert!(apart < 0.03, "{apart}");
        let mut better = m.corrected_by_arms(&[run]);
        assert!(better.miss < 0.02, "{}", better.miss);
        better.known = off.known.clone();
        let w = better.worst(&f, &better.sweep(&f, true));
        assert!(w.iter().all(|w| w[0] < -11.0), "{w:?}");
    }

    /// The slopes from the fields, against the same mesh with its nodes
    /// really moved: a line with one stub, its via and a coupled start.
    #[test]
    #[ignore = "a minute of 3D"]
    fn the_solver_knows_where_each_dimension_goes() {
        let mut a = Ask::default();
        a.bands[1].order = 1;
        a.bands[1].lo = 3.0;
        a.bands[0].order = 1;
        let m = Made::start(&a).unwrap().alone(1);
        // (Its line starts as wide as the port's: a step that opens.)
        let mut x = m.dials();
        x[2] *= 1.1;
        let m = m.with(&x);
        let f = vec![2.6, 3.5];
        let bare = |m: &Made| {
            let mut q = m.model();
            q.copper = None;
            q
        };
        let mesh = m.model().every_edge(4.0, 60_000);
        let run = |q: &crate::fem3d::Model, mesh: crate::fem3d::Mesh, slopes: bool| {
            let mut s = m.setup(1);
            (s.start, s.sweep, s.interp_tol) = (Some(mesh), f.clone(), 0.0);
            (s.max_passes, s.min_passes, s.iterative) = (1, 1, Some(false));
            s.slopes = slopes;
            crate::fem3d::solve(q, &s, |_| true).unwrap()
        };
        let sol = run(&bare(&m), mesh, true);
        let s = sol.slopes.as_ref().unwrap();
        let got = m.by_dial(s);
        let net = Net::new(&s.nodes, &s.tets);
        let mut bad = 0;
        const BY: f64 = 1e-4;
        for k in 0..m.dials().len() {
            let v = m.motion(k, &s.nodes, &net);
            let at = |by: f64| {
                let mut x = m.dials();
                x[k] *= 1.0 + by;
                let mut mesh = crate::fem3d::Mesh {
                    nodes: s.nodes.clone(),
                    tets: s.tets.clone(),
                    short: false,
                };
                for (n, v) in mesh.nodes.iter_mut().zip(&v) {
                    (0..2).for_each(|i| n[i] += by * v[i]);
                }
                // (The model rounds its copper's outline to a nanometre: it
                // goes with the nodes here.)
                let mut q = bare(&m.with(&x));
                for (new, was) in q.sheets.iter_mut().zip(bare(&m).sheets).skip(1) {
                    new.poly = was.poly;
                    let at: Vec<[f64; 3]> = new.poly.iter().map(|p| [p[0], p[1], was.at]).collect();
                    let u = m.motion(k, &at, &Net::new(&at, &[]));
                    for (p, u) in new.poly.iter_mut().zip(u) {
                        (0..2).for_each(|i| p[i] += by * u[i]);
                    }
                }
                for (new, was) in q.lumped.iter_mut().zip(bare(&m).lumped) {
                    let mid = (was.lo[0] + was.hi[0]) / 2.0;
                    let on = [mid, was.z];
                    let p = [on[was.axis ^ 1], on[was.axis], 0.0];
                    let u = m.motion(k, &[p], &Net::new(&[p], &[]))[0];
                    new.z = was.z + by * u[was.axis];
                    let side = by * u[was.axis ^ 1];
                    (new.lo[0], new.hi[0]) = (was.lo[0] + side, was.hi[0] + side);
                }
                let go = |p: &mut [f64; 3], was: [f64; 3]| {
                    let u = m.motion(k, &[was], &Net::new(&[was], &[]))[0];
                    (0..2).for_each(|i| p[i] = was[i] + by * u[i]);
                };
                let was = bare(&m);
                go(&mut q.lo, was.lo);
                go(&mut q.hi, was.hi);
                for (new, was) in q.solids.iter_mut().zip(&was.solids) {
                    use crate::fem3d::Shape::Box;
                    if let (Box { lo, hi }, Box { lo: a, hi: b }) = (&mut new.shape, &was.shape) {
                        go(lo, *a);
                        go(hi, *b);
                    }
                }
                run(&q, mesh, false).s
            };
            let (up, down) = (at(BY), at(-BY));
            for i in 0..f.len() {
                for j in 0..2 {
                    let real = (up[i][j * 2] - down[i][j * 2]) / (2.0 * BY);
                    let ours = got[i].1[k][j];
                    println!(
                        "dial {k} {} GHz S{}1: moved {real:.4} slopes {ours:.4}",
                        f[i],
                        j + 1
                    );
                    bad += usize::from((real - ours).norm() > 0.02 + 0.03 * real.norm());
                }
            }
        }
        assert_eq!(bad, 0);
    }

    #[test]
    fn the_worst_case_gets_better() {
        let m = Made::design(&Ask::default()).unwrap();
        let lim = Limits {
            etch: 0.01,
            er: 0.01,
            ..Default::default()
        };
        let (was, at) = m.share(&lim);
        assert_eq!(at.len(), 5);
        let mut better = m.clone();
        better.press(&lim, &m.corners(&lim), &[8, 16], 6);
        let (now, _) = better.share(&lim);
        assert!(now < 0.97 * was, "{was} {now}");
        assert!(better.fence().iter().all(|v| *v < 0.5));
        // The drawn corner is the design itself.
        let as_is = m.made_at(&m.corners(&lim)[0]);
        assert_eq!(as_is.dials(), m.dials());
    }

    #[test]
    fn the_copper_is_whole() {
        let m = Made::start(&Ask::default()).unwrap();
        for m in [m.clone(), m.alone(1)] {
            let (p, b) = (m.plan(), m.to_board());
            assert_eq!(p.ports.len(), m.arms.len() + 1);
            assert_eq!(b.geometry.vias.len(), p.vias.len());
            assert!(m.script("x").script.contains("P2"));
            let sizes = m.dials();
            assert_eq!(m.with(&sizes).dials(), sizes);
        }
        let mut a = Ask::default();
        a.bands[1].lo = 1.0;
        assert!(Made::design(&a).is_err());
    }

    /// The junction with both arms on it, and the two arms solved alone and
    /// joined: how much is missed by solving them alone.
    #[test]
    #[ignore = "some minutes of 3D"]
    fn the_junction_is_the_sum_of_its_arms() {
        let mut m = Made::start(&Ask::default()).unwrap();
        m.arms[0].lines = vec![[0.21, 8.3]];
        m.arms[0].stubs = vec![[2.2, 9.9]];
        m.arms[0].lines.push([0.8, 6.0]);
        m.arms[1].couple = Some([m.arms[1].couple.unwrap()[0], 0.149, 7.59]);
        m.arms[1].lines = vec![[0.2, 3.56]];
        m.arms[1].stubs = vec![];
        m.known = vec![0.0; m.dials().len()];
        let f = vec![0.8, 1.5, 1.9, 2.4, 3.2, 4.0];
        let run = |m: &Made| {
            let q = m.model();
            let mut s = m.setup(0);
            s.start = q.layered(4.0, 100_000);
            (s.sweep, s.f_adapt, s.interp_tol) = (f.clone(), 4.0, 0.0);
            (s.max_passes, s.iterative, s.also) = (1, Some(false), vec![]);
            s.max_unknowns = usize::MAX;
            let s = crate::fem3d::solve(&q, &s, |_| true).unwrap();
            println!("{} unknowns", s.passes[0].unknowns);
            (m.as_solver().unwrap(), s.f, s.s)
        };
        let runs: Vec<Run> = (0..2).map(|k| run(&m.alone(k))).collect();
        let (at, sum) = m.joined(&runs).unwrap();
        let (_, g, whole) = run(&m);
        assert_eq!(at.len(), g.len());
        for ((f, a), b) in at.iter().zip(&sum).zip(&whole) {
            let d: Vec<String> = [0, 3, 6, 4, 7, 8]
                .iter()
                .map(|i| format!("{:.3} ({:.3})", (a[*i] - b[*i]).norm(), b[*i].norm()))
                .collect();
            println!(
                "{f:.2} GHz S11 S21 S31 S22 S32 S33 off (size): {}",
                d.join(" ")
            );
        }
    }
}
