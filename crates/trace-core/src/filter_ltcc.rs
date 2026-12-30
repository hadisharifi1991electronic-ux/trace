//! Band-pass filters of coils and capacitors inside a ceramic chip (LTCC):
//! layers of tape fired together, silver printed between them. A capacitor
//! is plates one over the other, a coil a strip that winds from layer to
//! layer through vias.

use crate::filter::Band;
use crate::filter_copper::descend;
use crate::filter_sss::{times, to_s, M};
use faer::c64;
use std::f64::consts::PI;

const E0: f64 = 8.854_187_8e-12;
const MU0: f64 = 4e-7 * PI;

fn c(re: f64, im: f64) -> c64 {
    c64::new(re, im)
}

/// The tape and what is printed on it, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tape {
    pub er: f64,
    pub tand: f64,
    /// Between a capacitor's plates, fired.
    pub thin: f64,
    /// Between a coil's turns, fired.
    pub thick: f64,
    /// A coil's strip.
    pub strip: f64,
    /// Inside of the chip a coil or a plate may take, along and across.
    pub room: [f64; 2],
}

impl Default for Tape {
    fn default() -> Tape {
        Tape {
            er: 7.8,
            tand: 0.003,
            thin: 0.025,
            thick: 0.05,
            strip: 0.12,
            room: [0.55, 1.0],
        }
    }
}

/// A coil: turns wound over a rectangle (the strip's middle), mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coil {
    pub nh: f64,
    pub turns: f64,
    pub size: [f64; 2],
    /// What it loses at 1 GHz, ohm (skin effect: grows with the root).
    pub ohm: f64,
}

/// A capacitor of `plates` plates, each so large, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plates {
    pub pf: f64,
    pub plates: usize,
    pub size: [f64; 2],
}

/// Mutual inductance of two like filaments side by side, `l` long and `d`
/// apart, mm; nH.
fn beside(l: f64, d: f64) -> f64 {
    let q = l / d;
    0.2 * l * ((q + (1.0 + q * q).sqrt()).ln() - (1.0 + 1.0 / (q * q)).sqrt() + 1.0 / q)
}

/// Inductance between two rectangles one over the other, `h` apart, nH.
fn loops(s: [f64; 2], h: f64) -> f64 {
    let [a, b] = s;
    2.0 * (beside(a, h) - beside(a, h.hypot(b)) + beside(b, h) - beside(b, h.hypot(a)))
}

impl Tape {
    /// Inductance of `n` turns, nH.
    fn wound(&self, n: usize, s: [f64; 2]) -> f64 {
        // (A flat strip is a filament of 0.2235 of its width.)
        let own = loops(s, 0.2235 * (self.strip + 0.01));
        let mut l = n as f64 * own;
        for k in 1..n {
            l += 2.0 * (n - k) as f64 * loops(s, self.thick * k as f64);
        }
        l
    }

    /// The coil of `nh`: as few turns as the room allows, then the rectangle
    /// made smaller to the very value.
    pub fn coil(&self, nh: f64) -> Option<Coil> {
        const SILVER: f64 = 4.5e7;
        let full = self.room.map(|r| r - self.strip);
        let n = (1..=12).find(|n| self.wound(*n, full) >= nh)?;
        let (mut lo, mut hi) = (0.05, 1.0);
        for _ in 0..40 {
            let k = (lo + hi) / 2.0;
            if self.wound(n, full.map(|v| v * k)) < nh {
                lo = k;
            } else {
                hi = k;
            }
        }
        let size = full.map(|v| v * hi);
        let rs = (PI * 1e9 * MU0 / SILVER).sqrt();
        let long = 2.0 * (size[0] + size[1]) * n as f64;
        // (Current on both faces, crowded to the edges and by the turns
        // beside.)
        let crowd = 1.6 + 0.25 * (n as f64 - 1.0);
        Some(Coil {
            nh,
            turns: n as f64,
            size,
            ohm: rs * long / (2.0 * self.strip) * crowd,
        })
    }

    /// The plates of `pf`.
    pub fn plates(&self, pf: f64) -> Option<Plates> {
        let one = |k: f64| {
            // (The field bulges out half a layer's thickness around.)
            let s = self.room.map(|r| r * k + self.thin);
            E0 * self.er * s[0] * s[1] / self.thin * 1e9
        };
        let gaps = (1..=12).find(|g| *g as f64 * one(1.0) >= pf)?;
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..40 {
            let k = (lo + hi) / 2.0;
            if gaps as f64 * one(k) < pf {
                lo = k;
            } else {
                hi = k;
            }
        }
        Some(Plates {
            pf,
            plates: gaps + 1,
            size: self.room.map(|r| r * hi),
        })
    }

    /// Between two neighbouring turns, pF.
    fn between_turns(&self, coil: &Coil) -> f64 {
        let long = 2.0 * (coil.size[0] + coil.size[1]);
        E0 * self.er * long * (self.strip + self.thick) / self.thick * 1e9
    }

    /// What a coil's own turns put across it, pF.
    fn own(&self, coil: &Coil) -> f64 {
        if coil.turns < 2.0 {
            0.02
        } else {
            self.between_turns(coil) / (coil.turns * coil.turns) * (coil.turns - 1.0)
        }
    }
}

/// One resonator of the ladder, nH and pF. In line: the capacitor, then the
/// coil with `across` beside it. To ground: all side by side, the coil with
/// `under` in line to ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stage {
    pub ground: bool,
    pub nh: f64,
    pub pf: f64,
    /// Capacitance across a coil in line: a notch where they resonate.
    pub across: f64,
    /// Capacitance between a coil to ground and the ground (0: none): a
    /// notch under the band.
    pub under: f64,
}

#[derive(Clone, Debug)]
pub struct Ltcc {
    pub band: Band,
    pub z0: f64,
    pub tape: Tape,
    /// Notches under and over the band, GHz (0: none asked for).
    pub notch: [f64; 2],
    pub stages: Vec<Stage>,
    pub coils: Vec<Coil>,
    pub plates: Vec<Plates>,
    /// Plates across the coils in line, beyond what their turns have, and
    /// those under the coils to ground.
    pub more: Vec<Option<Plates>>,
    pub miss: f64,
}

impl Ltcc {
    pub fn design(band: Band, z0: f64, tape: Tape, notch: [f64; 2]) -> Result<Ltcc, String> {
        if !(band.lo > 0.0 && band.hi > band.lo && z0 > 0.0) {
            return Err("The band's upper edge must lie over its lower one.".into());
        }
        if band.fbw() < 0.2 {
            return Err("Coils in a chip have too little Q for a band under a fifth wide.".into());
        }
        let [under, over] = notch;
        if (over != 0.0 && over < 1.03 * band.hi) || under > 0.97 * band.lo {
            return Err("The notches must lie one under and one over the band.".into());
        }
        let n = band.order.max(3) | 1;
        let band = Band { order: n, ..band };
        let (g, w, k) = (band.shape.g(n), 2e9 * PI * band.f0(), band.fbw());
        let stages: Vec<Stage> = (0..n)
            .map(|i| {
                let q = g[i + 1];
                if i % 2 == 0 {
                    Stage {
                        ground: true,
                        nh: k * z0 / (q * w) * 1e9,
                        pf: q / (k * z0 * w) * 1e12,
                        across: 0.0,
                        under: 0.0,
                    }
                } else {
                    Stage {
                        ground: false,
                        nh: q * z0 / (k * w) * 1e9,
                        pf: k / (q * z0 * w) * 1e12,
                        across: 0.0,
                        under: 0.0,
                    }
                }
            })
            .collect();
        let mut p = Ltcc {
            band,
            z0,
            tape,
            notch,
            stages,
            coils: Vec::new(),
            plates: Vec::new(),
            more: Vec::new(),
            miss: 0.0,
        };
        // The notches come in from far, the coils making up for each step
        // (put where they belong at once, the tuning lost the band); and the
        // coils' own capacitance follows from their sizes, which follow from
        // the values.
        let f0 = band.f0();
        let take = |at: [f64; 2]| {
            let q = |f: f64| (f / f0).powi(2);
            [
                1.0 / (1.0 - q(at[0])),
                if at[1] > 0.0 {
                    1.0 - 1.0 / q(at[1])
                } else {
                    1.0
                },
            ]
        };
        let mut was = [1.0; 2];
        for k in [0.4, 0.55, 0.7, 0.8, 0.9, 1.0, 1.0] {
            p.notch = [under * k, over / k];
            let now = take(p.notch);
            for (i, s) in p.stages.iter_mut().enumerate() {
                if i == 0 || i == n - 1 {
                    s.nh *= now[0] / was[0];
                } else if !s.ground {
                    s.nh *= now[1] / was[1];
                }
            }
            was = now;
            p.build(false)?;
            p.tune();
        }
        p.build(true)?;
        if !p.miss.is_finite() {
            return Err("No values found for this filter.".into());
        }
        Ok(p)
    }

    /// Coils and plates of the present values. (On the way to them a notch
    /// may need plates too large: no matter until the last.)
    fn build(&mut self, last_time: bool) -> Result<(), String> {
        let t = self.tape;
        let big =
            "A part is too large for the chip: give it more room, thinner tape or another band.";
        self.coils = (self.stages.iter())
            .map(|s| t.coil(s.nh))
            .collect::<Option<_>>()
            .ok_or(big)?;
        let mut more = Vec::new();
        let last = self.stages.len() - 1;
        for (i, (s, q)) in self.stages.iter_mut().zip(&self.coils).enumerate() {
            let own = t.own(q);
            let mut add = None;
            s.across = own;
            if !s.ground && self.notch[1] > 0.0 {
                let need = 1e21 / ((2e9 * PI * self.notch[1]).powi(2) * s.nh);
                if need > own + 0.01 {
                    add = Some(t.plates(need - own).ok_or(big)?);
                    s.across = need;
                }
            }
            // (Under the end coils only: the others are smaller, and would need
            // far larger plates.)
            if (i == 0 || i == last) && self.notch[0] > 0.0 {
                s.under = 1e21 / ((2e9 * PI * self.notch[0]).powi(2) * s.nh);
                add = t.plates(s.under);
                if add.is_none() && last_time {
                    return Err(big.into());
                }
            }
            more.push(add);
        }
        self.more = more;
        self.plates = (self.stages.iter())
            .map(|s| t.plates((s.pf - if s.ground { s.across } else { 0.0 }).max(0.01)))
            .collect::<Option<_>>()
            .ok_or(big)?;
        Ok(())
    }

    /// S11 and S21 at `f` GHz.
    pub fn s(&self, f: f64, loss: bool) -> [c64; 2] {
        let w = 2e9 * PI * f;
        let one = c(1.0, 0.0);
        let mut m: M = [one, c(0.0, 0.0), c(0.0, 0.0), one];
        let tan = if loss { self.tape.tand } else { 0.0 };
        for (s, q) in self.stages.iter().zip(&self.coils) {
            let cap = |pf: f64| c(w * pf * 1e-12 * tan, w * pf * 1e-12);
            // (Never nothing: at its notch a trap without loss is a short.)
            let r = if loss { q.ohm * f.sqrt() } else { 0.0 }.max(1e-6);
            let mut z = c(r, w * s.nh * 1e-9);
            if s.under > 0.0 {
                z += one / cap(s.under);
            }
            let coil = one / z;
            m = times(
                m,
                if s.ground {
                    [one, c(0.0, 0.0), coil + cap(s.pf), one]
                } else {
                    let z = one / (coil + cap(s.across)) + one / cap(s.pf);
                    [one, z, c(0.0, 0.0), one]
                },
            );
        }
        to_s(m, self.z0)
    }

    pub fn response(&self, f: &[f64]) -> Vec<[f64; 2]> {
        (f.iter())
            .map(|f| self.s(*f, true).map(|v| 20.0 * v.norm().max(1e-9).log10()))
            .collect()
    }

    pub fn ideal(&self, f: f64) -> [f64; 2] {
        let b = &self.band;
        let t = 10f64.powf(-b.shape.loss_db(b.order, b.to_low_pass(f)) / 10.0);
        [(1.0 - t).max(0.0).sqrt(), t.sqrt()]
    }

    fn tune(&mut self) {
        let b = self.band;
        let n = self.stages.len();
        let h = n.div_ceil(2);
        let base = self.clone();
        let set = |x: &[f64]| {
            let mut p = base.clone();
            for i in 0..n {
                let k = i.min(n - 1 - i);
                p.stages[i].nh *= x[k].exp();
                p.stages[i].pf *= x[h + k].exp();
                // The notches stay where they are.
                if p.stages[i].ground {
                    p.stages[i].under *= (-x[k]).exp();
                } else {
                    p.stages[i].across *= (-x[k]).exp();
                }
            }
            p
        };
        let f: Vec<f64> = (0..=60)
            .map(|i| b.lo * (b.hi / b.lo).powf(f64::from(i) / 60.0))
            .collect();
        let out: Vec<f64> = (1..=14)
            .flat_map(|i| {
                let k = 1.0 + 0.05 * f64::from(i);
                [b.lo / k, b.hi * k]
            })
            .collect();
        let want: Vec<f64> = out.iter().map(|f| self.ideal(*f)[1]).collect();
        let most = self.ideal(b.lo)[0].max(0.03);
        let off = |x: &[f64]| -> Vec<f64> {
            let p = set(x);
            let mut r: Vec<f64> = (f.iter())
                .map(|f| (p.s(*f, false)[0].norm() / most).powi(2) * 0.3)
                .collect();
            // (A notch may make a skirt steeper than asked, not flatter.)
            r.extend((out.iter().zip(&want)).map(|(f, w)| {
                let d = p.s(*f, false)[1].norm() - w;
                if d > 0.0 {
                    8.0 * d
                } else {
                    0.2 * d
                }
            }));
            r
        };
        let (x, _) = descend(vec![0.0; 2 * h], off, |_| 0.1, 80);
        let mut p = set(&x);
        p.miss = (f.iter())
            .map(|f| (p.s(*f, false)[0].norm() - most).max(0.0))
            .fold(0.0, f64::max);
        *self = p;
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut v = vec![
            "Each part's size is worked out alone: solve the chip's own layout in 3D before it is made, parts so near each other couple.".to_string(),
        ];
        if self.miss > 0.08 {
            v.push("The best values still reflect more than asked.".into());
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::Shape;

    #[test]
    fn parts_have_their_values() {
        // A square loop of a round wire 0.2 mm thick, 10 mm a side:
        // 2 mu0 a / pi (ln(a / r) - 0.774) without the skin's inside.
        let want = 0.8 * 10.0 * ((10.0f64 / 0.1).ln() - 0.774);
        assert!((loops([10.0, 10.0], 0.1) / want - 1.0).abs() < 0.01);
        let t = Tape::default();
        let q = t.coil(5.0).unwrap();
        assert!((t.wound(q.turns as usize, q.size) - 5.0).abs() < 1e-3);
        let p = t.plates(2.0).unwrap();
        assert!(p.plates >= 2 && p.size[0] <= t.room[0]);
    }

    #[test]
    fn a_chip_passes_its_band() {
        let b = Band {
            shape: Shape::Chebyshev(0.1),
            order: 5,
            lo: 0.9,
            hi: 2.35,
        };
        let p = Ltcc::design(b, 50.0, Tape::default(), [0.6, 3.0]).unwrap();
        for i in 0..=20 {
            let f = 0.95 + 1.33 * f64::from(i) / 20.0;
            assert!(p.s(f, false)[0].norm() < 0.33, "{f}");
        }
        assert!(p.s(3.0, false)[1].norm() < 0.01);
        assert!(p.s(0.6, false)[1].norm() < 0.01);
        // At each trap's own notch, wherever rounding puts it.
        for k in -40..=40 {
            let f = 0.6 * (1.0 + f64::from(k) * f64::EPSILON);
            assert!(p.s(f, false)[1].norm() < 0.01);
        }
    }

    /// `LO= HI= N= RIPPLE= NOTCH=`
    #[test]
    #[ignore]
    fn print_one() {
        let v = |k: &str, d: f64| std::env::var(k).map_or(d, |t| t.parse().unwrap());
        let b = Band {
            shape: Shape::Chebyshev(v("RIPPLE", 0.1)),
            order: v("N", 5.0) as usize,
            lo: v("LO", 0.9),
            hi: v("HI", 2.35),
        };
        let p = Ltcc::design(b, 50.0, Tape::default(), [v("UNDER", 0.6), v("NOTCH", 2.9)]).unwrap();
        for i in 0..p.stages.len() {
            println!(
                "{:.3?}\n   {:.3?} {:.3?} {:.3?}",
                p.stages[i], p.coils[i], p.plates[i], p.more[i]
            );
        }
        for f in [
            0.1, 0.3, 0.5, 0.7, 0.77, 0.8, 0.85, 0.9, 0.95, 1.2, 1.5, 1.8, 2.0, 2.2, 2.3, 2.4, 2.5,
            2.7, 3.0, 3.3, 4.0, 5.0,
        ] {
            let r = p.response(&[f])[0];
            println!("{f:6.3} S21 {:7.2} S11 {:7.2}", r[1], r[0]);
        }
    }
}
