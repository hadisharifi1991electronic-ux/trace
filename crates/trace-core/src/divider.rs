//! Wideband splitters (combiners) and baluns in microstrip on two layers.
//!
//! A Wilkinson of several quarter-wave sections: two arms side by side, a
//! resistor across them at every section's end. By symmetry it is two
//! halves, one with both arms alike and one with them opposite, so S and
//! the power in each resistor come straight from two chains of lines.
//!
//! A Marchand balun: a window in the ground with two strips across it, end
//! to end, each a quarter wave long and joined to the ground at the
//! window's edge. The input line runs over the first, across the gap
//! between them and on over the second, where it ends open. The two strips'
//! ends at the gap are the outputs, brought up through vias; the shape is
//! the same for both, so they are opposite at any frequency. The field in
//! the window points away from the strip on both of its sides, so it
//! radiates little, unlike a slot's.
//!
//! Nothing in it takes what arrives alike at both outputs, so they are
//! neither matched nor apart. The isolated one is a splitter instead, with
//! an inverter in each arm: the line crosses a slot in the ground and ends
//! open past it, and another takes the wave from the slot further along. The
//! two are the same but for the way the second line leaves the slot, which
//! turns the wave over at any frequency. A quarter wave of slot past either
//! crossing and a quarter wave of line past the slot make each crossing a
//! band-pass, three to one wide and more.

use crate::field;
use crate::filter_copper::Rect;
use crate::filter_line::Sub;
use faer::c64;
use std::f64::consts::PI;

const C0: f64 = 299_792_458.0;
pub(crate) const MIL: f64 = 39.370_078_74;
const MM: f64 = 1e-3;
/// The balun's vias, their pads and the gap between its strips, mm.
const HOLE: f64 = 0.3;
const PAD: f64 = 0.7;
const GAP: f64 = 0.3;
/// Its outputs, middle to middle.
const OUT: f64 = 3.0;
/// The isolated one: its lines' open ends begin this far past the slot, and
/// its outputs turn aside this far from it. (The slot's own ends begin at the
/// lines' edges: edges that nearly meet cost the solver most.)
const PAST: f64 = 0.3;
const TURN: f64 = 4.0;
/// The number of a ground with a window in it.
const GROUND: u32 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Wilkinson,
    Marchand,
    /// A splitter with an inverter in each arm, one of them turned over.
    Isolated,
}

impl Kind {
    pub const ALL: [(&'static str, Kind); 3] = [
        ("splitter", Kind::Wilkinson),
        ("balun", Kind::Marchand),
        ("isolated-balun", Kind::Isolated),
    ];

    /// Are its outputs opposite?
    pub fn balun(self) -> bool {
        self != Kind::Wilkinson
    }

    /// Is it, or does it begin with, a splitter with its resistors?
    pub fn splits(self) -> bool {
        self != Kind::Marchand
    }

    /// Has it resistors, that is, are its outputs matched and isolated?
    pub fn isolates(self) -> bool {
        self != Kind::Marchand
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Wilkinson => "Wilkinson splitter / combiner",
            Kind::Marchand => "Marchand balun",
            Kind::Isolated => "Balun with isolated outputs",
        }
    }
}

/// A chip resistor's land, mm: how wide it is along the arm, the gap
/// between its two pads, and each pad's depth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chip {
    pub name: &'static str,
    pub wide: f64,
    pub gap: f64,
    pub pad: f64,
}

pub const CHIPS: [Chip; 6] = [
    chip("0402", 0.55, 0.45, 0.50),
    chip("0603", 0.90, 0.70, 0.80),
    chip("0805", 1.35, 0.95, 1.00),
    chip("1206", 1.70, 1.80, 1.10),
    chip("2010", 2.65, 3.30, 1.25),
    chip("2512", 3.30, 4.30, 1.40),
];

const fn chip(name: &'static str, wide: f64, gap: f64, pad: f64) -> Chip {
    Chip {
        name,
        wide,
        gap,
        pad,
    }
}

/// What is wanted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ask {
    pub kind: Kind,
    /// GHz.
    pub lo: f64,
    pub hi: f64,
    pub z0: f64,
    pub sub: Sub,
    /// Quarter-wave sections of the splitter, or of the balun's input line.
    pub sections: usize,
    /// Which of `CHIPS`.
    pub chip: usize,
    /// Power into each of the two arms when combining, W.
    pub watts: f64,
    /// Narrowest line, mm.
    pub least: f64,
    /// Line from the ports to the splitter, mm.
    pub feed: f64,
}

impl Ask {
    pub fn new(kind: Kind) -> Ask {
        Ask {
            kind,
            lo: 2.0,
            hi: 6.0,
            z0: 50.0,
            sub: Sub {
                strip: false,
                er: 3.66,
                tand: 0.0037,
                h: 0.508,
                t: 0.035,
                rough: 0.0,
                sigma: crate::filter_line::COPPER,
            },
            sections: if kind.splits() { 3 } else { 2 },
            chip: 1,
            watts: 1.0,
            least: 0.15,
            feed: 6.0,
        }
    }

    fn check(&self) -> Result<(), String> {
        if !(self.lo > 0.0 && self.hi > self.lo && self.hi < 60.0) {
            return Err("The band must run upwards from above 0 GHz.".into());
        }
        if self.sub.strip || !(self.sub.er >= 1.0 && self.sub.h > 0.0) {
            return Err("These stand on microstrip: a laminate over a ground.".into());
        }
        if !(1..=6).contains(&self.sections) {
            return Err("1 to 6 sections.".into());
        }
        if self.chip >= CHIPS.len() || !(self.z0 > 5.0 && self.least > 0.02) {
            return Err("Check the resistor's size, the impedance and the narrowest line.".into());
        }
        Ok(())
    }
}

pub(crate) fn c(re: f64, im: f64) -> c64 {
    c64::new(re, im)
}

pub(crate) fn size(v: c64) -> f64 {
    v.re.hypot(v.im)
}

/// One way for a wave to go along a line of some width.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Way {
    pub(crate) z: f64,
    pub(crate) e: f64,
    tan: f64,
    /// Series resistance at 1 GHz, ohm a metre.
    r: f64,
}

/// ABCD.
pub(crate) type M = [c64; 4];

fn mul(a: M, b: M) -> M {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
    ]
}

impl Way {
    /// `len` mm of it at `f` GHz.
    pub(crate) fn line(&self, len: f64, f: f64, rough: f64) -> M {
        let beta = 2.0 * PI * f * 1e9 * self.e.sqrt() / C0;
        let rs = self.r * f.sqrt() * crate::sim::loss::rough(f * 1e9, rough);
        let a = beta * self.tan / 2.0 + rs / (2.0 * self.z);
        let (a, b) = (a * len * MM, beta * len * MM);
        let ch = c(a.cosh() * b.cos(), a.sinh() * b.sin());
        let sh = c(a.sinh() * b.cos(), a.cosh() * b.sin());
        [ch, sh * c(self.z, 0.0), sh / c(self.z, 0.0), ch]
    }
}

/// A line on its own and two of them side by side, by width: the field
/// solver's answers at some widths, joined.
#[derive(Clone, Debug)]
pub(crate) struct Widths {
    w: Vec<f64>,
    pub(crate) single: Vec<Way>,
    /// Two of them alike and opposite, their middles `apart` mm apart.
    even: Vec<Way>,
    odd: Vec<Way>,
}

impl Widths {
    pub(crate) fn new(sub: &Sub, least: f64, most: f64, apart: Option<f64>) -> Option<Widths> {
        let g = sub.geometry();
        let n = 12;
        let w: Vec<f64> = (0..n)
            .map(|i| least * (most / least).powf(i as f64 / (n - 1) as f64))
            .collect();
        let (mut single, mut even, mut odd) = (Vec::new(), Vec::new(), Vec::new());
        for w in &w {
            let l = field::single(&g, w * MIL)?;
            let one = Way {
                z: l.z0,
                e: l.eeff,
                tan: l.tan_eff,
                r: l.r_ghz,
            };
            single.push(one);
            if let Some(d) = apart {
                let p = field::pair(&g, w * MIL, (d - w) * MIL)?;
                odd.push(Way {
                    z: p.z_odd,
                    e: p.e_odd,
                    tan: p.tan_odd,
                    r: p.r_odd_ghz,
                });
                even.push(Way {
                    z: p.z_even,
                    e: p.e_even,
                    ..one
                });
            }
        }
        Some(Widths {
            w,
            single,
            even,
            odd,
        })
    }

    pub(crate) fn at(&self, of: &[Way], w: f64) -> Way {
        let n = self.w.len();
        let k = self.w.partition_point(|x| *x < w).clamp(1, n - 1) - 1;
        let t = (w / self.w[k]).ln() / (self.w[k + 1] / self.w[k]).ln();
        let (a, b) = (of[k], of[k + 1]);
        let mix = |a: f64, b: f64| a + (b - a) * t;
        Way {
            z: mix(a.z.ln(), b.z.ln()).exp(),
            e: mix(a.e, b.e),
            tan: mix(a.tan, b.tan),
            r: mix(a.r.ln(), b.r.ln()).exp(),
        }
    }

    pub(crate) fn width(&self, z: f64) -> f64 {
        let (mut a, mut b) = (self.w[0], self.w[self.w.len() - 1]);
        for _ in 0..50 {
            let m = (a * b).sqrt();
            if self.at(&self.single, m).z > z {
                a = m;
            } else {
                b = m;
            }
        }
        (a * b).sqrt()
    }
}

/// K(k) / K(k').
pub(crate) fn ratio(k: f64) -> f64 {
    let agm = |mut a: f64, mut b: f64| {
        for _ in 0..20 {
            (a, b) = ((a + b) / 2.0, (a * b).sqrt());
        }
        a
    };
    agm(1.0, k) / agm(1.0, (1.0 - k * k).sqrt())
}

/// A strip `w` mm wide with a gap `s` mm to the ground on both sides, under
/// a laminate `h` mm thick and with air on the other side: impedance and
/// effective permittivity (by conformal mapping).
pub fn coplanar(er: f64, h: f64, w: f64, s: f64) -> [f64; 2] {
    let (a, b) = (w / 2.0, w / 2.0 + s);
    let k = ratio(a / b);
    let q = PI / (2.0 * h);
    let k1 = ratio((q * a).sinh() / (q * b).sinh());
    let e = 1.0 + (er - 1.0) / 2.0 * k1 / k;
    [30.0 * PI / e.sqrt() / k, e]
}

#[derive(Default, Clone, Debug)]
pub struct Section {
    /// mm.
    pub w: f64,
    pub len: f64,
    /// Ohm, across the arms at its end (a splitter's).
    pub r: f64,
}

/// S at one frequency: port 1 is the common one.
#[derive(Clone, Copy, Debug)]
pub struct S {
    pub s11: c64,
    pub s21: c64,
    pub s31: c64,
    pub s22: c64,
    pub s32: c64,
}

/// An inverter's slot in the ground, mm.
#[derive(Clone, Copy, Debug, Default)]
pub struct Slot {
    pub w: f64,
    /// Between the two lines that cross it, middle to middle.
    pub apart: f64,
    /// The slot past either line: width and length.
    pub end: [f64; 2],
}

/// Impedance and permittivity of a slot `w` wide in the ground of a
/// laminate, open to the air on both sides (Janaswamy and Schaubert's
/// formulas for a low permittivity), at `f` GHz.
pub fn slotline(er: f64, h: f64, w: f64, f: f64) -> [f64; 2] {
    let er = er.clamp(2.22, 3.8);
    let l0 = C0 / (f * 1e6);
    let (wh, ln) = (w / h, er.ln());
    let k = 1.045 - 0.365 * ln + 6.3 * wh * er.powf(0.945) / (238.64 + 100.0 * wh)
        - (0.148 - 8.81 * (er + 0.95) / (100.0 * er)) * (h / l0).ln();
    let z = 60.0
        + 3.69 * ((er - 2.22) * PI / 2.36).sin()
        + 133.5 * (10.0 * er).ln() * (w / l0).sqrt()
        + 2.81 * (1.0 - 0.011 * er * (4.48 + ln)) * wh * (100.0 * h / l0).ln()
        + 131.1 * (1.028 - ln) * (h / l0).sqrt()
        + 12.48 * (1.0 + 0.18 * ln) * wh / (er - 2.06 + 0.85 * wh * wh).sqrt();
    [z, 1.0 / (k * k)]
}

/// A designed splitter or balun.
#[derive(Clone, Debug)]
pub struct Made {
    pub ask: Ask,
    pub sections: Vec<Section>,
    /// Width of the ports' lines, mm.
    pub w0: f64,
    /// The balun's open end past the gap: width and length.
    pub open: [f64; 2],
    /// Its strips in the window: width, and the clearance beside them. Each
    /// is as long as the last section, which runs over the first.
    pub strip: [f64; 2],
    lines: Widths,
    /// The isolated balun's inverters; their lines' open ends are `open`.
    pub slot: Slot,
}

/// What a splitter's resistors take, as a share of the power into one arm,
/// the worst of the band.
#[derive(Clone, Debug, Default)]
pub struct Heat {
    /// Only one input working.
    pub one: Vec<f64>,
    /// Both, at opposite phase.
    pub opposite: Vec<f64>,
}

/// The copper: top strips, the window in the ground, vias, resistors (their gap
/// between pads, and ohm), the ports' places on the edge.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub frame: Rect,
    pub top: Vec<Rect>,
    /// Cleared in the ground, and the ground's strips across that.
    pub window: Option<Rect>,
    pub under: Vec<Rect>,
    /// Slots in the ground, along x: each a row of rectangles about one
    /// middle.
    pub slots: Vec<Vec<Rect>>,
    /// Where, and the hole, mm.
    pub vias: Vec<([f64; 2], f64)>,
    pub resistors: Vec<(Rect, f64)>,
    /// Where the line meets the edge, and whether that edge is a side
    /// (left) or an end (bottom, top).
    pub ports: Vec<(&'static str, [f64; 2], bool)>,
}

const E24: [f64; 24] = [
    1.0, 1.1, 1.2, 1.3, 1.5, 1.6, 1.8, 2.0, 2.2, 2.4, 2.7, 3.0, 3.3, 3.6, 3.9, 4.3, 4.7, 5.1, 5.6,
    6.2, 6.8, 7.5, 8.2, 9.1,
];

/// The nearest resistor there is.
pub fn e24(r: f64) -> f64 {
    let d = 10f64.powf(r.log10().floor());
    let near = |a: f64| (a / r).ln().abs();
    (E24.iter().map(|v| v * d).chain([10.0 * d]))
        .min_by(|a, b| near(*a).total_cmp(&near(*b)))
        .map_or(r, |v| (v * 1e6).round() / 1e6)
}

/// The isolated balun's inverter: lines' open ends (mm on 0.508 mm of
/// laminate; quarter waves); then between the lines, the slot's ends' width
/// and length, the lines' width (of the ports') and length.
const CELL_OPEN: [f64; 2] = [3.6, 0.55];
const CELL: [f64; 3] = [0.177, 0.5, 0.75];
/// How an inverter's circuit answers as its 3D solves do: the open ends'
/// length (times, and more by mm), impedance and inductance (nH); the slot
/// ends' length (mm more), impedance and permittivity (times); what goes off
/// (mS at mid band, and by what power of the frequency); the crossing's
/// turns; the slot between them (mm, impedance, permittivity); the lines
/// before and after (mm).
const FIT: [f64; 15] = [
    0.922, 0.487, 1.08, 0.118, -1.473, 1.59, 0.912, 0.7, 2.36, 0.941, 0.093, 0.895, 0.681, 0.806,
    1.186,
];

pub fn design(ask: &Ask) -> Result<Made, String> {
    ask.check()?;
    let sub = &ask.sub;
    let f0 = (ask.lo + ask.hi) / 2.0;
    let ch = &CHIPS[ask.chip];
    let apart = ask.kind.splits().then_some(ch.gap + ch.pad);
    let most = apart.map_or(8.0 * sub.h, |d| (0.9 * d).min(8.0 * sub.h));
    let bad = "The field solver has no answer for lines this narrow on this laminate.";
    let lines = Widths::new(sub, ask.least, most.max(1.5 * ask.least), apart).ok_or(bad)?;
    let w0 = sub.width(ask.z0).ok_or("No width makes the ports' line.")?;
    let n = ask.sections;
    let quarter = |e: f64| C0 / (4.0 * f0 * 1e6 * e.sqrt());
    let mut m = Made {
        ask: *ask,
        sections: Vec::new(),
        w0,
        open: [0.0; 2],
        strip: [5.0 * sub.h, 4.0 * sub.h],
        lines,
        slot: Slot::default(),
    };
    // Impedances in even steps from one end's to the other's.
    let step = |i: usize, from: f64, to: f64| from * (to / from).powf((i as f64 + 0.5) / n as f64);
    for i in 0..n {
        let to = if ask.kind.splits() {
            step(i, 2.0 * ask.z0, ask.z0)
        } else {
            step(i, ask.z0, 2.0 * ask.z0)
        };
        let w = m.lines.width(to);
        let e = m.lines.at(&m.lines.single, w).e;
        let r = 2.0 * ask.z0 * 2f64.powf(i as f64);
        m.sections.push(Section {
            w,
            len: quarter(e),
            r,
        });
    }
    if ask.kind == Kind::Marchand {
        let w = m.lines.width(0.7 * ask.z0);
        m.open = [w, 0.9 * quarter(m.lines.at(&m.lines.single, w).e)];
    }
    if ask.kind == Kind::Isolated {
        // Found by 3D solves for 2 to 6 GHz on 0.508 mm of 3.66; lengths go
        // with the wave, widths with the laminate.
        let wide = sub.h / 0.508;
        let e = m.lines.at(&m.lines.single, CELL_OPEN[0] * wide).e;
        let q = quarter(slotline(sub.er, sub.h, 0.2 * wide, f0)[1]);
        m.open = [CELL_OPEN[0] * wide, CELL_OPEN[1] * quarter(e)];
        m.slot = Slot {
            w: (0.2 * wide).max(ask.least),
            apart: CELL[0] * q,
            end: [CELL[1] * wide, CELL[2] * q],
        };
    }
    if ask.kind == Kind::Isolated {
        // Its splitter on its own first, then all of it together.
        let own = design(&Ask {
            kind: Kind::Wilkinson,
            ..*ask
        })?;
        m.sections = own.sections;
    }
    m.tune(false);
    if ask.kind.isolates() {
        for s in &mut m.sections {
            s.r = e24(s.r);
        }
        m.tune(true);
    }
    m.round();
    Ok(m)
}

impl Made {
    fn free(&self, fixed: bool) -> Vec<f64> {
        let mut x: Vec<f64> = Vec::new();
        for s in &self.sections {
            x.extend([s.w.ln(), s.len.ln()]);
            if self.ask.kind.splits() && !fixed {
                x.push(s.r.ln());
            }
        }
        if self.ask.kind.balun() {
            x.extend(self.open.map(f64::ln));
        }
        if self.ask.kind == Kind::Isolated {
            let s = &self.slot;
            x.extend([s.apart, s.end[1]].map(f64::ln));
        }
        x
    }

    fn put(&mut self, x: &[f64], fixed: bool) {
        let mut v = x.iter().map(|v| v.exp());
        let mut next = || v.next().unwrap_or(1.0);
        let (lo, hi) = (self.lines.w[0], self.lines.w[self.lines.w.len() - 1]);
        let kind = self.ask.kind;
        for s in &mut self.sections {
            s.w = next().clamp(lo, hi);
            s.len = next();
            if kind.splits() && !fixed {
                s.r = next();
            }
        }
        if kind == Kind::Isolated {
            let h = self.ask.sub.h;
            self.open = [next().clamp(h, 8.0 * h), next()];
            let s = &mut self.slot;
            // (Room between a line and the other's open end.)
            s.apart = next().max(self.w0 + 3.0 * h);
            s.end[1] = next();
        }
        if kind == Kind::Marchand {
            // Not wider than the strip under it keeps the field, nor past
            // that strip's end.
            let most = self.strip[0] / 2.0;
            let last = self.sections.last_mut();
            let over = last.map_or(0.0, |s| {
                s.w = s.w.min(most);
                s.len
            });
            self.open = [next().clamp(lo, hi.min(most)), next().min(over - 0.3)];
        }
    }

    /// How far it is from good, dB: the worst of what should be small.
    fn miss(&self, f: &[f64]) -> f64 {
        let db = |v: c64| 20.0 * size(v).max(1e-6).log10();
        let mut worst = f64::MIN;
        let mut sum = 0.0;
        for f in f {
            let s = self.s(*f);
            let v = match self.ask.kind {
                Kind::Marchand => db(s.s11),
                _ => db(s.s11).max(db(s.s22)).max(db(s.s32)),
            };
            // (An inverter sends some off: less of that, too.)
            let lost = if self.ask.kind == Kind::Isolated {
                -3.0 * (10.0 * (2.0 * size(s.s21).powi(2)).log10())
            } else {
                0.0
            };
            worst = worst.max(v + lost);
            sum += v / 400.0;
        }
        // A light price on length.
        let long: f64 = self.sections.iter().map(|s| s.len).sum();
        worst + sum + 0.02 * long
    }

    /// Sizes put right by a 3D solve of them (or a measurement): what the
    /// sizes act as (a line's end or corner makes it longer) is found first;
    /// what the design's own lines still miss then is added to their answer,
    /// and the sizes are tuned again with both, each by `most` (a share) at
    /// most.
    pub fn corrected(&self, found: &[(f64, S)], most: f64) -> Made {
        let from = self.free(true);
        let a = &self.ask;
        let feed = self.lines.at(&self.lines.single, self.w0);
        let out = if a.kind == Kind::Isolated {
            self.leaving()
        } else {
            a.feed
        };
        let seen: Vec<(f64, [c64; 3])> = (found.iter())
            .filter(|(f, _)| (0.98 * a.lo..=1.02 * a.hi).contains(f))
            .map(|(f, s)| {
                // Without the lines from the ports.
                let back = |l: f64| {
                    let q = 4.0 * PI * f * 1e9 * feed.e.sqrt() / C0 * l * MM;
                    c(q.cos(), q.sin())
                };
                let (one, two) = (back(a.feed), back(out));
                (*f, [s.s11 * one, s.s22 * two, s.s32 * two])
            })
            .collect();
        let at = |x: &[f64]| {
            let mut m = self.clone();
            m.put(x, true);
            m
        };
        let miss = |m: &Made, f: f64, v: &[c64; 3]| {
            let s = m.s(f);
            [v[0] - s.s11, v[1] - s.s22, v[2] - s.s32]
        };
        let fit = |x: &[f64]| {
            let m = at(x);
            let all = seen.iter().map(|(f, v)| {
                let d = miss(&m, *f, v).map(|d| size(d).powi(2));
                d[0] + 0.3 * (d[1] + d[2])
            });
            let far = x.iter().zip(&from).map(|(a, b)| (a - b).powi(2));
            all.sum::<f64>() / seen.len().max(1) as f64 + 0.02 * far.sum::<f64>()
        };
        let mut acts = from.clone();
        // (Not an isolated balun's: its lines are as long as they act, and
        // what the whole adds to them stayed as it was in the next 3D, S
        // within 1 dB of the answer so found; found as other lengths it
        // promised 2 dB less than could be had.)
        if a.kind != Kind::Isolated {
            for step in [0.1, -0.06, 0.03] {
                acts = simplex(&fit, acts, step, 1200);
            }
        }
        let off: Vec<f64> = acts.iter().zip(&from).map(|(a, b)| a - b).collect();
        let m = at(&acts);
        if std::env::var_os("TRACE_DIV").is_some() {
            eprintln!("acts as {}", m.keys());
            for (f, v) in seen.iter().step_by(3) {
                let (o, d) = (miss(self, *f, v), miss(&m, *f, v));
                let r = |d: [c64; 3]| d.map(|d| format!("{:.2}", size(d))).join(" ");
                eprintln!("  {f:.2} off by {} then {}", r(o), r(d));
            }
        }
        let more: Vec<(f64, [c64; 3])> =
            (seen.iter()).map(|(f, v)| (*f, miss(&m, *f, v))).collect();
        let db = |v: c64| 20.0 * size(v).max(0.01).log10();
        // The resistors again too where two outputs are to be matched and
        // apart: an isolated balun with its first ones stayed at -14.6 dB,
        // with new ones it reaches -17 dB and 21 dB between its outputs.
        let parts = a.kind == Kind::Isolated;
        let from = self.free(!parts);
        let held: Vec<bool> = (0..from.len())
            .map(|i| parts && i < 3 * self.sections.len() && i % 3 == 2)
            .collect();
        let mut o = off.iter();
        let off: Vec<f64> = (held.iter())
            .map(|r| if *r { 0.0 } else { *o.next().unwrap_or(&0.0) })
            .collect();
        let cost = |x: &[f64]| {
            let x1: Vec<f64> = x.iter().zip(&off).map(|(x, o)| x + o).collect();
            let mut m = self.clone();
            m.put(&x1, !parts);
            let (mut worst, mut sum) = (f64::MIN, 0.0);
            for (f, d) in &more {
                let s = m.s(*f);
                let mut v = db(s.s11 + d[0]);
                if a.kind.isolates() {
                    let apart = db(s.s32 + d[2]) + if parts { 4.0 } else { 0.0 };
                    v = v.max(db(s.s22 + d[1])).max(apart);
                }
                worst = worst.max(v);
                sum += v / 10.0 / more.len() as f64;
            }
            let far = (x.iter().zip(&from).zip(&held))
                .map(|((a, b), r)| ((a - b).abs() - if *r { 0.9 } else { most }).max(0.0));
            worst + sum + 300.0 * far.sum::<f64>()
        };
        let mut best = (cost(&from), from.clone());
        for start in 0..if parts { 14 } else { 6 } {
            let mut x = from.clone();
            for (i, v) in x.iter_mut().enumerate() {
                let u = (f64::from(start) * 0.618_034 * (i as f64 + 1.0)).fract();
                let wide = if held[i] { 0.9 } else { most };
                *v += if start == 0 { 0.0 } else { wide * (u - 0.5) };
            }
            for step in [0.6, -0.4, 0.2, -0.1] {
                x = simplex(&cost, x, step * most, 1200);
            }
            let k = cost(&x);
            if k < best.0 {
                best = (k, x);
            }
        }
        let mut m = self.clone();
        m.put(&best.1, !parts);
        if parts {
            m.sections.iter_mut().for_each(|s| s.r = e24(s.r));
        }
        m.round();
        m
    }

    /// The worst reflection in the band of S found elsewhere, dB (a
    /// splitter's isolation too).
    pub fn poorest(&self, of: &[(f64, S)]) -> f64 {
        let a = &self.ask;
        (of.iter().filter(|(f, _)| (a.lo..=a.hi).contains(f)))
            .map(|(_, s)| {
                let v = size(s.s11);
                let both = size(s.s22).max(size(s.s32));
                let v = if a.kind.isolates() { v.max(both) } else { v };
                20.0 * v.max(1e-6).log10()
            })
            .fold(f64::MIN, f64::max)
    }

    /// To a hundredth, as it will be made.
    fn round(&mut self) {
        let to = |v: &mut f64| *v = (*v * 100.0).round() / 100.0;
        for s in &mut self.sections {
            to(&mut s.w);
            to(&mut s.len);
        }
        let s = &mut self.slot;
        for v in [&mut s.w, &mut s.apart] {
            to(v);
        }
        s.end.iter_mut().for_each(to);
        (self.open.iter_mut().chain(&mut self.strip)).for_each(to);
        to(&mut self.w0);
    }

    fn tune(&mut self, fixed: bool) {
        let a = self.ask;
        let f: Vec<f64> = (0..=24)
            .map(|i| a.lo + (a.hi - a.lo) * f64::from(i) / 24.0)
            .collect();
        let cost = |x: &[f64]| {
            let mut m = self.clone();
            m.put(x, fixed);
            m.miss(&f)
        };
        // From several starts: one alone can end in a dip of its own.
        let from = self.free(fixed);
        let ends: Vec<Vec<f64>> = std::thread::scope(|t| {
            let jobs: Vec<_> = (0..8u32)
                .map(|k| {
                    let (from, cost) = (&from, &cost);
                    t.spawn(move || {
                        let mut x = from.clone();
                        for (i, v) in x.iter_mut().enumerate() {
                            // Spread evenly, the same every time.
                            let u = (f64::from(k) * 0.618_034 * (i as f64 + 1.0)).fract();
                            *v += if k == 0 { 0.0 } else { 0.6 * (u - 0.5) };
                        }
                        for step in [0.15, -0.1, 0.05, -0.02] {
                            x = simplex(cost, x, step, 900);
                        }
                        x
                    })
                })
                .collect();
            jobs.into_iter().filter_map(|j| j.join().ok()).collect()
        });
        let best = (ends.into_iter()).min_by(|a, b| cost(a).total_cmp(&cost(b)));
        self.put(&best.unwrap_or(from), fixed);
    }

    /// The splitter's two halves at `f` GHz: with both arms alike, from the
    /// common port to an arm's.
    fn alike(&self, f: f64) -> M {
        let (l, r) = (&self.lines, self.ask.sub.rough);
        let ch = &CHIPS[self.ask.chip];
        let bar = l.at(&l.single, self.sections[0].w);
        let mut m = bar.line((ch.gap + ch.pad) / 2.0, f, r);
        for s in &self.sections {
            m = mul(m, l.at(&l.even, s.w).line(s.len, f, r));
            m = mul(m, l.at(&l.even, ch.pad).line(ch.wide, f, r));
        }
        match self.inverter(f) {
            Some(i) => mul(m, i),
            None => m,
        }
    }

    /// An isolated balun's inverter from the resistors' pads on, the line's
    /// turning over aside.
    fn inverter(&self, f: f64) -> Option<M> {
        if self.ask.kind != Kind::Isolated {
            return None;
        }
        // The circuit's numbers are fitted to four 3D solves of an inverter
        // by itself (order 2, S within 0.033 rms, 2 to 6 GHz); lengths that
        // ends and crossings add go with the laminate.
        let (one, zero) = (c(1.0, 0.0), c(0.0, 0.0));
        let (l, u, s) = (&self.lines, &self.ask.sub, &self.slot);
        let (h, w) = (u.h / 0.508, 2.0 * PI * f);
        let line = |w: f64, len: f64| l.at(&l.single, w).line(len, f, u.rough);
        // (The fit's slots are the same at every frequency.)
        let f0 = (self.ask.lo + self.ask.hi) / 2.0;
        let slot = |w: f64, len: f64, z: f64, e: f64| {
            let [sz, se] = slotline(u.er, u.h, w, f0);
            Way {
                z: z * sz,
                e: (e * se).max(1.05),
                tan: u.tand / 2.0,
                r: 0.0,
            }
            .line(len, f, 0.0)
        };
        let q = line(self.open[0], FIT[0] * (self.open[1] + FIT[1] * h));
        let open = [
            one,
            q[0] / q[2] * FIT[2] + c(0.0, FIT[3] * h * w),
            zero,
            one,
        ];
        let q = slot(
            s.end[0],
            (s.end[1] + self.w0 / 2.0 + FIT[4] * h).max(0.1),
            FIT[5],
            FIT[6],
        );
        // What the slot sends off to both sides.
        let off = c(1e-3 * FIT[7] * (f / f0).powf(FIT[8]), 0.0);
        let end = [one, zero, q[3] / q[1] + off, one];
        let n = c(FIT[9], 0.0);
        let turn = |n: c64| [n, zero, zero, one / n];
        let way = slot(s.w, s.apart + FIT[10] * h, FIT[11], FIT[12]);
        let mut m = line(self.w0, self.reach() + FIT[13] * h);
        for p in [open, turn(n), end, way, end, turn(one / n), open] {
            m = mul(m, p);
        }
        m = mul(m, line(self.w0, FIT[14] * h));
        Some(m)
    }

    /// Half a resistor of `r` ohm with the inductance of its own length.
    fn half(&self, r: f64, f: f64) -> c64 {
        let ch = &CHIPS[self.ask.chip];
        let w = self.lines.at(&self.lines.single, ch.wide);
        let l = w.z * w.e.sqrt() / C0 * ch.gap / 2.0 * MM;
        c(1.0, 0.0) / c(r / 2.0, 2.0 * PI * f * 1e9 * l)
    }

    /// With the arms opposite, seen from an arm's port: V and I there, and
    /// the power in each half resistor for that.
    fn opposite(&self, f: f64) -> (c64, c64, Vec<f64>) {
        let (l, rough) = (&self.lines, self.ask.sub.rough);
        let ch = &CHIPS[self.ask.chip];
        let (mut v, mut i) = (c(0.0, 0.0), c(1.0, 0.0));
        let go = |m: M, v: &mut c64, i: &mut c64| {
            (*v, *i) = (m[0] * *v + m[1] * *i, m[2] * *v + m[3] * *i);
        };
        let bar = l.at(&l.single, self.sections[0].w);
        go(bar.line((ch.gap + ch.pad) / 2.0, f, rough), &mut v, &mut i);
        let mut heat = Vec::new();
        for s in &self.sections {
            go(l.at(&l.odd, s.w).line(s.len, f, rough), &mut v, &mut i);
            let pad = l.at(&l.odd, ch.pad).line(ch.wide / 2.0, f, rough);
            go(pad, &mut v, &mut i);
            let y = self.half(s.r, f);
            let through = v * y;
            i += through;
            heat.push(size(through).powi(2) * s.r / 2.0 / 2.0);
            go(pad, &mut v, &mut i);
        }
        if let Some(m) = self.inverter(f) {
            go(m, &mut v, &mut i);
        }
        (v, i, heat)
    }

    /// S at `f` GHz from the design's own lines.
    pub fn s(&self, f: f64) -> S {
        let one = c(1.0, 0.0);
        // Reflection at either end and what goes through, between `a` and
        // `b` ohm.
        let through = |m: M, a: f64, b: f64| {
            let d = m[0] * b + m[1] + m[2] * (a * b) + m[3] * a;
            [
                (m[0] * b + m[1] - m[2] * (a * b) - m[3] * a) / d,
                (m[3] * a + m[1] - m[2] * (a * b) - m[0] * b) / d,
                c(2.0 * (a * b).sqrt(), 0.0) / d,
            ]
        };
        let z0 = self.ask.z0;
        let half = c(0.5f64.sqrt(), 0.0);
        if self.ask.kind.splits() {
            let [s11, e, t] = through(self.alike(f), 2.0 * z0, z0);
            let (v, i, _) = self.opposite(f);
            let z = v / i;
            let o = (z - c(z0, 0.0)) / (z + c(z0, 0.0));
            let h = c(0.5, 0.0);
            let turned = c(if self.ask.kind.balun() { -1.0 } else { 1.0 }, 0.0);
            return S {
                s11,
                s21: t * half,
                s31: t * half * turned,
                s22: (e + o) * h,
                s32: (e - o) * h * turned,
            };
        }
        let (l, rough) = (&self.lines, self.ask.sub.rough);
        let zero = c(0.0, 0.0);
        let mut m = [one, zero, zero, one];
        for s in &self.sections {
            m = mul(m, l.at(&l.single, s.w).line(s.len, f, rough));
        }
        // The open end past the gap is in series with it.
        let q = l.at(&l.single, self.open[0]).line(self.open[1], f, rough);
        m = mul(m, [one, q[0] / q[2], zero, one]);
        // Each output has its strip to the window's edge beside it, a short
        // at its end, and leaves over the window, without a ground there.
        let sub = &self.ask.sub;
        let [z, e] = coplanar(sub.er, sub.h, self.strip[0], self.strip[1]);
        let strip = Way {
            z,
            e,
            tan: sub.tand / 2.0,
            r: 0.0,
        };
        let q = strip.line(self.sections[self.sections.len() - 1].len, f, rough);
        let y = q[3] / q[1];
        let bare = Way {
            z: 60.0 / (0.5 + sub.er / 2.0).sqrt() * (8.0 * self.strip[1] / self.w0).max(3.0).ln(),
            e: 0.5 + sub.er / 2.0,
            tan: sub.tand / 2.0,
            r: 0.0,
        };
        let out = bare.line(self.crossing(), f, rough);
        // Both in series: twice the impedance.
        let two = c(2.0, 0.0);
        m = mul(m, [one, zero, y / two, one]);
        m = mul(m, [out[0], out[1] * two, out[2] / two, out[3]]);
        let zi = (out[3] + out[1] * y) / (out[2] + out[0] * y);
        // The two outputs, in series across the gap.
        let [s11, d, t] = through(m, z0, 2.0 * z0);
        // Both alike, an output sees only its own strip.
        let k = (zi - c(z0, 0.0)) / (zi + c(z0, 0.0));
        let h = c(0.5, 0.0);
        S {
            s11,
            s21: t * half,
            s31: t * c(-half.re, 0.0),
            s22: (k + d) * h,
            s32: (k - d) * h,
        }
    }

    /// Half the way between the balun's outputs, mm.
    fn apart(&self) -> f64 {
        (GAP / 2.0 + (self.w0 / 2.0).max(PAD / 2.0)).max(OUT / 2.0)
    }

    /// From the resistors' pads to an isolated balun's slot, mm: room for
    /// the output line's open end between them.
    fn reach(&self) -> f64 {
        self.open[1] + PAST + 3.0
    }

    /// How far its lines' open ends are off the lines' middles, mm, away from
    /// each other: flush with the line on the inside, so that lines and ends
    /// are as far apart in the one arm as in the other. In one the two ends
    /// lie side by side, in the other an end beside a line: with both in the
    /// middle the phase between the outputs went from +4 to -2 degrees over
    /// the band, so less than one.
    fn aside(&self) -> f64 {
        ((self.open[0] - self.w0) / 2.0).max(0.0)
    }

    /// Its slots reach this far past the lines' middles, mm.
    fn beyond(&self) -> f64 {
        self.w0 / 2.0 + self.slot.end[1]
    }

    /// The ports' line after an inverter, mm.
    fn leaving(&self) -> f64 {
        TURN + self.beyond() + 4.0
    }

    /// From the balun's via to the window's edge, mm.
    fn crossing(&self) -> f64 {
        self.strip[0] / 2.0 + self.strip[1] - self.via()
    }

    /// How far from the axis its vias are, mm: clear of the line on top.
    fn via(&self) -> f64 {
        let w = self.sections.last().map_or(0.0, |s| s.w).max(self.open[0]);
        (w / 2.0 + 0.3 + self.w0.max(0.7) / 2.0).max(self.strip[0] / 2.0 - PAD / 2.0)
    }

    /// The worst power in each resistor.
    pub fn heat(&self) -> Heat {
        if !self.ask.kind.splits() {
            return Heat::default();
        }
        let (a, n) = (self.ask, self.sections.len());
        let mut opposite = vec![0f64; n];
        for k in 0..=40 {
            let f = a.lo + (a.hi - a.lo) * f64::from(k) / 40.0;
            let (v, i, heat) = self.opposite(f);
            let wave = size((v + i * a.z0) * c(0.5, 0.0)).powi(2) / (2.0 * a.z0);
            for (o, h) in opposite.iter_mut().zip(heat) {
                *o = o.max(2.0 * h / wave);
            }
        }
        // One arm alone is half alike, half opposite: a quarter of the
        // power in each half.
        let one = opposite.iter().map(|v| v / 4.0).collect();
        Heat { one, opposite }
    }

    /// Worst return loss, isolation and most loss over the band, dB
    /// (the balun: return loss and loss).
    pub fn worst(&self) -> [f64; 4] {
        let a = self.ask;
        let db = |v: c64| 20.0 * size(v).max(1e-6).log10();
        let mut w = [f64::MIN, f64::MIN, f64::MIN, f64::MIN];
        for k in 0..=100 {
            let s = self.s(a.lo + (a.hi - a.lo) * f64::from(k) / 100.0);
            for (w, v) in w.iter_mut().zip([
                db(s.s11),
                db(s.s22),
                db(s.s32),
                -(db(s.s21) + 10.0 * 2f64.log10()),
            ]) {
                *w = w.max(v);
            }
        }
        w
    }

    pub fn sizes(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = Vec::new();
        let mut put = |k: &str, t: String| v.push((k.into(), t));
        let f = self.plan().frame;
        put(
            "Board",
            format!("{:.1} x {:.1} mm", f[2] - f[0], f[3] - f[1]),
        );
        put("Ports' lines", format!("{:.2} mm wide", self.w0));
        let ch = &CHIPS[self.ask.chip];
        for (i, s) in self.sections.iter().enumerate() {
            put(
                &format!("Section {}", i + 1),
                format!("{:.2} mm wide, {:.2} mm long", s.w, s.len),
            );
        }
        if self.ask.kind == Kind::Marchand {
            put(
                "Open end past the gap",
                format!("{:.2} x {:.2} mm", self.open[0], self.open[1]),
            );
            let [w, s] = self.strip;
            let l = self.sections.last().map_or(0.0, |s| s.len);
            put(
                "Window in the ground",
                format!("{:.2} x {:.2} mm", 2.0 * l, w + 2.0 * s),
            );
            put(
                "Two strips in it",
                format!("{w:.2} mm wide, {GAP:.2} mm between their ends"),
            );
            return v;
        }
        if self.ask.kind == Kind::Isolated {
            let s = &self.slot;
            put(
                "Slots in the ground",
                format!("{:.2} mm wide, lines {:.2} mm apart", s.w, s.apart),
            );
            put(
                "Slots' ends",
                format!("{:.2} mm wide, {:.2} mm long", s.end[0], s.end[1]),
            );
            put(
                "Lines' open ends",
                format!("{:.2} mm wide, {:.2} mm long", self.open[0], self.open[1]),
            );
        }
        put(
            "Arms, middle to middle",
            format!("{:.2} mm", ch.gap + ch.pad),
        );
        let (h, p) = (self.heat(), self.ask.watts);
        for (i, s) in self.sections.iter().enumerate() {
            put(
                &format!("R{} ({})", i + 1, ch.name),
                format!(
                    "{} ohm; {:.2} W with one input off, {:.2} W at opposite phase",
                    s.r,
                    h.one[i] * p,
                    h.opposite[i] * p
                ),
            );
        }
        v
    }

    /// The sizes as the command line takes them.
    pub fn keys(&self) -> String {
        let mut o = String::new();
        for (i, s) in self.sections.iter().enumerate() {
            let i = i + 1;
            o += &format!("w{i}={:.2} l{i}={:.2} ", s.w, s.len);
            if self.ask.kind.splits() {
                o += &format!("r{i}={} ", s.r);
            }
        }
        if self.ask.kind.balun() {
            o += &format!("open={:.2},{:.2} ", self.open[0], self.open[1]);
        }
        if self.ask.kind == Kind::Marchand {
            o += &format!("strip={:.2},{:.2} ", self.strip[0], self.strip[1]);
        }
        if self.ask.kind == Kind::Isolated {
            let s = &self.slot;
            o += &format!(
                "slot={:.2},{:.2},{:.2},{:.2} ",
                s.w, s.apart, s.end[0], s.end[1]
            );
        }
        o.trim_end().into()
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut v = Vec::new();
        let a = &self.ask;
        let w = self.worst();
        if w[0] > -15.0 {
            v.push(format!(
                "S11 reaches only {:.1} dB in the band: more sections, or a narrower band.",
                w[0]
            ));
        }
        if a.kind == Kind::Isolated && w[2] > -15.0 {
            v.push(format!(
                "Isolation of only {:.1} dB in the band: more sections, or a narrower band.",
                -w[2]
            ));
        }
        if a.kind.balun() {
            v.push(
                "Nothing metal close under the openings in the ground: no plane, no box floor within 8 mm.".into(),
            );
        }
        if a.kind.splits() {
            let most = self.heat().one.iter().fold(0f64, |m, v| m.max(*v)) * a.watts;
            if most > 0.1 {
                v.push(format!(
                    "One input off puts {most:.2} W in one {} resistor: check its rating with the heat it can get rid of on this board.",
                    CHIPS[a.chip].name
                ));
            }
        }
        v
    }

    pub fn plan(&self) -> Plan {
        let a = &self.ask;
        let mut p = Plan::default();
        let n = self.sections.len();
        if a.kind.splits() {
            let ch = &CHIPS[a.chip];
            let d = (ch.gap + ch.pad) / 2.0;
            let first = self.sections[0].w;
            let h = self.w0 / 2.0;
            p.top.push([-first - a.feed, -h, -first, h]);
            p.top.push([-first, -d - first / 2.0, 0.0, d + first / 2.0]);
            let mut x = 0.0;
            for s in &self.sections {
                let e = x + s.len;
                for y in [d, -d] {
                    p.top.push([x, y - s.w / 2.0, e, y + s.w / 2.0]);
                    p.top
                        .push([e, y - ch.pad / 2.0, e + ch.wide, y + ch.pad / 2.0]);
                }
                let g = ch.gap / 2.0;
                p.resistors.push(([e, -g, e + ch.wide, g], s.r));
                x = e + ch.wide;
            }
            let mid = x - ch.wide / 2.0;
            if a.kind == Kind::Isolated {
                // Flush with the last resistor's pad.
                self.inverters(&mut p, x - ch.wide + self.w0 / 2.0, d + ch.pad / 2.0);
                p.frame[0] = -first - a.feed;
                p.ports.insert(0, ("P1", [p.frame[0], 0.0], true));
                return p;
            }
            let out = d + ch.pad / 2.0 + a.feed;
            p.top.push([mid - h, d + ch.pad / 2.0, mid + h, out]);
            p.top.push([mid - h, -out, mid + h, -d - ch.pad / 2.0]);
            p.frame = [-first - a.feed, -out, x.max(mid + h) + 4.0, out];
            p.ports = vec![
                ("P1", [p.frame[0], 0.0], true),
                ("P2", [mid, out], false),
                ("P3", [mid, -out], false),
            ];
            return p;
        }
        // Along x: the window in the middle, the input from the left.
        let (h, l) = (self.w0 / 2.0, self.sections[n - 1].len);
        let mut x = 0.0;
        for s in self.sections.iter().rev() {
            p.top.push([x - s.len, -s.w / 2.0, x, s.w / 2.0]);
            x -= s.len;
        }
        let left = x - a.feed;
        p.top.push([left, -h, x, h]);
        let [ow, ol] = self.open;
        p.top.push([0.0, -ow / 2.0, ol, ow / 2.0]);
        let (g, via) = (GAP / 2.0, self.via());
        let (a1, b1) = (self.strip[0] / 2.0, self.strip[0] / 2.0 + self.strip[1]);
        let edge = b1 + a.feed;
        // The strips reach out under the vias. Both outputs leave on the one
        // side: on opposite sides their return currents would have to cross
        // the window, which is a quarter wave deep.
        let (tab, wide) = (via + PAD / 2.0, h.max(PAD / 2.0));
        let mid = self.apart();
        for x in [-mid, mid] {
            p.top
                .push([x - wide, via - PAD / 2.0, x + wide, via + PAD / 2.0]);
            p.top.push([x - h, via, x + h, edge]);
            p.vias.push(([x, via], HOLE));
        }
        p.window = Some([-l, -b1, l, b1]);
        p.under = vec![
            [-l, -a1, -g, a1],
            [g, -a1, l, a1],
            [-mid - wide, 0.0, -mid + wide, tab],
            [mid - wide, 0.0, mid + wide, tab],
        ];
        p.frame = [left, -b1 - 4.0, (l + 4.0).max(mid + 4.0), edge];
        p.ports = vec![
            ("P1", [left, 0.0], true),
            ("P2", [-mid, edge], false),
            ("P3", [mid, edge], false),
        ];
        p
    }

    /// The two inverters after a splitter whose arms leave it at `x`, `y`
    /// from its middle: a slot along x, the arm across it, the output across
    /// it further on. Both outputs turn towards the far edge on the same side
    /// of their slot, so the one leaves it as the arm came and the other back.
    fn inverters(&self, p: &mut Plan, x: f64, y: f64) {
        let (s, h, aside) = (&self.slot, self.w0 / 2.0, self.aside());
        let half = s.w / 2.0;
        let at = y + self.reach();
        let out = x + s.apart;
        let far = out + self.beyond() + 4.0;
        let past = half + PAST;
        // A strip across the slot at `v`, middle `u`, from `a` to `b` on the
        // side `k` of it.
        let up = |u: f64, w: f64, v: f64, k: f64, a: f64, b: f64| {
            let (a, b) = (v + k * a, v + k * b);
            [u - w, a.min(b), u + w, a.max(b)]
        };
        for k in [1.0, -1.0] {
            let v = k * at;
            p.top.push(up(x, h, v, k, -self.reach(), past));
            p.top.push(up(
                x - aside,
                self.open[0] / 2.0,
                v,
                k,
                past,
                past + self.open[1],
            ));
            // (Both upwards.)
            p.top.push(up(out, h, v, 1.0, -past, TURN + h));
            p.top.push(up(
                out + aside,
                self.open[0] / 2.0,
                v,
                -1.0,
                past,
                past + self.open[1],
            ));
            p.top.push([out, v + TURN - h, far, v + TURN + h]);
            let (a, b) = (x - h, out + h);
            let e = s.end[0] / 2.0;
            p.slots.push(vec![
                [a - s.end[1], v - e, a, v + e],
                [a, v - half, b, v + half],
                [b, v - e, b + s.end[1], v + e],
            ]);
            p.ports
                .push((if k > 0.0 { "P2" } else { "P3" }, [far, v + TURN], true));
        }
        let top = at + (past + self.open[1]).max(TURN + h) + 4.0;
        p.frame = [0.0, -top, far, top];
    }

    /// For the 3D solver: ports 1 to 3, then a port for every resistor. Its
    /// vias are ribbons twice as wide, which carry a field as they do and
    /// take far fewer cells.
    pub fn model(&self) -> crate::fem3d::Model {
        self.ribbons(self.real())
    }

    fn ribbons(&self, mut m: crate::fem3d::Model) -> crate::fem3d::Model {
        use crate::fem3d::{Fill, Shape};
        for s in std::mem::take(&mut m.solids) {
            match (&s.shape, &s.fill) {
                (Shape::Cyl { c, r, lo, hi, .. }, Fill::Pec { net }) => {
                    let (a, b) = (c[0] - 2.0 * r, c[0] + 2.0 * r);
                    let mut q = crate::antenna::sheet(0.0, &[], *net);
                    (q.axis, q.at) = (1, c[1]);
                    q.poly = vec![[a, *lo], [b, *lo], [b, *hi], [a, *hi]];
                    m.sheets.push(q);
                }
                _ => m.solids.push(s),
            }
        }
        m
    }

    /// `model` as it is made, its vias round.
    pub fn real(&self) -> crate::fem3d::Model {
        self.solid(&self.plan())
    }

    fn solid(&self, p: &Plan) -> crate::fem3d::Model {
        use crate::antenna::{dbox, sheet};
        use crate::fem3d::{Copper, Fill, Lumped, Model, Shape, Solid, Wall};
        let s = &self.ask.sub;
        let quad = |r: &Rect| [[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]];
        // A ground with a window is a conductor like any other to the mesh,
        // which looks closely at the edges of those that have a number. Cut
        // along the openings' middles, so no part has a hole.
        let air = 4.0 * s.h.max(1.0);
        let f = p.frame;
        let mut sheets = Vec::new();
        if p.whole() {
            sheets.push(sheet(0.0, &quad(&f), 0));
        } else {
            let mut cut: Vec<f64> = p.window.iter().map(|_| 0.0).collect();
            cut.extend(p.slots.iter().map(|s| (s[0][1] + s[0][3]) / 2.0));
            cut.extend([f[1], f[3]]);
            cut.sort_by(f64::total_cmp);
            for y in cut.windows(2) {
                let rings = p
                    .ground([f[0], y[0], f[2], y[1]])
                    .into_iter()
                    .filter_map(|s| s.into_iter().next());
                sheets.extend(rings.map(|q| sheet(0.0, &q, GROUND)));
            }
        }
        // One outline for all that hangs together: a coarse mesh can leave
        // a seam between two rectangles open.
        let nets = islands(&p.top);
        for k in 0..=nets.iter().copied().max().unwrap_or(0) {
            for ring in outlines(&p.top, &nets, k) {
                sheets.push(sheet(s.h, &ring, k + 1));
            }
        }
        let v = self.w0 / 2.0;
        let mut lumped: Vec<Lumped> = (p.ports.iter())
            .map(|(name, at, side)| {
                let (across, along) = if *side {
                    (at[1], at[0])
                } else {
                    (at[0], at[1])
                };
                Lumped {
                    film: false,
                    name: (*name).into(),
                    axis: usize::from(!side),
                    z: along * MM,
                    lo: [(across - v) * MM, 0.0],
                    hi: [(across + v) * MM, s.h * MM],
                    dir: 1,
                    r: self.ask.z0,
                }
            })
            .collect();
        lumped.extend(
            (p.resistors.iter().enumerate()).map(|(i, (r, ohm))| Lumped {
                film: true,
                name: format!("R{}", i + 1),
                axis: 2,
                z: s.h * MM,
                lo: [r[0] * MM, r[1] * MM],
                hi: [r[2] * MM, r[3] * MM],
                dir: 1,
                r: *ohm,
            }),
        );
        let high = (10.0 * s.h).max(8.0);
        let open = !p.whole();
        let below = if open { -high } else { 0.0 };
        let side = Wall::Radiation;
        let floor = if open { side } else { Wall::Pec };
        let mut solids = vec![dbox([f[0], f[1], 0.0], [f[2], f[3], s.h], s.er, s.tand)];
        solids.extend((p.vias.iter()).map(|(at, d)| Solid {
            shape: Shape::Cyl {
                axis: 2,
                c: at.map(|v| v * MM),
                r: d / 2.0 * MM,
                lo: 0.0,
                hi: s.h * MM,
            },
            fill: Fill::Pec { net: GROUND },
        }));
        Model {
            spec_ghz: None,
            lo: [(f[0] - air) * MM, (f[1] - air) * MM, below * MM],
            hi: [(f[2] + air) * MM, (f[3] + air) * MM, (s.h + high) * MM],
            walls: [side, side, side, side, floor, side],
            er: 1.0,
            solids,
            sheets,
            ports: Vec::new(),
            copper: Some(Copper {
                rough_um: s.rough,
                sigma: crate::filter_line::COPPER,
                walls: [false, false, false, false, !open, false],
            }),
            lumped,
        }
    }

    /// Fewest unknowns whose start mesh has every edge of the copper in it:
    /// with less, lines come out narrower than they are.
    pub fn enough(&self) -> usize {
        // (As `every_edge` counts them; `layered` has a coarsest of its own.)
        let (of, per) = match self.ask.kind {
            Kind::Isolated => (1, 1.3),
            _ => (50_000_000, 6.4 / 0.85),
        };
        (self.start(of).tets.len() as f64 * per / 1e4).ceil() as usize * 10_000
    }

    /// The start of a 3D check. A balun's copper on both faces with a slot
    /// under its lines: in layers, where cells along every edge alone do
    /// not settle below a million unknowns.
    fn start(&self, unknowns: usize) -> crate::fem3d::Mesh {
        let a = &self.ask;
        let (m, f) = (self.model(), a.lo + 0.8 * (a.hi - a.lo));
        let flat = if a.kind == Kind::Isolated {
            m.layered(a.hi, unknowns)
        } else {
            None
        };
        flat.unwrap_or_else(|| m.every_edge(f, unknowns))
    }

    /// The elements' order that suits it: an isolated balun's board is too
    /// big for the second (11 million unknowns to begin with), so it has
    /// the first and refines from there, as HFSS does.
    pub fn order(&self) -> usize {
        match self.ask.kind {
            Kind::Isolated => 1,
            _ => 2,
        }
    }

    pub fn setup(&self, unknowns: usize) -> crate::fem3d::Setup {
        let a = &self.ask;
        let (d, z0) = (a.hi - a.lo, a.z0);
        let from = (a.lo - 0.25 * d).max(0.1 * a.lo);
        let to = a.hi + 0.25 * d;
        let start = (unknowns > 0).then(|| self.start(unknowns));
        crate::fem3d::Setup {
            start,
            f_adapt: a.lo + 0.8 * d,
            sweep: (0..=48)
                .map(|i| from + (to - from) * f64::from(i) / 48.0)
                .collect(),
            max_unknowns: unknowns,
            max_passes: 12,
            z_ref: Some(z0),
            order: self.order(),
            delta_s: 0.01,
            loads: (self.plan().resistors.iter().enumerate())
                .map(|(i, (_, r))| (3 + i, c((r - z0) / (r + z0), 0.0)))
                .collect(),
            ..Default::default()
        }
    }

    /// The 3x3 S of a 3D solve, its resistors in place.
    pub fn solved(&self, sol: &crate::fem3d::Solution) -> Vec<(f64, S)> {
        let loads = self.setup(0).loads;
        let n = 3 + loads.len();
        (sol.f.iter().zip(&sol.s))
            .map(|(f, s)| {
                let s = crate::fem3d::terminate(s, n, &loads);
                (
                    *f,
                    S {
                        s11: s[0],
                        s21: s[3],
                        s31: s[6],
                        s22: s[4],
                        s32: s[7],
                    },
                )
            })
            .collect()
    }

    /// The same copper with other resistors (E24 values), the best ones for
    /// what a 3D solve found: each resistor is a port of it, so nothing has
    /// to be solved again. Match and loss from port 1 stay as they are.
    pub fn retuned(&self, sol: &crate::fem3d::Solution) -> Made {
        let (a, k) = (&self.ask, self.sections.len());
        let n = 3 + k;
        let band: Vec<&Vec<c64>> = (sol.f.iter().zip(&sol.s))
            .filter(|(f, s)| (a.lo - 1e-9..=a.hi + 1e-9).contains(*f) && s.len() == n * n)
            .map(|(_, s)| s)
            .collect();
        if !a.kind.splits() || band.is_empty() {
            return self.clone();
        }
        // (The last one is as good as none.)
        let all: Vec<f64> = [10.0, 100.0, 1000.0]
            .iter()
            .flat_map(|d| E24.iter().map(move |v| (v * d).round()))
            .chain([30e3])
            .collect();
        let db = |v: c64| 20.0 * size(v).max(1e-4).log10();
        // The outputs' match, and 4 dB more than that between them.
        let cost = |r: &[f64]| {
            let loads: Vec<(usize, c64)> = (r.iter().enumerate())
                .map(|(i, r)| (3 + i, c((r - a.z0) / (r + a.z0), 0.0)))
                .collect();
            let each = band.iter().map(|s| {
                let s = crate::fem3d::terminate(s, n, &loads);
                db(s[4]).max(db(s[8])).max(db(s[7]) + 4.0)
            });
            let (mut worst, mut sum) = (f64::MIN, 0.0);
            for v in each {
                worst = worst.max(v);
                sum += v;
            }
            worst + 0.05 * sum / band.len() as f64
        };
        let mut r: Vec<f64> = self.sections.iter().map(|s| s.r).collect();
        let mut best = cost(&r);
        // Two at a time, for each pair, until nothing gets better.
        loop {
            let was = best;
            for i in 0..k {
                for j in i..k {
                    let from = r.clone();
                    for u in &all {
                        for v in if i == j { &all[..1] } else { &all[..] } {
                            let mut t = from.clone();
                            (t[j], t[i]) = (*v, *u);
                            let e = cost(&t);
                            if e < best - 1e-9 {
                                (best, r) = (e, t);
                            }
                        }
                    }
                }
            }
            if best > was - 1e-3 {
                break;
            }
        }
        let mut m = self.clone();
        for (s, r) in m.sections.iter_mut().zip(r) {
            s.r = r;
        }
        m
    }

    /// The HFSS script: the resistors are in it as parts, three ports.
    pub fn script(&self, name: &str, unknowns: usize) -> crate::hfss::Export {
        let mut setup = self.setup(unknowns);
        setup.loads.clear();
        let parts = self.plan().resistors.len();
        let opt = crate::hfss::Options {
            name: name.into(),
            parts,
            copper: self.ask.sub.t,
            thick: true,
            ..Default::default()
        };
        let title = format!("Trace: {}", self.ask.kind.label());
        crate::hfss::script_with(&self.real(), &setup, &title, &opt)
    }

    /// The design's own S at the 3D check's frequencies.
    pub fn own(&self) -> Vec<(f64, S)> {
        let f = self.setup(0).sweep;
        f.into_iter().map(|f| (f, self.s(f))).collect()
    }

    /// S as a .s3p file: `own()`, or what a 3D solve found.
    pub fn touchstone(&self, of: &[(f64, S)]) -> String {
        use std::fmt::Write;
        let mut o = format!(
            "! {} designed in Trace; port 1 is the common one\n# GHz S RI R {}\n",
            self.ask.kind.label(),
            self.ask.z0
        );
        for (f, s) in of {
            let g = |v: c64| format!(" {:.7} {:.7}", v.re, v.im);
            let _ = writeln!(o, "{f:.6}{}{}{}", g(s.s11), g(s.s21), g(s.s31));
            let _ = writeln!(o, " {}{}{}", g(s.s21), g(s.s22), g(s.s32));
            let _ = writeln!(o, " {}{}{}", g(s.s31), g(s.s32), g(s.s22));
        }
        o
    }

    /// A board of its own.
    pub fn to_board(&self) -> crate::Board {
        use crate::{LayerRef, Length, Pad, Point};
        let mm = Length::from_mm;
        let pt = |x: f64, y: f64| Point { x: mm(x), y: mm(y) };
        let p = self.plan();
        let mut b = bare_board(&self.ask.sub, &p.frame);
        // (The balun's outputs hang on the ground, through its strips.)
        let nets = islands(&p.top);
        let balun = self.ask.kind == Kind::Marchand;
        for k in 0..=nets.iter().copied().max().unwrap_or(0) {
            for ring in outlines(&p.top, &nets, k) {
                area(&mut b, 0, if balun && k > 0 { 0 } else { 1 }, vec![ring]);
            }
        }
        for shape in p.ground(p.frame) {
            area(&mut b, 1, 0, shape);
        }
        for (at, d) in &p.vias {
            via(&mut b, *at, *d, PAD);
        }
        b.nets.push(crate::Net {
            name: if balun { "IN" } else { "RF" }.into(),
            ..Default::default()
        });
        let ch = &CHIPS[self.ask.chip];
        for (i, (r, ohm)) in p.resistors.iter().enumerate() {
            let [x, y0] = [(r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0];
            b.components.push(crate::Component {
                designator: format!("R{}", i + 1),
                footprint: format!("R_{}", ch.name),
                library_ref: None,
                x: mm(x),
                y: mm(y0),
                rotation_deg: 90.0,
                side: crate::Side::Top,
                sheet: None,
                params: [("Value".to_string(), format!("{ohm}"))].into(),
                locked: false,
            });
            for (k, y) in [(1, -1.0), (2, 1.0)] {
                b.geometry.pads.push(Pad {
                    layer: LayerRef::Copper(0),
                    net: Some(if balun { 0 } else { 1 }),
                    component: Some(b.components.len() as u32 - 1),
                    name: format!("{k}"),
                    at: pt(x, y0 + y * (ch.gap + ch.pad) / 2.0),
                    size_x: mm(ch.wide),
                    size_y: mm(ch.pad),
                    hole: Length(0),
                    shape: crate::PadShape::Rect,
                    rotation_deg: 0.0,
                    outline: vec![],
                    stack: vec![],
                    fab: Default::default(),
                });
            }
        }
        crate::connectivity::analyse(&mut b);
        b.rules = crate::rules::filled(&b);
        b
    }
}

/// A board of nothing but its laminate and a net GND: a ground under it,
/// or one on either side of a stripline.
pub(crate) fn bare_board(s: &Sub, frame: &Rect) -> crate::Board {
    use crate::{Board, LayerKind, Length, Net, Point, StackLayer};
    let mm = Length::from_mm;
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
    let foil = |name: &str| layer(name, LayerKind::Copper, s.t.max(0.009));
    let core = |name: &str, h: f64| layer(name, LayerKind::Dielectric, h);
    let mut b = Board::default();
    b.stackup.layers = if s.strip {
        vec![
            foil("Top"),
            core("Core 1", s.h / 2.0),
            foil("Lines"),
            core("Core 2", s.h / 2.0),
            foil("Bottom"),
        ]
    } else {
        vec![foil("Top"), core("Core", s.h), foil("Ground")]
    };
    b.geometry.outline = (corners(frame).iter())
        .map(|q| Point {
            x: mm(q[0]),
            y: mm(q[1]),
        })
        .collect();
    b.nets.push(Net {
        name: "GND".into(),
        ..Default::default()
    });
    b
}

/// Copper: an outline, then its holes.
pub(crate) fn area(b: &mut crate::Board, on: u8, net: u32, shape: Vec<Vec<[f64; 2]>>) {
    use crate::{LayerRef, Length, Point};
    let mm = Length::from_mm;
    let mut rings = (shape.iter()).map(|r| {
        (r.iter())
            .map(|q| Point {
                x: mm(q[0]),
                y: mm(q[1]),
            })
            .collect::<Vec<_>>()
    });
    let outline = rings.next().unwrap_or_default();
    b.geometry.polygons.push(crate::Polygon {
        layer: LayerRef::Copper(on),
        net: Some(net),
        outline,
        holes: rings.collect(),
        pour: None,
        component: None,
        teardrop: false,
    });
}

/// A via to ground through the whole board.
pub(crate) fn via(b: &mut crate::Board, at: [f64; 2], hole: f64, pad: f64) {
    use crate::{LayerKind, Length, Point};
    let mm = Length::from_mm;
    let n = (b.stackup.layers.iter()).filter(|l| l.kind == LayerKind::Copper);
    let last = n.count().max(1) as u8 - 1;
    b.geometry.vias.push(crate::Via {
        net: Some(0),
        from_layer: 0,
        to_layer: last,
        at: Point {
            x: mm(at[0]),
            y: mm(at[1]),
        },
        diameter: mm(pad),
        hole: mm(hole),
        rings: Vec::new(),
        fab: Default::default(),
    });
}

pub(crate) fn corners(r: &Rect) -> Vec<[f64; 2]> {
    vec![[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]]
}

impl Plan {
    /// Has the ground no opening?
    fn whole(&self) -> bool {
        self.window.is_none() && self.slots.is_empty()
    }

    /// The ground within `part`: outlines, each with its holes after it.
    fn ground(&self, part: Rect) -> Vec<Vec<Vec<[f64; 2]>>> {
        use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
        use i_overlay::float::single::SingleFloatOverlay;
        let less: Vec<_> = (self.window.iter())
            .chain(self.slots.iter().flatten())
            .map(corners)
            .collect();
        let add: Vec<_> = self.under.iter().map(corners).collect();
        let part = vec![corners(&part)];
        let all = [corners(&self.frame)].to_vec();
        let holed = all.overlay(&less, OverlayRule::Difference, FillRule::NonZero);
        let whole = holed.overlay(&add, OverlayRule::Union, FillRule::NonZero);
        let snap = |v: f64| (v * 1e6).round() / 1e6;
        (whole
            .overlay(&part, OverlayRule::Intersect, FillRule::NonZero)
            .into_iter())
        .map(|s| {
            (s.into_iter())
                .map(|r| r.into_iter().map(|p| p.map(snap)).collect())
                .collect()
        })
        .collect()
    }
}

/// The outline round the strips of island `k`.
pub(crate) fn outlines(top: &[Rect], nets: &[u32], k: u32) -> Vec<Vec<[f64; 2]>> {
    use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
    use i_overlay::float::single::SingleFloatOverlay;
    let own: Vec<Vec<[f64; 2]>> = (top.iter().zip(nets))
        .filter(|(_, n)| **n == k)
        .map(|(r, _)| corners(r))
        .collect();
    let none: Vec<Vec<[f64; 2]>> = Vec::new();
    // (The overlay works on its own fine grid.)
    let snap = |v: f64| (v * 1e6).round() / 1e6;
    (own.overlay(&none, OverlayRule::Union, FillRule::NonZero)
        .into_iter())
    .filter_map(|shape| shape.into_iter().next())
    .map(|r| r.into_iter().map(|p| p.map(snap)).collect())
    .collect()
}

/// Which strips hang together, numbered from 0.
pub(crate) fn islands(r: &[Rect]) -> Vec<u32> {
    let e = 1e-7;
    let touch = |a: &Rect, b: &Rect| {
        a[0] <= b[2] + e && b[0] <= a[2] + e && a[1] <= b[3] + e && b[1] <= a[3] + e
    };
    let mut of = vec![u32::MAX; r.len()];
    let mut n = 0;
    for i in 0..r.len() {
        if of[i] != u32::MAX {
            continue;
        }
        of[i] = n;
        let mut todo = vec![i];
        while let Some(k) = todo.pop() {
            for j in 0..r.len() {
                if of[j] == u32::MAX && touch(&r[k], &r[j]) {
                    of[j] = n;
                    todo.push(j);
                }
            }
        }
        n += 1;
    }
    of
}

/// A three-port's S from a Touchstone file, port 1 the common one.
pub fn from_network(n: &crate::touchstone::Network) -> Result<Vec<(f64, S)>, String> {
    if n.ports != 3 {
        return Err("a file with three ports (.s3p) is needed".into());
    }
    Ok((n.f.iter().zip(&n.s))
        .map(|(f, s)| {
            let s = |a: usize, b: usize| c(s[(a - 1) * 3 + b - 1].re, s[(a - 1) * 3 + b - 1].im);
            (
                *f,
                S {
                    s11: s(1, 1),
                    s21: s(2, 1),
                    s31: s(3, 1),
                    s22: s(2, 2),
                    s32: s(3, 2),
                },
            )
        })
        .collect())
}

/// Nelder and Mead's downhill simplex.
pub(crate) fn simplex(f: &dyn Fn(&[f64]) -> f64, x: Vec<f64>, step: f64, tries: usize) -> Vec<f64> {
    let n = x.len();
    let mut s: Vec<(f64, Vec<f64>)> = vec![(f(&x), x.clone())];
    for i in 0..n {
        let mut p = x.clone();
        p[i] += step;
        s.push((f(&p), p));
    }
    let mut used = n + 1;
    while used < tries {
        s.sort_by(|a, b| a.0.total_cmp(&b.0));
        if s[n].0 - s[0].0 < 1e-4 {
            break;
        }
        let mid: Vec<f64> = (0..n)
            .map(|k| s[..n].iter().map(|p| p.1[k]).sum::<f64>() / n as f64)
            .collect();
        let at = |t: f64| -> Vec<f64> {
            (mid.iter().zip(&s[n].1))
                .map(|(m, w)| m + t * (m - w))
                .collect()
        };
        let mut try_at = |t: f64| {
            let p = at(t);
            used += 1;
            (f(&p), p)
        };
        let r = try_at(1.0);
        let new = if r.0 < s[0].0 {
            let e = try_at(2.0);
            if e.0 < r.0 {
                e
            } else {
                r
            }
        } else if r.0 < s[n - 1].0 {
            r
        } else {
            try_at(if r.0 < s[n].0 { 0.5 } else { -0.5 })
        };
        if new.0 < s[n].0 {
            s[n] = new;
        } else {
            let best = s[0].1.clone();
            for p in &mut s[1..] {
                for (v, b) in p.1.iter_mut().zip(&best) {
                    *v = (*v + b) / 2.0;
                }
                p.0 = f(&p.1);
            }
            used += n;
        }
    }
    s.sort_by(|a, b| a.0.total_cmp(&b.0));
    s.swap_remove(0).1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Solved in 3D, order 2: open end, slot end, lines apart; |S11| and the
    /// phase of S21 at 2 to 6 GHz.
    const INVERTERS: [([f64; 4], [f64; 5], [f64; 5]); 5] = [
        (
            [2.79, 7.78, 12.04, 3.0],
            [0.093, 0.079, 0.097, 0.177, 0.243],
            [122.3, 9.0, -85.8, -175.9, 93.9],
        ),
        (
            [3.6, 6.0, 10.5, 2.6],
            [0.26, 0.045, 0.063, 0.128, 0.208],
            [151.1, 40.4, -46.9, -127.9, 153.1],
        ),
        (
            [3.2, 6.9, 11.2, 2.8],
            [0.181, 0.066, 0.096, 0.153, 0.219],
            [136.2, 24.8, -65.7, -150.7, 125.4],
        ),
        (
            [2.8, 6.0, 11.2, 2.6],
            [0.166, 0.198, 0.151, 0.098, 0.165],
            [156.8, 40.9, -48.6, -132.6, 145.0],
        ),
        (
            [4.06, 6.3, 11.66, 2.59],
            [0.165, 0.062, 0.086, 0.116, 0.168],
            [129.3, 22.1, -66.5, -149.9, 127.1],
        ),
    ];

    /// An inverter's circuit against its 3D solve (ports: the arm's pad and
    /// the output): S11 in size and S21 in phase.
    #[test]
    fn an_inverter_as_in_3d() {
        let mut m = design(&Ask::new(Kind::Isolated)).unwrap();
        for (of, s11, s21) in INVERTERS {
            m.open = [of[0], of[1]];
            m.slot.end = [0.5, of[2]];
            m.slot.apart = of[3];
            for (i, f) in [2.0, 3.0, 4.0, 5.0, 6.0].into_iter().enumerate() {
                let feed = m.lines.at(&m.lines.single, m.w0).line(m.leaving(), f, 0.0);
                let a = mul(m.inverter(f).unwrap(), feed);
                let d = a[0] + a[1] / 50.0 + a[2] * 50.0 + a[3];
                let back = size((a[0] + a[1] / 50.0 - a[2] * 50.0 - a[3]) / d);
                let on = (c(-2.0, 0.0) / d).arg().to_degrees();
                let turn = (on - s21[i] + 540.0).rem_euclid(360.0) - 180.0;
                println!(
                    "{of:?} {f}: back {back:.3} ({:.3}), phase off {turn:.1}",
                    s11[i]
                );
                assert!((back - s11[i]).abs() < 0.08 && turn.abs() < 10.0);
            }
        }
    }

    /// The two inverters by themselves, in 3D: what each passes on and how
    /// far apart they turn. ASIDE= APART= OPEN=w,l END=w,l UN=
    #[test]
    #[ignore]
    fn inverters_in_3d() {
        let g = |k: &str, d: f64| std::env::var(k).map_or(d, |v| v.parse().unwrap());
        let m = {
            let mut m = design(&Ask::new(Kind::Isolated)).unwrap();
            m.slot.apart = g("APART", 3.0);
            m.open = [g("OW", 2.79), g("OL", 7.78)];
            m.slot.end = [g("EW", 0.5), g("EL", 12.04)];
            m
        };
        let un = g("UN", 200e3) as usize;
        let quick = std::env::var("QUICK").is_ok();
        let f: Vec<f64> = if quick {
            (0..=8).map(|i| 2.0 + 0.5 * f64::from(i)).collect()
        } else {
            (0..=8).map(|i| 2.0 + 0.5 * f64::from(i)).collect()
        };
        let mut all = Vec::new();
        for arm in 0..g("ARMS", 2.0) as usize {
            let mut whole = Plan::default();
            m.inverters(&mut whole, 0.0, 0.0);
            let k = if arm == 0 { 1.0 } else { -1.0 };
            let side = |r: &Rect| (r[1] + r[3]) * k > 0.0;
            let far = whole.frame[2];
            let left = -m.beyond() - 4.0;
            let top = whole.frame[3];
            let p = Plan {
                frame: if arm == 0 {
                    [left, 0.0, far, top]
                } else {
                    [left, -top, far, 0.0]
                },
                top: whole.top.iter().copied().filter(side).collect(),
                slots: vec![whole.slots[arm].clone()],
                ports: vec![("IN", [0.0, 0.0], false), whole.ports[arm]],
                ..Plan::default()
            };
            let model = m.solid(&p);
            let start = model.layered(6.0, un * 2 / 5).expect("flat");
            println!("{} tets", start.tets.len());
            if un < 1000 {
                continue;
            }
            let set = crate::fem3d::Setup {
                start: Some(start),
                f_adapt: 5.0,
                also: if quick { vec![] } else { vec![2.2] },
                sweep: f.clone(),
                max_unknowns: un,
                max_passes: if quick { 1 } else { 12 },
                z_ref: Some(50.0),
                order: g("ORDER", 2.0) as usize as _,
                delta_s: 0.01,
                ..Default::default()
            };
            let s = crate::fem3d::solve(&model, &set, |l| {
                if l.contains("pass") {
                    eprintln!("{l}");
                }
                true
            })
            .unwrap();
            all.push(s.s);
        }
        if all.is_empty() {
            return;
        }
        let db = |v: c64| 20.0 * size(v).log10();
        for (k, s) in all.iter().enumerate() {
            for (f, s) in f.iter().zip(s) {
                let v: Vec<String> = s
                    .iter()
                    .map(|v| format!("{:.5} {:.5}", v.re, v.im))
                    .collect();
                println!("RAW {k} {f} {}", v.join(" "));
            }
        }
        if all.len() < 2 {
            return;
        }
        for (i, f) in f.iter().enumerate() {
            let (a, b) = (&all[0][i], &all[1][i]);
            let r = a[2] / b[2];
            println!(
                "{f:4.1}  back {:6.1} {:6.1}  out {:6.1} {:6.1}  on {:6.2} {:6.2}  apart {:6.2} deg",
                db(a[0]),
                db(b[0]),
                db(a[3]),
                db(b[3]),
                db(a[2]),
                db(b[2]),
                (-r).arg().to_degrees()
            );
        }
    }

    #[test]
    fn a_strip_in_a_window() {
        // Without a laminate, and with one so thick that half is in it.
        let [z, e] = coplanar(1.0, 0.5, 1.0, 1.0);
        // (K(1/3) = 1.6174, K' = 2.5286.)
        assert!(
            (e - 1.0).abs() < 1e-9 && (z - 94.25 * 2.5286 / 1.6174).abs() < 0.5,
            "{z}"
        );
        let e = coplanar(4.0, 50.0, 1.0, 1.0)[1];
        assert!((e - 2.5).abs() < 0.01, "{e}");
    }

    #[test]
    fn a_wideband_splitter() {
        let m = design(&Ask::new(Kind::Wilkinson)).unwrap();
        let w = m.worst();
        assert!(w[0] < -20.0 && w[1] < -20.0 && w[2] < -20.0, "{w:?}");
        // Lossless but for a little, and no more out than in.
        assert!((0.05..0.6).contains(&w[3]), "{w:?}");
        // All that comes in opposite ends in the resistors but for what is
        // sent back or lost on the way.
        let h = m.heat();
        let (v, i, heat) = m.opposite(4.0);
        let wave = size((v + i * 50.0) * c(0.5, 0.0)).powi(2) / 100.0;
        let all: f64 = heat.iter().sum::<f64>() / wave;
        assert!((0.9..1.0).contains(&all), "{all}");
        assert!(h.one.iter().sum::<f64>() < 0.8);
    }

    #[test]
    fn a_wideband_balun() {
        let m = design(&Ask::new(Kind::Marchand)).unwrap();
        assert!(m.worst()[0] < -15.0, "{:?} {m:?}", m.worst());
        let s = m.s(3.1);
        assert!(size(s.s21 + s.s31) < 1e-12);
    }

    #[test]
    fn a_balun_with_inverters() {
        let m = design(&Ask::new(Kind::Isolated)).unwrap();
        let w = m.worst();
        assert!(w[0] < -12.0 && w[1] < -12.0 && w[2] < -14.0, "{w:?}");
        // The plain one's outputs hear each other.
        let p = design(&Ask::new(Kind::Marchand)).unwrap().worst();
        assert!(p[2] > -10.0, "{p:?}");
        assert_eq!(m.model().lumped.len(), 6);
        assert!((100_000..400_000).contains(&m.enough()), "{}", m.enough());
        assert_eq!(m.to_board().components.len(), 3);
        let s = m.s(3.1);
        assert!(size(s.s21 + s.s31) < 1e-12);
    }

    #[test]
    fn as_boards() {
        for (k, nets) in [(Kind::Wilkinson, 2), (Kind::Marchand, 2)] {
            let m = design(&Ask::new(k)).unwrap();
            let b = m.to_board();
            assert_eq!(b.nets.len(), nets);
            assert_eq!(m.model().lumped.len(), 3 + b.components.len());
        }
    }

    #[test]
    fn resistors_there_are() {
        assert_eq!(e24(97.6), 100.0);
        assert_eq!(e24(243.0), 240.0);
        assert_eq!(e24(9.7), 10.0);
    }

    #[test]
    fn corrected_by_a_solve() {
        // A "solve" whose sections all act 8 % longer than they are.
        for k in [Kind::Wilkinson, Kind::Marchand] {
            let m = design(&Ask::new(k)).unwrap();
            let long = |m: &Made| -> Vec<(f64, S)> {
                let mut q = m.clone();
                q.sections.iter_mut().for_each(|s| s.len *= 1.08);
                q.open[1] *= 1.08;
                let feed = m.lines.at(&m.lines.single, m.w0);
                (0..=40)
                    .map(|i| 1.8 + 0.11 * f64::from(i))
                    .map(|f| {
                        // Seen from the ports.
                        let t = 4.0 * PI * f * 1e9 * feed.e.sqrt() / C0 * m.ask.feed * MM;
                        let mut s = q.s(f);
                        for v in [&mut s.s11, &mut s.s22, &mut s.s32] {
                            *v *= c(t.cos(), -t.sin());
                        }
                        (f, s)
                    })
                    .collect()
            };
            let was = m.poorest(&long(&m));
            let next = m.corrected(&long(&m), 0.15);
            let is = next.poorest(&long(&next));
            assert!(is < was - 1.0, "{k:?}: {was} {is}");
        }
    }

    /// Resistors picked from what a solve found: an ideal one-section
    /// splitter at its middle, the resistor's place a port of 50 ohm, wants
    /// 100 ohm there.
    #[test]
    fn resistors_out_of_a_solve() {
        let mut m = design(&Ask::new(Kind::Wilkinson)).unwrap();
        m.sections.truncate(1);
        m.sections[0].r = 470.0;
        let f = (m.ask.lo + m.ask.hi) / 2.0;
        let (o, t) = (c(0.0, 0.0), c(0.0, -(0.5f64.sqrt())));
        // Against each other the outputs are 100 ohm side by side with that
        // port: 1/3 comes back, the root of 8/9 goes through.
        let (g, h) = (c(1.0 / 3.0, 0.0), c(0.5, 0.0));
        let q = c((8.0f64 / 9.0 / 2.0).sqrt(), 0.0);
        let s = vec![
            o,
            t,
            t,
            o, //
            t,
            g * h * -1.0,
            g * h,
            q, //
            t,
            g * h,
            g * h * -1.0,
            q * -1.0, //
            o,
            q,
            q * -1.0,
            g,
        ];
        let sol = crate::fem3d::Solution {
            f: vec![f],
            s: vec![s],
            ..crate::fem3d::Solution::default()
        };
        let n = m.retuned(&sol);
        assert_eq!(n.sections[0].r, 100.0);
        assert!(n.poorest(&n.solved(&sol)) < -60.0);
    }
}
