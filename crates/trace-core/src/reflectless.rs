//! A band-pass that sends nothing back: what it does not pass ends in its
//! own resistors, at both ports and at every frequency.
//!
//! The constant-resistance bridged T: two resistors of the ports'
//! impedance in a row, a series L-C bridging both, and from their middle a
//! parallel L-C to ground that is its dual (Z1 Z2 = Z0²). Such a section
//! is matched whatever the frequency and passes 1 / (1 + Z1 / Z0), so any
//! number of them follow each other without seeing one another.

use crate::coupler::db;
use crate::divider::{c, corners, islands, outlines, simplex, CHIPS};
use crate::fem3d::terminate;
use crate::filter_copper::Rect;
use crate::filter_line::Sub;
use faer::c64;
use std::f64::consts::PI;

const MM: f64 = 1e-3;
const HOLE: f64 = 0.3;

/// From a section's middle to its shunt parts': their outer sides in line
/// with the next pads (0.02 mm off it, the mesh had one edge for two),
/// where they fit so.
fn aside(ch: &crate::divider::Chip) -> f64 {
    (ch.gap + (ch.pad - ch.wide) / 2.0).max((ch.wide + 0.3) / 2.0)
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
            sections: 3,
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
    /// By section: two resistors, the bridge's L and C, the shunt's.
    pub parts: Vec<Part>,
    /// Width of the ports' lines, mm.
    pub w0: f64,
}

/// The copper, as `divider::Plan`.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub frame: Rect,
    pub top: Vec<Rect>,
    pub vias: Vec<[f64; 2]>,
    pub ports: [[f64; 2]; 2],
}

/// The nearest value of the E24 row.
fn near(v: f64) -> f64 {
    crate::divider::e24(v)
}

pub fn design(ask: &Ask) -> Result<Made, String> {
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
    let (pitch, row) = (ch.gap + ch.pad, ch.wide + 0.4);
    let mut parts = Vec::new();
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
                x + ch.pad / 2.0,
                y - ch.wide / 2.0,
                x + ch.pad / 2.0 + ch.gap,
                y + ch.wide / 2.0,
            ]
        };
        put("R", What::R, near(a.z0), across(x, 0.0), false);
        put("R", What::R, near(a.z0), across(x + pitch, 0.0), false);
        put(
            "L",
            What::L,
            near(a.z0 * q / w * 1e9),
            across(x, row),
            false,
        );
        put(
            "C",
            What::C,
            near(1e12 / (w * a.z0 * q)),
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
            put(k, what, near(v), gap, true);
        }
    }
    Ok(Made {
        ask: *a,
        parts,
        w0: (w0 * 100.0).round() / 100.0,
    })
}

impl Part {
    /// Impedance at `f` GHz, with the losses of its kind.
    fn z(&self, f: f64, a: &Ask) -> c64 {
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
    /// S from the parts alone, no copper between them.
    pub fn s(&self, f: f64) -> S {
        let a = &self.ask;
        let one = c(1.0, 0.0);
        let mut m = [one, c(0.0, 0.0), c(0.0, 0.0), one];
        for p in self.parts.chunks(6) {
            let z: Vec<c64> = p.iter().map(|p| p.z(f, a)).collect();
            // Bridge across a T: admittances add.
            let bridge = one / (z[2] + z[3]);
            let shunt = z[4] * z[5] / (z[4] + z[5]);
            let d = z[0] * z[1] + (z[0] + z[1]) * shunt;
            let y11 = (z[1] + shunt) / d + bridge;
            let y22 = (z[0] + shunt) / d + bridge;
            let y21 = -(shunt / d) - bridge;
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
                let z = p.z(f, &self.ask);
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

    /// The parts' values for the copper as solved: tuned, then each taken
    /// to a value there is, and those gone over again.
    pub fn fitted(&self, raw: &Raw) -> Made {
        let a = &self.ask;
        let raw: Raw = (raw.iter())
            .filter(|(f, _)| (0.09 * a.f0..=3.01 * a.f0).contains(f))
            .cloned()
            .collect();
        // Sections mirror each other: one value for a part and its image.
        let n = a.sections;
        let kinds = |k: usize| -> (usize, usize) {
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
        let cost = |v: &[f64]| {
            let m = put(v);
            m.miss(&m.filled(&raw))
        };
        let from: Vec<f64> = (groups.iter())
            .map(|g| self.parts[g.0 * 6 + g.1].value)
            .collect();
        let exp = |x: &[f64]| x.iter().map(|v| v.exp()).collect::<Vec<f64>>();
        let mut x: Vec<f64> = from.iter().map(|v| v.ln()).collect();
        for step in [0.3, -0.2, 0.15, -0.1, 0.05, 0.03] {
            x = simplex(&|x: &[f64]| cost(&exp(x)), x, step, 1500);
        }
        let mut v: Vec<f64> = exp(&x).into_iter().map(near).collect();
        let mut best = cost(&v);
        for _ in 0..4 {
            let was = best;
            for i in 0..v.len() {
                for k in [0.91, 1.1, 0.83, 1.2, 0.7, 1.4] {
                    let mut t = v.clone();
                    t[i] = near(t[i] * k);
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
                        (t[i], t[j]) = (near(t[i] * k), near(t[j] * l));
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
                format!("{} {}", p.value, p.unit()),
            ));
        }
        v
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut v = vec![
            "What is rejected ends in the resistors, most of it in the first section's: keep the power within their rating.".to_string(),
        ];
        let least = |w: What| {
            (self.parts.iter().filter(|p| p.what == w)).fold(f64::MAX, |m, p| m.min(p.value))
        };
        if least(What::L) < 0.8 || least(What::C) < 0.4 {
            v.push("Its smallest parts are of the order of the pads' own inductance and capacitance: check it in 3D and tune the parts there, or lower the frequency.".into());
        }
        v
    }

    pub fn plan(&self) -> Plan {
        let a = &self.ask;
        let ch = &CHIPS[a.chip];
        let (pitch, row) = (ch.gap + ch.pad, ch.wide + 0.4);
        let (p, w) = (ch.pad / 2.0, ch.wide / 2.0);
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
        self.build(true)
    }

    /// As it is made, its vias round.
    pub fn real(&self) -> crate::fem3d::Model {
        self.build(false)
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
            .map(|p| match p.what {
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

    #[test]
    fn nothing_comes_back() {
        // Perfect parts of exactly the right value: matched everywhere.
        let mut a = Ask {
            ql: 1e9,
            qc: 1e9,
            esl: 0.0,
            cp: 0.0,
            ..Default::default()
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
        let m = design(&Ask::default()).unwrap();
        let [back, loss, lo, hi] = m.worst(&m.alone());
        assert!(back < -18.0 && loss < 1.6, "{back} {loss}");
        assert!(
            lo < 1.0 && hi > 1.0 && (hi - lo - m.ask.band).abs() < 0.06,
            "{lo} {hi}"
        );
    }

    #[test]
    fn its_board() {
        let m = design(&Ask::default()).unwrap();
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
