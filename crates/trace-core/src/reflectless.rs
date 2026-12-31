//! A band-pass that sends nothing back: what it does not pass ends in its
//! own resistors, at both ports and at every frequency.
//!
//! The constant-resistance bridged T: two resistors of the ports'
//! impedance in a row, a series L-C bridging both, and from their middle a
//! parallel L-C to ground that is its dual (Z1 Z2 = Z0²). Such a section
//! is matched whatever the frequency and passes 1 / (1 + Z1 / Z0), so any
//! number of them follow each other without seeing one another. Its top is
//! round.
//!
//! The flat one is Morgan's cell of third order: from each port a parallel
//! L-C down to a post, from the post a series L-C to ground and a resistor
//! to the middle, there a parallel L-C to ground, and a series L-C from
//! port to port. Its two halves, driven alike and opposite, are duals.
//! Its top is as flat as an inverse Chebyshev's, and beyond the band it
//! comes back to -14.5 dB: 14.5 more with each cell.

use crate::coupler::{db, least_squares};
use crate::divider::{c, corners, islands, outlines, simplex, CHIPS};
use crate::fem3d::terminate;
use crate::filter_copper::Rect;
use crate::filter_line::Sub;
use crate::realparts::Kit;
use faer::c64;
use std::f64::consts::PI;
use std::sync::Arc;

const MM: f64 = 1e-3;
const HOLE: f64 = 0.3;

/// The pad two parts in a row share, mm: long enough that their bodies (a
/// coil's is the longest of its size) lie 0.25 mm apart.
fn shared(ch: &crate::divider::Chip) -> f64 {
    let long = match ch.name {
        "0402" => 1.19,
        "0603" => 1.8,
        "0805" => 2.29,
        // Beyond that the gap grows with the part.
        _ => ch.gap + 1.5,
    };
    ch.pad.max(((long + 0.25 - ch.gap) * 100.0).round() / 100.0)
}

/// From a section's middle to its shunt parts': their outer sides in line
/// with the next pads (0.02 mm off it, the mesh had one edge for two),
/// where they fit so.
fn aside(ch: &crate::divider::Chip) -> f64 {
    (ch.gap + (ch.pad - ch.wide) / 2.0).max((1.28 * ch.wide + 0.12) / 2.0)
}

/// What is wanted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ask {
    /// Middle of the band and its 3 dB width beyond the loss there, GHz.
    pub f0: f64,
    pub band: f64,
    pub z0: f64,
    /// Sections in a row.
    pub sections: usize,
    /// Cells with a flat top, 14 parts each, in place of the bridged T's 6.
    pub flat: bool,
    /// Which of `divider::CHIPS`.
    pub chip: usize,
    /// Quality of the inductors and capacitors at `f0`.
    pub ql: f64,
    pub qc: f64,
    /// What spoils them higher up: a capacitor's own inductance, nH, and
    /// an inductor's own capacitance, pF.
    pub esl: f64,
    pub cp: f64,
    pub sub: Sub,
    /// Line from the ports to the parts, mm.
    pub feed: f64,
}

impl Default for Ask {
    fn default() -> Ask {
        Ask {
            f0: 1.0,
            band: 0.5,
            z0: 50.0,
            sections: 2,
            flat: true,
            chip: 0,
            ql: 50.0,
            qc: 300.0,
            esl: 0.3,
            cp: 0.05,
            sub: Sub {
                strip: false,
                er: 3.66,
                tand: 0.0037,
                h: 0.508,
                t: 0.035,
                rough: 0.0,
                sigma: crate::filter_line::COPPER,
            },
            feed: 6.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// Ohm.
    R,
    /// nH.
    L,
    /// pF.
    C,
}

impl What {
    pub fn word(self) -> &'static str {
        match self {
            What::R => "resistor",
            What::L => "coil",
            What::C => "capacitor",
        }
    }
}

/// A part: its value, and its place between two pads.
#[derive(Clone, Debug)]
pub struct Part {
    pub name: String,
    pub what: What,
    pub value: f64,
    /// The gap between its pads, and whether its current runs along y.
    pub gap: Rect,
    pub upright: bool,
}

/// Every port's S at one frequency, the parts open to be filled in.
pub type Raw = Vec<(f64, Vec<c64>)>;

/// One of S.
pub fn wave(re: f64, im: f64) -> c64 {
    c(re, im)
}

/// S11, S21, S22.
pub type S = [c64; 3];

#[derive(Clone, Debug)]
pub struct Made {
    pub ask: Ask,
    /// By section: two resistors, the bridge's L and C, the shunt's; of a
    /// flat cell, as `CELL` has them.
    pub parts: Vec<Part>,
    /// Width of the ports' lines, mm.
    pub w0: f64,
    /// The makers' parts it is made of, where they are given.
    pub kit: Option<Arc<Kit>>,
    /// The 3D solver has their ends' metal and the solder too.
    pub soldered: bool,
}

/// A flat cell's parts: the kind, and how many times the unit's slope. In order: port to
/// post on the left, on the right; post to ground, left, right; the two
/// resistors; port to port; middle to ground.
const CELL: [(What, f64); 14] = [
    (What::L, -1.0),
    (What::C, -1.0),
    (What::L, -1.0),
    (What::C, -1.0),
    (What::L, 1.0),
    (What::C, 1.0),
    (What::L, 1.0),
    (What::C, 1.0),
    (What::R, 1.0),
    (What::R, 1.0),
    (What::L, 2.0),
    (What::C, 2.0),
    (What::L, -2.0),
    (What::C, -2.0),
];

/// Heights and columns of a flat cell, from its middle, mm.
struct Cell {
    /// Half a pad's length, half a part's width.
    p: f64,
    w: f64,
    /// Half a bar two upright parts hang from; its parts to each side.
    bar: f64,
    out: f64,
    /// The ports' and posts' middle; the column of the parts to ground.
    x: f64,
    col: f64,
    /// Lower edges: of the ports' bar, the posts' bar; the resistors' row's
    /// middle; lower edge of the middle's bar.
    low: f64,
    post: f64,
    row: f64,
    mid: f64,
    /// From one cell to the next.
    pitch: f64,
}

impl Cell {
    fn new(ch: &crate::divider::Chip) -> Cell {
        let (p, w, out) = (shared(ch) / 2.0, ch.wide / 2.0, aside(ch));
        let bar = out + w;
        let x = p + ch.gap + bar;
        let low = -w - 0.425 - ch.pad;
        let post = low - ch.gap - ch.pad;
        let row = post - 0.3 - w;
        Cell {
            p,
            w,
            bar,
            out,
            x,
            col: x + bar - w,
            low,
            post,
            row,
            mid: row - w - 0.3 - ch.pad,
            // (A coil is wider than its pads.)
            pitch: 2.0 * (x + bar) + 0.5,
        }
    }

    /// Where a part's gap is, in the cell at `at`, and whether it is upright.
    fn gap(&self, k: usize, at: f64, gap: f64) -> (Rect, bool) {
        let s = if matches!(k, 0 | 1 | 4 | 5 | 8 | 10) {
            -1.0
        } else {
            1.0
        };
        let up = |x: f64, top: f64| ([x - self.w, top - gap, x + self.w, top], true);
        let across = |y: f64| {
            let m = at + s * (self.p + gap / 2.0);
            (
                [m - gap / 2.0, y - self.w, m + gap / 2.0, y + self.w],
                false,
            )
        };
        let side = if k.is_multiple_of(2) { -1.0 } else { 1.0 };
        match k {
            0..=3 => up(at + s * self.x + side * self.out, self.low),
            4 | 6 => up(at + s * self.col, self.row - self.w),
            5 | 7 => up(at + s * self.col, self.row - self.w - gap - 2.0 * self.p),
            8 | 9 => across(self.row),
            10 | 11 => across(0.0),
            _ => up(at + side * self.out, self.mid),
        }
    }
}

/// The copper, as `divider::Plan`.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub frame: Rect,
    pub top: Vec<Rect>,
    pub vias: Vec<[f64; 2]>,
    pub ports: [[f64; 2]; 2],
}

/// `f` of each, on as many cores as there are.
pub(crate) fn at_once<T: Sync, O: Send>(of: &[T], f: &(dyn Fn(&T) -> O + Sync)) -> Vec<O> {
    let n = std::thread::available_parallelism().map_or(1, |n| n.get());
    let each = of.len().div_ceil(n).max(1);
    std::thread::scope(|s| {
        let runs: Vec<_> = (of.chunks(each))
            .map(|c| s.spawn(move || c.iter().map(f).collect::<Vec<O>>()))
            .collect();
        (runs.into_iter().filter_map(|r| r.join().ok()).flatten()).collect()
    })
}

/// The nearest value there is: of the kit, or of the E24 row. (A series of
/// resistors has all of that row, though files of a few alone.)
fn nearest(kit: Option<&Kit>, w: What, v: f64) -> f64 {
    kit.filter(|_| w != What::R)
        .and_then(|k| k.near(w, v))
        .map_or_else(|| crate::divider::e24(v), |r| r.value)
}

pub fn design(ask: &Ask) -> Result<Made, String> {
    design_of(ask, None)
}

/// The design from a kit of real parts.
pub fn design_of(ask: &Ask, kit: Option<Arc<Kit>>) -> Result<Made, String> {
    if let Some(k) = &kit {
        for w in [What::R, What::L, What::C] {
            if !k.parts.iter().any(|p| p.what == w) {
                return Err(format!("The real parts lack every {}.", w.word()));
            }
        }
    }
    let near = |w: What, v: f64| nearest(kit.as_deref(), w, v);
    let a = ask;
    if !(a.f0 > 0.0 && a.band > 0.0 && a.band < 1.5 * a.f0 && a.f0 < 20.0) {
        return Err(
            "The band's middle and width must be above 0, the width under 1.5 times the middle."
                .into(),
        );
    }
    if !(1..=6).contains(&a.sections) || a.chip >= CHIPS.len() {
        return Err("1 to 6 sections, and one of the parts' sizes.".into());
    }
    if a.sub.strip || !(a.z0 > 5.0 && a.ql > 1.0 && a.qc > 1.0) {
        return Err("Microstrip, and an impedance and qualities above 0.".into());
    }
    let w0 = a.sub.width(a.z0).ok_or("No width makes the ports' line.")?;
    // Each section 3 dB / n down at the band's edges.
    let n = a.sections as f64;
    let q = a.f0 / a.band * (2f64.powf(1.0 / n) - 1.0).sqrt();
    let w = 2.0 * PI * a.f0 * 1e9;
    let ch = &CHIPS[a.chip];
    let (pitch, row) = (ch.gap + shared(ch), 1.28 * ch.wide + 0.4);
    let mut parts = Vec::new();
    if a.flat {
        // Of the unit's slope and the band together, by cells.
        let q = [0.66, 0.595, 0.565, 0.55, 0.54, 0.53][a.sections - 1] * a.f0 / a.band;
        let cell = Cell::new(ch);
        for i in 0..a.sections {
            for (k, (what, slope)) in CELL.into_iter().enumerate() {
                // In series the slope is of X / Z0, in parallel of B Z0.
                let v = q * slope.abs();
                let v = match (what, slope > 0.0) {
                    (What::R, _) => a.z0,
                    (What::L, true) => a.z0 * v / w * 1e9,
                    (What::L, false) => a.z0 / (v * w) * 1e9,
                    (What::C, true) => 1e12 / (w * a.z0 * v),
                    (What::C, false) => v / (w * a.z0) * 1e12,
                };
                let (gap, upright) = cell.gap(k, i as f64 * cell.pitch, ch.gap);
                parts.push(Part {
                    name: format!("{what:?}{}", parts.len() + 1),
                    what,
                    value: near(what, v),
                    gap,
                    upright,
                });
            }
        }
        let m = Made {
            ask: *a,
            parts,
            w0: (w0 * 100.0).round() / 100.0,
            kit: kit.clone(),
            soldered: false,
        };
        // For the parts' own losses and strays.
        let at: Vec<f64> = (2..=60)
            .map(|i| 0.05 * f64::from(i) * a.f0)
            .chain((0..=40).map(|i| a.f0 + a.band * 0.035 * f64::from(i - 20)))
            .filter(|f| *f > 0.09 * a.f0)
            .collect();
        return Ok(m.tuned(&|m| at.iter().map(|f| (*f, m.s(*f))).collect()));
    }
    for i in 0..a.sections {
        let x = 2.0 * pitch * i as f64;
        let mut put = |k: &str, what, value, gap, upright| {
            parts.push(Part {
                name: format!("{k}{}", parts.len() + 1),
                what,
                value,
                gap,
                upright,
            });
        };
        let across = |x: f64, y: f64| {
            [
                x + shared(ch) / 2.0,
                y - ch.wide / 2.0,
                x + shared(ch) / 2.0 + ch.gap,
                y + ch.wide / 2.0,
            ]
        };
        put("R", What::R, near(What::R, a.z0), across(x, 0.0), false);
        put(
            "R",
            What::R,
            near(What::R, a.z0),
            across(x + pitch, 0.0),
            false,
        );
        put(
            "L",
            What::L,
            near(What::L, a.z0 * q / w * 1e9),
            across(x, row),
            false,
        );
        put(
            "C",
            What::C,
            near(What::C, 1e12 / (w * a.z0 * q)),
            across(x + pitch, row),
            false,
        );
        let mid = x + pitch;
        let top = -row - ch.pad / 2.0;
        for (k, what, v, s) in [
            ("L", What::L, a.z0 / (q * w) * 1e9, -1.0),
            ("C", What::C, q / (w * a.z0) * 1e12, 1.0),
        ] {
            let m = mid + s * aside(ch);
            let gap = [m - ch.wide / 2.0, top - ch.gap, m + ch.wide / 2.0, top];
            put(k, what, near(what, v), gap, true);
        }
    }
    Ok(Made {
        ask: *a,
        parts,
        w0: (w0 * 100.0).round() / 100.0,
        kit: kit.clone(),
        soldered: false,
    })
}

impl Part {
    /// Impedance at `f` GHz, with the losses of its kind.
    fn z(&self, f: f64, a: &Ask, kit: Option<&Kit>) -> c64 {
        if let Some(z) = kit.and_then(|k| k.z(self.what, self.value, f)) {
            return z;
        }
        let w = 2.0 * PI * f * 1e9;
        match self.what {
            What::R => c(self.value, 0.0),
            What::L => {
                let up = w * a.cp * 1e-12 - 1.0 / (w * self.value * 1e-9);
                c(1.0, 0.0) / c(1.0 / self.loss(a), up)
            }
            What::C => {
                let l = w * a.esl * 1e-9;
                c(self.loss(a), l - 1.0 / (w * self.value * 1e-12))
            }
        }
    }

    /// Its loss at `f0` as a resistor, ohm: a capacitor's in series, an
    /// inductor's across it.
    pub fn loss(&self, a: &Ask) -> f64 {
        let w = 2.0 * PI * a.f0 * 1e9;
        match self.what {
            What::R => 0.0,
            What::L => w * self.value * 1e-9 * a.ql,
            What::C => 1.0 / (w * self.value * 1e-12 * a.qc),
        }
    }

    pub fn unit(&self) -> &'static str {
        match self.what {
            What::R => "ohm",
            What::L => "nH",
            What::C => "pF",
        }
    }
}

impl Made {
    /// Parts to a section.
    fn per(&self) -> usize {
        if self.ask.flat {
            CELL.len()
        } else {
            6
        }
    }

    /// How far the band's inner six tenths are from flat, dB, and the most
    /// that passes well beyond the band.
    pub fn flatness(&self, of: &[(f64, S)]) -> [f64; 2] {
        let a = &self.ask;
        let h = 0.3 * a.band / a.f0;
        let h = (1.0 + h * h).sqrt() + h;
        let (mut lo, mut hi, mut far) = (f64::MAX, f64::MIN, f64::MIN);
        for (f, s) in of {
            let (x, v) = (f / a.f0, db(s[1]));
            if (1.0 / h..=h).contains(&x) {
                (lo, hi) = (lo.min(v), hi.max(v));
            }
            if (x - 1.0 / x).abs() >= 3.0 * a.band / a.f0 - 1e-9 {
                far = far.max(v);
            }
        }
        [hi - lo, far]
    }

    /// S from the parts alone, no copper between them.
    pub fn s(&self, f: f64) -> S {
        let a = &self.ask;
        let one = c(1.0, 0.0);
        let mut m = [one, c(0.0, 0.0), c(0.0, 0.0), one];
        for p in self.parts.chunks(self.per()) {
            let z: Vec<c64> = p.iter().map(|p| p.z(f, a, self.kit.as_deref())).collect();
            let y = |k: usize| one / z[k];
            let (y11, y21, y22) = if a.flat {
                let top = one / (z[10] + z[11]);
                let down = [y(0) + y(1), y(2) + y(3)];
                // The middle taken out, then the two posts.
                let t = y(8) + y(9) + y(12) + y(13);
                let own = |k: usize| {
                    let g = one / (z[4 + 2 * k] + z[5 + 2 * k]);
                    down[k] + g + y(8 + k) - y(8 + k) * y(8 + k) / t
                };
                let (p, q, n) = (own(0), own(1), -(y(8) * y(9) / t));
                let d = p * q - n * n;
                (
                    top + down[0] - down[0] * down[0] * q / d,
                    -top + down[0] * down[1] * n / d,
                    top + down[1] - down[1] * down[1] * p / d,
                )
            } else {
                // Bridge across a T: admittances add.
                let bridge = one / (z[2] + z[3]);
                let shunt = z[4] * z[5] / (z[4] + z[5]);
                let d = z[0] * z[1] + (z[0] + z[1]) * shunt;
                (
                    (z[1] + shunt) / d + bridge,
                    -(shunt / d) - bridge,
                    (z[0] + shunt) / d + bridge,
                )
            };
            let n = [
                -(y22 / y21),
                -(one / y21),
                y21 - y11 * y22 / y21,
                -(y11 / y21),
            ];
            m = [
                m[0] * n[0] + m[1] * n[2],
                m[0] * n[1] + m[1] * n[3],
                m[2] * n[0] + m[3] * n[2],
                m[2] * n[1] + m[3] * n[3],
            ];
        }
        let z = c(a.z0, 0.0);
        let (b, k) = (m[1] / z, m[2] * z);
        let d = m[0] + b + k + m[3];
        [
            (m[0] + b - k - m[3]) / d,
            c(2.0, 0.0) / d,
            (m[3] + b - k - m[0]) / d,
        ]
    }

    /// S with the copper: `raw` from the 3D solver, the parts put in.
    pub fn filled(&self, raw: &Raw) -> Vec<(f64, S)> {
        raw.iter()
            .map(|(f, s)| {
                let l = self.loads(*f);
                let s = terminate(s, 2 + l.len(), &l);
                (*f, [s[0], s[2], s[3]])
            })
            .collect()
    }

    fn loads(&self, f: f64) -> Vec<(usize, c64)> {
        let r = c(self.ask.z0, 0.0);
        (self.parts.iter().enumerate())
            .map(|(i, p)| {
                let z = p.z(f, &self.ask, self.kit.as_deref());
                (2 + i, (z - r) / (z + r))
            })
            .collect()
    }

    /// How far off, dB: the worst reflection from a tenth to three times
    /// the middle, with prices for loss and for edges of the band not 3 dB
    /// further down.
    fn miss(&self, of: &[(f64, S)]) -> f64 {
        let a = &self.ask;
        let mut worst = f64::MIN;
        let mut pass = f64::MAX;
        for (f, s) in of {
            worst = worst.max(db(s[0])).max(db(s[2]));
            if (f - a.f0).abs() < 0.15 * a.band {
                pass = pass.min(db(s[1]));
            }
        }
        let half = a.band / 2.0;
        let mid = (a.f0 * a.f0 + half * half).sqrt();
        let edges: f64 = [mid - half, mid + half]
            .iter()
            .map(|e| {
                let at = of
                    .iter()
                    .min_by(|p, q| (p.0 - e).abs().total_cmp(&(q.0 - e).abs()));
                at.map_or(0.0, |s| (db(s.1[1]) - pass + 3.0).abs())
            })
            .sum();
        worst - 4.0 * pass + 3.0 * edges
    }

    /// A flat filter's faults, each of the order of 1 where it is just good
    /// enough: for least squares.
    fn off(&self, of: &[(f64, S)]) -> Vec<f64> {
        let a = &self.ask;
        let edge = |h: f64| (1.0 + h * h).sqrt() + h;
        let (h, e) = (edge(0.3 * a.band / a.f0), edge(0.5 * a.band / a.f0));
        let at = |x: f64| {
            let k = (of.partition_point(|s| s.0 < x * a.f0)).clamp(1, of.len() - 1);
            let (p, q) = (&of[k - 1], &of[k]);
            let t = (x * a.f0 - p.0) / (q.0 - p.0);
            db(p.1[1]) * (1.0 - t) + db(q.1[1]) * t
        };
        let n = a.sections as f64;
        let mid = at(1.0);
        let top: Vec<f64> = (0..=16)
            .map(|i| at(h.powf(f64::from(i - 8) / 8.0)))
            .collect();
        let mean = top.iter().sum::<f64>() / top.len() as f64;
        let mut o: Vec<f64> = top.iter().map(|v| 6.0 * (v - mean)).collect();
        o.extend([1.0 / e, e].map(|x| 2.5 * (at(x) - mid + 3.0)));
        o.push((mid + 0.45 * n).min(0.0));
        for (f, s) in of {
            let x = f / a.f0;
            for v in [s[0], s[2]] {
                o.push(1.6 * (v.norm_sqr().sqrt() / 0.09).powi(3));
            }
            if (x - 1.0 / x).abs() >= 2.9 * a.band / a.f0 {
                o.push(0.7 * (db(s[1]) + 14.0 * n).max(0.0));
            }
        }
        o
    }

    /// The parts' values for the copper as solved: tuned, then each taken
    /// to a value there is, and those gone over again.
    pub fn fitted(&self, raw: &Raw) -> Made {
        let a = &self.ask;
        let raw: Raw = (raw.iter())
            .filter(|(f, _)| (0.09 * a.f0..=3.01 * a.f0).contains(f))
            .cloned()
            .collect();
        if a.flat {
            // Few enough points to go over 28 parts in a minute: close
            // together in the band.
            let mut few = Raw::new();
            for (f, s) in raw {
                let x = f / a.f0;
                let near = (x - 1.0 / x).abs() < 1.6 * a.band / a.f0;
                let step = if near { 0.04 * a.band } else { 0.08 * a.f0 };
                if few.last().is_none_or(|l: &(f64, _)| f - l.0 >= step - 1e-9) {
                    few.push((f, s));
                }
            }
            return self.tuned(&|m| m.filled(&few));
        }
        self.tuned(&|m| m.filled(&raw))
    }

    fn tuned(&self, solve: &(dyn Fn(&Made) -> Vec<(f64, S)> + Sync)) -> Made {
        let a = &self.ask;
        // Sections mirror each other: one value for a part and its image.
        let n = a.sections;
        let kinds = |k: usize| -> (usize, usize) {
            if a.flat {
                return (k / CELL.len(), k % CELL.len());
            }
            let (s, p) = (k / 6, k % 6);
            let t = n - 1 - s;
            match p {
                0 | 1 if s == t => (s, 0),
                0 | 1 if s > t => (t, 1 - p),
                _ => (s.min(t), p),
            }
        };
        let mut groups: Vec<(usize, usize)> = (0..self.parts.len()).map(kinds).collect();
        groups.sort_unstable();
        groups.dedup();
        let put = |v: &[f64]| {
            let mut m = self.clone();
            for (k, p) in m.parts.iter_mut().enumerate() {
                let g = groups.iter().position(|g| *g == kinds(k)).unwrap_or(0);
                p.value = v[g];
            }
            m
        };
        let from: Vec<f64> = (groups.iter())
            .map(|g| self.parts[g.0 * self.per() + g.1].value)
            .collect();
        let kind = |k: usize| self.parts[groups[k].0 * self.per() + groups[k].1].what;
        let near = |k: usize, v: f64| nearest(self.kit.as_deref(), kind(k), v);
        // Kept near where they start: resistors far from the ports'
        // impedance gain 1 dB on paper and lose 2 to tolerances.
        let pull = |k: usize| if kind(k) == What::R { 8.0 } else { 1.5 };
        let cost = |v: &[f64]| {
            let m = put(v);
            let of = solve(&m);
            if !a.flat {
                return m.miss(&of);
            }
            let far = (0..v.len()).map(|k| (pull(k) * (v[k] / from[k]).ln()).powi(2));
            m.off(&of).iter().map(|v| v * v).sum::<f64>() + far.sum::<f64>()
        };
        let exp = |x: &[f64]| x.iter().map(|v| v.exp()).collect::<Vec<f64>>();
        let mut x: Vec<f64> = from.iter().map(|v| v.ln()).collect();
        let mut found = Vec::new();
        if a.flat {
            let start = x.clone();
            let off = |x: &[f64]| {
                let mut r = self.off(&solve(&put(&exp(x))));
                r.extend((0..x.len()).map(|k| pull(k) * (x[k] - start[k])));
                r
            };
            // The least is not the only low place: from where it starts and
            // from two dozen places about it.
            let mut seed = 1u64;
            let mut any = || {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (seed >> 33) as f64 / f64::from(1u32 << 31) - 0.5
            };
            let starts: Vec<Vec<f64>> = (0..24)
                .map(|n| {
                    let wide = if n == 0 { 0.0 } else { 0.5 };
                    let by = |k: usize| if kind(k) == What::R { 0.0 } else { wide };
                    (0..x.len()).map(|k| x[k] + by(k) * any()).collect()
                })
                .collect();
            let off = &off;
            let sum = |x: &[f64]| off(x).iter().map(|v| v * v).sum::<f64>();
            let mut ends = at_once(&starts, &|x| least_squares(off, x.clone(), 25));
            ends.sort_by(|a, b| sum(a).total_cmp(&sum(b)));
            ends.truncate(4);
            // Taken to values there are a few at a time, the nearest to one
            // first, and the others gone over again.
            found = at_once(&ends, &|x| {
                let mut x = least_squares(off, x.clone(), 30);
                let mut free: Vec<usize> = (0..x.len()).collect();
                while !free.is_empty() {
                    let to = |k: usize| near(k, x[k].exp()).ln();
                    free.sort_by(|a, b| (to(*b) - x[*b]).abs().total_cmp(&(to(*a) - x[*a]).abs()));
                    let set = free.split_off(free.len().saturating_sub(4));
                    for k in set {
                        x[k] = near(k, x[k].exp()).ln();
                    }
                    if !free.is_empty() {
                        let all = |q: &[f64]| {
                            let mut v = x.clone();
                            free.iter().zip(q).for_each(|(k, q)| v[*k] = *q);
                            v
                        };
                        let q = free.iter().map(|k| x[*k]).collect();
                        x = all(&least_squares(&|q| off(&all(q)), q, 10));
                    }
                }
                x
            });
        } else {
            for step in [0.3, -0.2, 0.15, -0.1, 0.05, 0.03] {
                x = simplex(&|x: &[f64]| cost(&exp(x)), x, step, 1500);
            }
        }
        if found.is_empty() {
            found.push(x);
        }
        let settle = |x: &[f64]| {
            let mut v: Vec<f64> = (exp(x).into_iter().enumerate())
                .map(|(k, v)| near(k, v))
                .collect();
            let mut best = cost(&v);
            for _ in 0..4 {
                let was = best;
                for i in 0..v.len() {
                    for k in [0.91, 1.1, 0.83, 1.2, 0.7, 1.4] {
                        let mut t = v.clone();
                        t[i] = near(i, t[i] * k);
                        let c = cost(&t);
                        if c < best {
                            (best, v) = (c, t);
                        }
                    }
                }
                // Then two at once.
                for i in 0..v.len() {
                    for j in 0..i {
                        for (k, l) in [(0.91, 0.91), (0.91, 1.1), (1.1, 0.91), (1.1, 1.1)] {
                            let mut t = v.clone();
                            (t[i], t[j]) = (near(i, t[i] * k), near(j, t[j] * l));
                            let c = cost(&t);
                            if c < best {
                                (best, v) = (c, t);
                            }
                        }
                    }
                }
                if best >= was {
                    break;
                }
            }
            (best, v)
        };
        let all = at_once(&found, &|x| settle(x));
        let v = (all.into_iter())
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(from.clone(), |b| b.1);
        put(&v)
    }

    /// The most either port sends back from a tenth to three times the
    /// middle, the loss there, and the 3 dB band beyond it.
    pub fn worst(&self, of: &[(f64, S)]) -> [f64; 4] {
        let a = &self.ask;
        let back = (of.iter())
            .filter(|(f, _)| (0.099 * a.f0..=3.001 * a.f0).contains(f))
            .map(|(_, s)| db(s[0]).max(db(s[2])))
            .fold(f64::MIN, f64::max);
        let top = of.iter().map(|(_, s)| db(s[1])).fold(f64::MIN, f64::max);
        let within = |v: &&(f64, S)| db(v.1[1]) >= top - 3.0103;
        let lo = of.iter().find(within).map_or(0.0, |s| s.0);
        let hi = of.iter().rev().find(within).map_or(0.0, |s| s.0);
        [back, -top, lo, hi]
    }

    /// The design's own S over the sweep, the parts alone.
    pub fn alone(&self) -> Vec<(f64, S)> {
        let a = &self.ask;
        (2..=640)
            .map(|i| a.f0 * f64::from(i) / 200.0)
            .map(|f| (f, self.s(f)))
            .collect()
    }

    pub fn sizes(&self) -> Vec<(String, String)> {
        let f = self.plan().frame;
        let mut v = vec![
            (
                "Board".into(),
                format!("{:.1} x {:.1} mm", f[2] - f[0], f[3] - f[1]),
            ),
            ("Ports' lines".into(), format!("{:.2} mm wide", self.w0)),
        ];
        for p in &self.parts {
            v.push((
                format!("{} ({})", p.name, CHIPS[self.ask.chip].name),
                self.real_name(p).map_or_else(
                    || format!("{} {}", p.value, p.unit()),
                    |n| format!("{} {}, {n}", p.value, p.unit()),
                ),
            ));
        }
        v
    }

    /// The maker's file of a part, where it is a real one.
    pub fn real_name(&self, p: &Part) -> Option<String> {
        let r = self.kit.as_ref()?.near(p.what, p.value)?;
        let near = (r.value / p.value - 1.0).abs() < 1e-6;
        Some(format!("{}{}", r.name, if near { "" } else { ", scaled" }))
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut v = vec![
            "What is rejected ends in the resistors, most of it in the first section's: keep the power within their rating.".to_string(),
        ];
        let least = |w: What| {
            (self.parts.iter().filter(|p| p.what == w)).fold(f64::MAX, |m, p| m.min(p.value))
        };
        if self.ask.flat {
            v.push("The flat cell is patented (US 8,392,495 and others): look into that before selling one.".into());
        }
        if least(What::L) < 0.8 || least(What::C) < 0.4 {
            v.push("Its smallest parts are of the order of the pads' own inductance and capacitance: check it in 3D and tune the parts there, or lower the frequency.".into());
        }
        v
    }

    fn flat_plan(&self) -> Plan {
        let a = &self.ask;
        let ch = &CHIPS[a.chip];
        let c = Cell::new(ch);
        let (p, w, x) = (c.p, c.w, c.x);
        let end = c.pitch * (a.sections - 1) as f64;
        let mut o = Plan::default();
        let foot = c.row - w - 2.0 * ch.gap - 2.0 * p;
        for i in 0..a.sections {
            let at = i as f64 * c.pitch;
            for s in [-1.0, 1.0] {
                let mut put = |a: f64, b: f64, lo: f64, hi: f64| {
                    let (a, b) = (at + s * a, at + s * b);
                    o.top.push([a.min(b), lo, a.max(b), hi]);
                };
                // The port's side, its post, the way to ground.
                put(x + p, x - c.bar, -w, w);
                put(x + p, x - p, c.low, w);
                put(x + c.bar, x - c.bar, c.low, c.low + ch.pad);
                put(x + c.bar, x - c.bar, c.post, c.post + ch.pad);
                put(x + p, x - p, c.row - w, c.post + ch.pad);
                put(x + c.bar, x - c.bar, c.row - w, c.row + w);
                let t = c.row - w - ch.gap;
                put(c.col + w, c.col - w, t - 2.0 * p, t);
                put(c.col + w, c.col - w, foot - ch.pad - 0.6, foot);
                // From the middle to ground.
                let (m, y) = (c.out, c.mid - ch.gap);
                put(m + w, m - w, y - ch.pad - 0.6, y);
                o.vias.push([at + s * c.col, foot - ch.pad - 0.25]);
                o.vias.push([at + s * m, y - ch.pad - 0.25]);
            }
            o.top.push([at - p, -w, at + p, w]);
            o.top.push([at - p, c.mid, at + p, c.row + w]);
            o.top.push([at - c.bar, c.mid, at + c.bar, c.mid + ch.pad]);
        }
        let h = self.w0 / 2.0;
        for i in 1..a.sections {
            let at = i as f64 * c.pitch;
            o.top.push([at - c.pitch + x + p, -h, at - x - p, h]);
        }
        let (l, r) = (-x - p, end + x + p);
        o.top.push([l - a.feed, -h, l, h]);
        o.top.push([r, -h, r + a.feed, h]);
        o.frame = [l - a.feed, foot - ch.pad - 3.0, r + a.feed, 4.0 + w];
        o.ports = [[l - a.feed, 0.0], [r + a.feed, 0.0]];
        o
    }

    pub fn plan(&self) -> Plan {
        if self.ask.flat {
            return self.flat_plan();
        }
        let a = &self.ask;
        let ch = &CHIPS[a.chip];
        let (pitch, row) = (ch.gap + shared(ch), 1.28 * ch.wide + 0.4);
        let (p, w) = (shared(ch) / 2.0, ch.wide / 2.0);
        let end = 2.0 * pitch * a.sections as f64;
        let mut o = Plan::default();
        // The posts between the sections, from the row to the bridge.
        for i in 0..=a.sections {
            let x = 2.0 * pitch * i as f64;
            o.top.push([x - p, -w, x + p, row + w]);
        }
        let out = aside(ch);
        let low = -row - ch.pad / 2.0;
        for i in 0..a.sections {
            let x = pitch * (2 * i + 1) as f64;
            o.top.push([x - p, row - w, x + p, row + w]);
            o.top.push([x - p, low, x + p, w]);
            o.top.push([x - out - w, low, x + out + w, low + ch.pad]);
            for s in [-1.0, 1.0] {
                let m = x + s * out;
                let y = low - ch.gap;
                o.top.push([m - w, y - ch.pad - 0.6, m + w, y]);
                o.vias.push([m, y - ch.pad - 0.25]);
            }
        }
        let h = self.w0 / 2.0;
        o.top.push([-p - a.feed, -h, -p, h]);
        o.top.push([end + p, -h, end + p + a.feed, h]);
        o.frame = [
            -p - a.feed,
            low - ch.gap - ch.pad - 3.0,
            end + p + a.feed,
            row + w + 4.0,
        ];
        o.ports = [[-p - a.feed, 0.0], [end + p + a.feed, 0.0]];
        o
    }

    /// For the 3D solver: the two ports, then a port in every part's place.
    /// Its vias are ribbons twice as wide.
    pub fn model(&self) -> crate::fem3d::Model {
        let mut m = self.build(true);
        if self.soldered {
            m.solids.extend(self.mounted(self.ask.sub.h, true, false));
        }
        m
    }

    /// As it is made, its vias round.
    pub fn real(&self) -> crate::fem3d::Model {
        self.with_parts(false)
    }

    /// To look at: the parts' bodies on it too.
    pub fn shown(&self) -> crate::fem3d::Model {
        self.with_parts(true)
    }

    fn with_parts(&self, bodies: bool) -> crate::fem3d::Model {
        let mut m = self.build(false);
        // (HFSS gives the copper its thickness.)
        let up = self.ask.sub.h + if bodies { 0.0 } else { 0.035 };
        m.solids.extend(self.mounted(up, false, bodies));
        m
    }

    /// The parts' ends and their solder, standing at height `at`; `coarse`:
    /// the solder in a step, for the mesh. The bodies between are drawn
    /// only: what their ceramic does is in the makers' figures.
    fn mounted(&self, at: f64, coarse: bool, bodies: bool) -> Vec<crate::fem3d::Solid> {
        use crate::antenna::dbox;
        use crate::fem3d::{Fill, Shape, Solid};
        let ch = &CHIPS[self.ask.chip];
        let mut o = Vec::new();
        let metal = Fill::Pec { net: 500 };
        for p in &self.parts {
            let body = (self.kit.as_ref()).and_then(|k| k.body(p.what, p.value));
            let Some(([l, w, t, end], er)) = body else {
                continue;
            };
            let g = p.gap;
            let mid = [(g[0] + g[2]) / 2.0, (g[1] + g[3]) / 2.0];
            let k = usize::from(p.upright);
            // From along and across the part to the board's.
            let block = |a: [f64; 2], b: f64, z: [f64; 2]| {
                let (mut lo, mut hi) = ([0.0, 0.0, at + z[0]], [0.0, 0.0, at + z[1]]);
                (lo[k], hi[k]) = (mid[k] + a[0].min(a[1]), mid[k] + a[0].max(a[1]));
                (lo[1 - k], hi[1 - k]) = (mid[1 - k] - b / 2.0, mid[1 - k] + b / 2.0);
                (lo, hi)
            };
            let solid = |(lo, hi): ([f64; 3], [f64; 3])| Solid {
                shape: Shape::Box {
                    lo: lo.map(|v| v * MM),
                    hi: hi.map(|v| v * MM),
                },
                fill: metal,
            };
            // Solder: from the pad's outer edge up two thirds of the end.
            let foot = ch.gap / 2.0 + ch.pad.min(shared(ch) / 2.0) - 0.03;
            let (up, wide) = (0.66 * t, w.min(ch.wide));
            for s in [-1.0, 1.0] {
                let (a, b) = (s * l / 2.0, s * foot);
                o.push(solid(block([a, a - s * end], w, [0.0, t])));
                if foot <= l / 2.0 + 0.03 {
                    continue;
                }
                if coarse {
                    let half = (a + b) / 2.0;
                    o.push(solid(block([a, half], wide, [0.0, up / 2.0])));
                    continue;
                }
                let poly = [[a, at], [b, at], [a, at + up]];
                let m = mid[1 - k];
                o.push(Solid {
                    shape: Shape::Prism {
                        axis: 1 - k,
                        poly: poly
                            .iter()
                            .map(|q| [(mid[k] + q[0]) * MM, q[1] * MM])
                            .collect(),
                        lo: (m - wide / 2.0) * MM,
                        hi: (m + wide / 2.0) * MM,
                    },
                    fill: metal,
                });
            }
            if bodies {
                let q = l / 2.0 - end;
                let (lo, hi) = block([-q, q], w, [0.0, t]);
                o.push(dbox(lo, hi, er, 0.0));
            }
        }
        o
    }

    fn build(&self, ribbons: bool) -> crate::fem3d::Model {
        use crate::antenna::{dbox, sheet};
        use crate::fem3d::{Copper, Fill, Lumped, Model, Shape, Solid, Wall};
        let p = self.plan();
        let s = &self.ask.sub;
        let f = p.frame;
        let mut solids = vec![dbox([f[0], f[1], 0.0], [f[2], f[3], s.h], s.er, s.tand)];
        let mut sheets = vec![sheet(0.0, &corners(&f), 0)];
        let nets = islands(&p.top);
        for k in 0..=nets.iter().copied().max().unwrap_or(0) {
            for ring in outlines(&p.top, &nets, k) {
                sheets.push(sheet(s.h, &ring, k + 1));
            }
        }
        for v in &p.vias {
            if ribbons {
                let mut q = sheet(0.0, &[], 100);
                (q.axis, q.at) = (1, v[1] * MM);
                // As wide as the pad, where that is less: two edges nearly
                // in line are one to the mesh.
                let half = HOLE.min(CHIPS[self.ask.chip].wide / 2.0);
                let (a, b) = ((v[0] - half) * MM, (v[0] + half) * MM);
                q.poly = vec![[a, 0.0], [b, 0.0], [b, s.h * MM], [a, s.h * MM]];
                sheets.push(q);
            } else {
                solids.push(Solid {
                    shape: Shape::Cyl {
                        axis: 2,
                        c: v.map(|v| v * MM),
                        r: HOLE / 2.0 * MM,
                        lo: 0.0,
                        hi: s.h * MM,
                    },
                    fill: Fill::Pec { net: 100 },
                });
            }
        }
        let h = self.w0 / 2.0;
        let mut lumped: Vec<Lumped> = (p.ports.iter().enumerate())
            .map(|(i, at)| Lumped {
                film: false,
                name: format!("P{}", i + 1),
                axis: 0,
                z: at[0] * MM,
                lo: [-h * MM, 0.0],
                hi: [h * MM, s.h * MM],
                dir: 1,
                r: self.ask.z0,
            })
            .collect();
        lumped.extend(self.parts.iter().map(|q| Lumped {
            film: false,
            name: q.name.clone(),
            axis: 2,
            z: s.h * MM,
            lo: [q.gap[0] * MM, q.gap[1] * MM],
            hi: [q.gap[2] * MM, q.gap[3] * MM],
            dir: usize::from(q.upright),
            r: self.ask.z0,
        }));
        let air = 4.0 * s.h.max(1.0);
        let side = Wall::Radiation;
        Model {
            spec_ghz: None,
            lo: [(f[0] - air) * MM, (f[1] - air) * MM, 0.0],
            hi: [
                (f[2] + air) * MM,
                (f[3] + air) * MM,
                (s.h + (10.0 * s.h).max(8.0)) * MM,
            ],
            walls: [side, side, side, side, Wall::Pec, side],
            er: 1.0,
            solids,
            sheets,
            ports: Vec::new(),
            copper: Some(Copper {
                rough_um: s.rough,
                sigma: crate::filter_line::COPPER,
                walls: [false, false, false, false, true, false],
            }),
            lumped,
        }
    }

    pub fn setup(&self, unknowns: usize) -> crate::fem3d::Setup {
        let f0 = self.ask.f0;
        crate::fem3d::Setup {
            start: (unknowns > 0).then(|| self.model().every_edge(2.0 * f0, unknowns)),
            f_adapt: 2.0 * f0,
            sweep: (1..=62).map(|i| 0.05 * f64::from(i) * f0).collect(),
            max_unknowns: unknowns,
            max_passes: 10,
            z_ref: Some(self.ask.z0),
            order: 2,
            delta_s: 0.01,
            loads: self.loads(2.0 * f0),
            ..Default::default()
        }
    }

    /// A 3D solve's S between ports and parts. The copper alone changes
    /// slowly with frequency, so it is taken on finer steps between.
    pub fn raw(&self, sol: &crate::fem3d::Solution) -> Raw {
        let mut o = Raw::new();
        for w in 1..sol.f.len() {
            for k in 0..5 {
                let t = f64::from(k) / 5.0;
                let f = sol.f[w - 1] + (sol.f[w] - sol.f[w - 1]) * t;
                let s = (sol.s[w - 1].iter().zip(&sol.s[w]))
                    .map(|(a, b)| *a * c(1.0 - t, 0.0) + *b * c(t, 0.0))
                    .collect();
                o.push((f, s));
            }
        }
        if let (Some(f), Some(s)) = (sol.f.last(), sol.s.last()) {
            o.push((*f, s.clone()));
        }
        o
    }

    /// The HFSS script: every part in it, two ports.
    pub fn script(&self, name: &str, unknowns: usize) -> crate::hfss::Export {
        let mut setup = self.setup(unknowns);
        setup.loads.clear();
        setup.also = vec![self.ask.f0];
        setup.sweep = (1..=310)
            .map(|i| 0.01 * f64::from(i) * self.ask.f0)
            .collect();
        let rlc = (self.parts.iter())
            .map(|p| {
                let real = (self.kit.as_ref())
                    .and_then(|k| k.rlc(p.what, p.value, self.ask.f0))
                    .map(|v| v.map(round));
                (p, real)
            })
            .map(|(p, real)| match p.what {
                w if real.is_some() => (real.unwrap_or_default(), w != What::C),
                What::R => ([p.value, 0.0, 0.0], true),
                What::L => ([round(p.loss(&self.ask)), p.value, self.ask.cp], true),
                What::C => ([round(p.loss(&self.ask)), self.ask.esl, p.value], false),
            })
            .collect();
        let opt = crate::hfss::Options {
            name: name.into(),
            parts: self.parts.len(),
            rlc,
            ..Default::default()
        };
        crate::hfss::script_with(
            &self.real(),
            &setup,
            "Trace: reflectionless band-pass",
            &opt,
        )
    }

    /// S as a .s2p file.
    pub fn touchstone(&self, of: &[(f64, S)]) -> String {
        use std::fmt::Write;
        let mut o = format!(
            "! Reflectionless band-pass designed in Trace\n# GHz S RI R {}\n",
            self.ask.z0
        );
        for (f, s) in of {
            let g = |v: c64| format!(" {:.7} {:.7}", v.re, v.im);
            let _ = writeln!(o, "{f:.6}{}{}{}{}", g(s[0]), g(s[1]), g(s[1]), g(s[2]));
        }
        o
    }

    /// A board of its own.
    pub fn to_board(&self) -> crate::Board {
        use crate::{LayerRef, Length, Pad, Point};
        let mm = Length::from_mm;
        let p = self.plan();
        let nets = islands(&p.top);
        let ch = &CHIPS[self.ask.chip];
        let mut b = crate::divider::bare_board(&self.ask.sub, &p.frame);
        let most = nets.iter().copied().max().unwrap_or(0);
        // An island with a via in it is ground.
        let inside = |r: &Rect, q: [f64; 2]| {
            r[0] - 1e-6 <= q[0] && q[0] <= r[2] + 1e-6 && r[1] - 1e-6 <= q[1] && q[1] <= r[3] + 1e-6
        };
        let mut number = Vec::new();
        for k in 0..=most {
            let own = |q: [f64; 2]| {
                p.top
                    .iter()
                    .zip(&nets)
                    .any(|(r, n)| *n == k && inside(r, q))
            };
            if p.vias.iter().any(|v| own(*v)) {
                number.push(0);
                continue;
            }
            let name = match (own(p.ports[0]), own(p.ports[1])) {
                (true, _) => "IN".to_string(),
                (_, true) => "OUT".into(),
                _ => format!("N{k}"),
            };
            b.nets.push(crate::Net {
                name,
                ..Default::default()
            });
            number.push(b.nets.len() as u32 - 1);
        }
        for k in 0..=most {
            for ring in outlines(&p.top, &nets, k) {
                crate::divider::area(&mut b, 0, number[k as usize], vec![ring]);
            }
        }
        crate::divider::area(&mut b, 1, 0, vec![corners(&p.frame)]);
        for v in &p.vias {
            crate::divider::via(&mut b, *v, HOLE, ch.wide.min(0.55));
        }
        for q in &self.parts {
            let g = q.gap;
            let mid = [(g[0] + g[2]) / 2.0, (g[1] + g[3]) / 2.0];
            let d = (ch.gap + ch.pad) / 2.0;
            b.components.push(crate::Component {
                designator: q.name.clone(),
                footprint: format!("{}_{}", &q.name[..1], ch.name),
                library_ref: None,
                x: mm(mid[0]),
                y: mm(mid[1]),
                rotation_deg: if q.upright { 90.0 } else { 0.0 },
                side: crate::Side::Top,
                sheet: None,
                params: [("Value".to_string(), format!("{}{}", q.value, q.unit()))].into(),
                locked: false,
            });
            for (k, s) in [("1", -1.0), ("2", 1.0)] {
                let at = if q.upright {
                    [mid[0], mid[1] + s * d]
                } else {
                    [mid[0] + s * d, mid[1]]
                };
                let net = (p.top.iter().zip(&nets))
                    .find(|(r, _)| inside(r, at))
                    .map(|(_, n)| number[*n as usize]);
                let (sx, sy) = if q.upright {
                    (ch.wide, ch.pad)
                } else {
                    (ch.pad, ch.wide)
                };
                b.geometry.pads.push(Pad {
                    layer: LayerRef::Copper(0),
                    net,
                    component: Some(b.components.len() as u32 - 1),
                    name: k.into(),
                    at: Point {
                        x: mm(at[0]),
                        y: mm(at[1]),
                    },
                    size_x: mm(sx),
                    size_y: mm(sy),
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

fn round(v: f64) -> f64 {
    (v * 1e4).round() / 1e4
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::divider::size;

    fn round_one() -> Ask {
        Ask {
            flat: false,
            sections: 3,
            ..Default::default()
        }
    }

    #[test]
    fn a_flat_top() {
        for n in [1, 2] {
            let a = Ask {
                sections: n,
                ..Default::default()
            };
            let m = design(&a).unwrap();
            let s = m.alone();
            let [back, loss, lo, hi] = m.worst(&s);
            let [ripple, far] = m.flatness(&s);
            assert!(back < -20.0 && loss < 0.6 * n as f64, "{back} {loss}");
            assert!(ripple < 0.6 && far < -13.5 * n as f64, "{ripple} {far}");
            assert!((hi - lo - a.band).abs() < 0.08, "{lo} {hi}");
            let b = m.to_board();
            assert_eq!(b.components.len(), 14 * n);
            assert!(b.geometry.pads.iter().all(|p| p.net.is_some()));
            // Ground, the ports and what is between cells, and by cell the
            // two posts, the middle, and three between an L and its C.
            assert_eq!(b.nets.len(), 1 + (n + 1) + 6 * n);
        }
    }

    #[test]
    fn bodies_lie_apart() {
        // Every size and both kinds: no two parts over each other.
        for (chip, body) in [(0, [1.19, 0.64]), (1, [1.8, 1.12]), (2, [2.29, 1.73])] {
            for flat in [true, false] {
                let m = design(&Ask {
                    chip,
                    flat,
                    ..Default::default()
                })
                .unwrap();
                let at: Vec<([f64; 2], [f64; 2])> = (m.parts.iter())
                    .map(|p| {
                        let g = p.gap;
                        let mid = [(g[0] + g[2]) / 2.0, (g[1] + g[3]) / 2.0];
                        let k = usize::from(p.upright);
                        (mid, [body[k], body[1 - k]])
                    })
                    .collect();
                for i in 0..at.len() {
                    for j in 0..i {
                        let off = (0..2).any(|k| {
                            let need = (at[i].1[k] + at[j].1[k]) / 2.0;
                            (at[i].0[k] - at[j].0[k]).abs() > need + 0.1
                        });
                        let (a, b) = (&m.parts[i].name, &m.parts[j].name);
                        assert!(off, "{chip} {flat}: {a} {b}");
                    }
                }
            }
        }
    }

    #[test]
    fn nothing_comes_back() {
        // Perfect parts of exactly the right value: matched everywhere.
        let mut a = Ask {
            ql: 1e9,
            qc: 1e9,
            esl: 0.0,
            cp: 0.0,
            ..round_one()
        };
        a.sections = 2;
        let mut m = design(&a).unwrap();
        let w = 2.0 * PI * 1e9;
        let q = a.f0 / a.band * (2f64.sqrt() - 1.0).sqrt();
        for p in m.parts.chunks_mut(6) {
            p[0].value = 50.0;
            p[1].value = 50.0;
            p[2].value = 50.0 * q / w * 1e9;
            p[3].value = 1e12 / (w * 50.0 * q);
            p[4].value = 50.0 / (q * w) * 1e9;
            p[5].value = q / (w * 50.0) * 1e12;
        }
        for f in [0.05, 0.5, 0.95, 1.3, 7.0] {
            let s = m.s(f);
            assert!(size(s[0]) < 1e-6 && size(s[2]) < 1e-6, "{f}");
        }
        // 3 dB down at the band's edges, geometrically about the middle.
        let half = Ask::default().band / 2.0;
        let hi = (1.0 + half * half).sqrt() + half;
        for f in [hi, 1.0 / hi] {
            assert!((size(m.s(f)[1]).powi(2) - 0.5).abs() < 1e-6, "{f}");
        }
    }

    #[test]
    fn with_parts_there_are() {
        let m = design(&round_one()).unwrap();
        let [back, loss, lo, hi] = m.worst(&m.alone());
        assert!(back < -18.0 && loss < 1.6, "{back} {loss}");
        assert!(
            lo < 1.0 && hi > 1.0 && (hi - lo - m.ask.band).abs() < 0.06,
            "{lo} {hi}"
        );
    }

    #[test]
    fn its_board() {
        let m = design(&round_one()).unwrap();
        let b = m.to_board();
        assert_eq!(b.components.len(), 18);
        assert!(b.geometry.pads.iter().all(|p| p.net.is_some()));
        // IN, OUT, ground, two posts, and each section's bridge and middle.
        assert_eq!(b.nets.len(), 3 + 2 + 6);
        assert_eq!(m.model().lumped.len(), 20);
        // HFSS's own word: at any other the capacitors were in parallel
        // with what they are in series with, and shorts.
        let t = m.script("x", 100_000).script;
        assert_eq!(t.matches("\"Serial\"").count(), 6);
        assert!(!t.contains("\"Series\""));
    }
}
