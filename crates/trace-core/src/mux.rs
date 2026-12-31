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
    /// Up to where it is looked at, GHz.
    far: f64,
    widths: Arc<Widths>,
    pairs: Option<Arc<Strips>>,
}

/// Scattering between all the ports, the common one first, row by row.
pub type S = Vec<c64>;

/// What a 3D solve or HFSS gave for a design: GHz and S.
pub type Run = (Made, Vec<f64>, Vec<S>);

struct Ready {
    arms: Vec<Vec<Piece>>,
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

    fn start(ask: &Ask) -> Result<Made, String> {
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
        Ready {
            arms,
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
        let (p, s) = (self.plan(), &self.ask.sub);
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
        let half = self.port / 2.0;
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
            start: (unknowns > 0).then(|| self.model().every_edge(top, unknowns)),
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

    /// The same copper as sheets without thickness, as the 3D solver has it.
    pub fn as_sheets(&self) -> Option<Made> {
        let mut m = self.clone();
        m.ask.sub.t = m.ask.sub.t.min(0.001);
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
        let m = self.model().every_edge(top, 50_000_000);
        // (As `every_edge` counts them.)
        (m.tets.len() as f64 * 6.4 / 0.85 / 1e4).ceil() as usize * 10_000
    }

    /// Each arm solved in 3D by itself, one after the other, on no fewer
    /// than `enough` unknowns.
    pub fn solve_arms(
        &self,
        unknowns: usize,
        say: &mut dyn FnMut(&str) -> bool,
        done: &mut dyn FnMut(usize, &Run) -> Result<(), String>,
    ) -> Result<Vec<Run>, String> {
        let mut out = Vec::new();
        for k in 0..self.arms.len() {
            let m = self.alone(k);
            let n = unknowns.max(m.enough());
            say(&format!("band {} alone, up to {n} unknowns", k + 1));
            // Each point solved, none drawn between two others: a filter's
            // edge comes out wrong there, and would be learnt as such.
            let mut setup = m.setup(n);
            (setup.sweep, setup.interp_tol) = (m.points(), 0.0);
            setup.iterative = Some(false);
            let sol =
                crate::fem3d::solve(&m.model(), &setup, |l| say(&format!("band {}: {l}", k + 1)))?;
            let of = m.as_sheets().ok_or("The field solver gave no answer.")?;
            // Only what was solved.
            let (f, s) = (sol.f.into_iter().zip(sol.s))
                .filter(|(f, _)| sol.solved.iter().any(|g| (g - f).abs() < 1e-9))
                .unzip();
            out.push((of, f, s));
            done(k, &out[k])?;
        }
        Ok(out)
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
        let mut m = self.as_sheets()?;
        let got: Vec<(Vec<f64>, f64)> = (runs.iter().enumerate())
            .map(|(k, r)| self.alone(k).learn(&[r]))
            .collect();
        let miss = got.iter().map(|g| g.1).fold(0.0, f64::max);
        m.known = got.into_iter().flat_map(|g| g.0).collect();
        Some((m.sweep(f, true), miss))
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
            out.extend(x.iter().map(|v| pull * v));
            out
        };
        let mut x = self.known.clone();
        for pull in [0.3, 0.1] {
            x = descend(x, |x| miss(x, pull), |_| 0.04, 40).0;
        }
        let left = miss(&x, 0.0).iter().map(|v| v * v).sum::<f64>().sqrt();
        (x, left)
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
        let k: Vec<usize> = (0..self.arms.len()).collect();
        let got = crate::reflectless::at_once(&k, &|k| {
            let runs: Vec<&Run> = rounds.iter().filter_map(|r| r.get(*k)).collect();
            self.alone(*k).learn(&runs)
        });
        let mut m = self.clone();
        m.miss = got.iter().map(|g| g.1).fold(0.0, f64::max);
        m.known = got.into_iter().flat_map(|g| g.0).collect();
        m.settle(120);
        m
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
        // What can be drawn.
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
}

impl Ready {
    fn s(&self, f: f64, z0: f64, loss: bool) -> S {
        let z = c(z0, 0.0);
        // Each arm from the junction to its port; then the common line.
        let m: Vec<M> = (self.arms.iter())
            .map(|a| {
                (a.iter()).fold([one(), c(0.0, 0.0), c(0.0, 0.0), one()], |m, p| {
                    times(m, p.abcd(f, loss))
                })
            })
            .collect();
        star(&along(&self.lead, self.long, f, loss), &m, z)
    }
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
            let of = m.alone(k).as_sheets().unwrap();
            let mut one = of.clone();
            one.known.iter_mut().for_each(|v| *v = 0.02);
            run.push((of, f.clone(), one.sweep(&f, true)));
        }
        let mut off = m.as_sheets().unwrap();
        off.known.iter_mut().for_each(|v| *v = 0.02);
        let (seen, miss) = m.as_solved(&run, &f).unwrap();
        assert!(miss < 0.02, "{miss}");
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
}
