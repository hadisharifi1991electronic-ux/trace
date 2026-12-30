//! Filters of ceramic coaxial resonators: blocks of dense ceramic, silvered
//! outside and in the hole along them, a quarter wave long and grounded at
//! one end, joined at the other by small capacitors in line.

use crate::filter::{Band, Shape};
use crate::filter_copper::{cost, descend};
use faer::c64;
use std::f64::consts::PI;

const C0: f64 = 299_792_458.0;

fn c(re: f64, im: f64) -> c64 {
    c64::new(re, im)
}

/// The ceramics such blocks are made of: dielectric constant, loss tangent
/// at 1 GHz (it grows with frequency), and the band each suits, GHz.
pub const CERAMICS: [(f64, f64, f64, f64); 4] = [
    (90.0, 2.5e-4, 0.3, 1.2),
    (37.0, 1.0e-4, 0.8, 3.0),
    (21.0, 0.6e-4, 1.5, 5.0),
    (10.5, 0.6e-4, 3.0, 8.0),
];

/// The sides blocks are sold with, mm.
pub const SIDES: [f64; 6] = [2.0, 3.0, 4.0, 6.0, 8.0, 12.0];

/// One kind of block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub er: f64,
    /// Loss tangent at 1 GHz, growing with frequency.
    pub tand: f64,
    /// Side of the square section, mm.
    pub side: f64,
    /// The hole along it, mm.
    pub hole: f64,
    /// Q of the chip capacitors at 1 GHz, falling with frequency.
    pub qc: f64,
}

impl Block {
    /// The usual one for `f0` GHz.
    pub fn new(f0: f64) -> Block {
        let (er, tand, ..) = (CERAMICS.iter().copied())
            .find(|m| f0 < (m.2 * m.3).sqrt() * 1.6)
            .unwrap_or(CERAMICS[3]);
        // (Not so thick that the block carries other modes, or that it is
        // hardly longer than wide.)
        let long = C0 / (4e6 * f0 * er.sqrt());
        let side = (SIDES.iter().rev().copied())
            .find(|s| *s <= 0.55 * long)
            .unwrap_or(SIDES[0]);
        Block {
            er,
            tand,
            side,
            hole: (side / 3.6 * 20.0).round() / 20.0,
            qc: 600.0,
        }
    }

    /// Its impedance, ohm: a round wire in a square tube.
    pub fn impedance(&self) -> f64 {
        59.96 / self.er.sqrt() * (1.0787 * self.side / self.hole).ln()
    }

    /// Loss along it at `f` GHz, neper a metre: silver fired on ceramic (two
    /// thirds of solid silver's conductivity), and the ceramic.
    fn alpha(&self, f: f64, rough: f64) -> f64 {
        const SILVER: f64 = 4.1e7;
        let rs =
            (PI * f * 1e9 * 4e-7 * PI / SILVER).sqrt() * crate::sim::loss::rough(f * 1e9, rough);
        let r = rs * (1.0 / (PI * self.hole) + 1.0 / (4.0 * self.side)) * 1e3;
        r / (2.0 * self.impedance()) + PI * f * 1e9 * self.er.sqrt() / C0 * self.tand * f
    }

    /// Q of a block at `f` GHz.
    pub fn q(&self, f: f64, rough: f64) -> f64 {
        PI * f * 1e9 * self.er.sqrt() / C0 / self.alpha(f, rough)
    }

    /// Admittance at the open end of one `len` mm long.
    fn y(&self, len: f64, f: f64, loss: bool, rough: f64) -> c64 {
        let b = 2.0 * PI * f * 1e9 * self.er.sqrt() / C0 * len * 1e-3;
        let a = if loss {
            self.alpha(f, rough) * len * 1e-3
        } else {
            0.0
        };
        // coth(a + jb) over z.
        let (t, h) = (b.tan(), a.tanh());
        c(1.0, h * t) / c(h, t) * c(1.0 / self.impedance(), 0.0)
    }
}

#[derive(Clone, Debug)]
pub struct CoaxFilter {
    pub band: Band,
    pub z0: f64,
    pub block: Block,
    pub rough: f64,
    /// Each block, mm.
    pub len: Vec<f64>,
    /// The capacitors in line, port to port, pF: one more than the blocks.
    pub pf: Vec<f64>,
    /// How far the response is from the ideal one, rms (S as sizes).
    pub miss: f64,
}

impl CoaxFilter {
    pub fn design(band: Band, z0: f64, block: Block, rough: f64) -> Result<CoaxFilter, String> {
        if !(band.lo > 0.0 && band.hi > band.lo) {
            return Err("The band's upper edge must lie over its lower one.".into());
        }
        if band.fbw() > 0.25 {
            return Err(
                "Ceramic blocks joined by capacitors make bands up to about a quarter wide.".into(),
            );
        }
        if !(block.er >= 1.0 && block.side > block.hole && block.hole > 0.0 && z0 > 0.0) {
            return Err("The hole must be narrower than its block.".into());
        }
        if band.order < 2 {
            return Err("This filter needs two resonators at least.".into());
        }
        // Couplings as inverters: a capacitor in line, and as much less to
        // ground at both its ends, which shortens the blocks beside it.
        let (n, w, g) = (
            band.order,
            2.0 * PI * band.f0() * 1e9,
            band.shape.g(band.order),
        );
        let slope = PI / 4.0 / block.impedance();
        let k = band.fbw();
        let mut j: Vec<f64> = vec![(slope * k / (z0 * g[0] * g[1])).sqrt()];
        for i in 1..n {
            j.push(slope * k / (g[i] * g[i + 1]).sqrt());
        }
        j.push((slope * k / (z0 * g[n] * g[n + 1])).sqrt());
        let pf: Vec<f64> = (j.iter().enumerate())
            .map(|(i, j)| {
                let end = i == 0 || i == n;
                let b = if end {
                    j / (1.0 - (j * z0).powi(2)).max(0.05).sqrt()
                } else {
                    *j
                };
                b / w * 1e12
            })
            .collect();
        let quarter = C0 / (4e6 * band.f0() * block.er.sqrt());
        let len = (0..n)
            .map(|i| {
                let b = w * 1e-12 * (pf[i] + pf[i + 1]);
                quarter * (1.0 - 2.0 / PI * (b * block.impedance()).atan())
            })
            .collect();
        let mut p = CoaxFilter {
            band,
            z0,
            block,
            rough,
            len,
            pf,
            miss: 0.0,
        };
        p.tune();
        if !p.miss.is_finite() || p.len.iter().chain(&p.pf).any(|v| *v <= 0.0) {
            return Err("No values found for this filter.".into());
        }
        Ok(p)
    }

    /// The same from either end: only one half is free.
    fn turned(&self, x: &[f64]) -> CoaxFilter {
        let (n, mut p) = (self.len.len(), self.clone());
        let h = n.div_ceil(2);
        for i in 0..n {
            p.len[i] *= x[i.min(n - 1 - i)].exp();
        }
        for i in 0..=n {
            p.pf[i] *= x[h + i.min(n - i)].exp();
        }
        p
    }

    fn tune(&mut self) {
        let b = self.band;
        let (f0, w) = (b.f0(), b.hi - b.lo);
        let f: Vec<f64> = (0..81)
            .map(|i| f0 + w * (f64::from(i) - 40.0) / 40.0)
            .filter(|f| *f > 0.0)
            .collect();
        let want: Vec<[f64; 2]> = f.iter().map(|f| ideal(&b, *f)).collect();
        let off = |x: &[f64]| -> Vec<f64> {
            let p = self.turned(x);
            (f.iter().zip(&want))
                .flat_map(|(f, w)| {
                    let s = p.s(*f, false);
                    [s[0].norm() - w[0], s[1].norm() - w[1]]
                })
                .collect()
        };
        let n = self.len.len();
        let (m, h) = (n.div_ceil(2) + n / 2 + 1, n.div_ceil(2));
        let (x, r) = descend(
            vec![0.0; m],
            off,
            |k| if k < h { 0.3 * b.fbw() } else { 0.2 },
            80,
        );
        let miss = (cost(&r) / r.len() as f64).sqrt();
        // Capacitors in line tilt the skirts, which the band must not pay
        // for: then the least reflection in it, the skirts held loosely.
        let most = ideal(&b, b.lo)[0].max(0.03);
        let polish = |x: &[f64]| -> Vec<f64> {
            let p = self.turned(x);
            (f.iter().zip(&want))
                .map(|(f, w)| {
                    let s = p.s(*f, false);
                    if (b.lo..=b.hi).contains(f) {
                        (s[0].norm() / most).powi(2) * 0.3
                    } else {
                        s[1].norm() - w[1]
                    }
                })
                .collect()
        };
        let (x, _) = descend(x, polish, |k| if k < h { 0.1 * b.fbw() } else { 0.1 }, 60);
        *self = self.turned(&x);
        self.miss = miss;
    }

    /// S11 and S21 at `f` GHz.
    pub fn s(&self, f: f64, loss: bool) -> [c64; 2] {
        let w = 2.0 * PI * f * 1e9;
        let one = c(1.0, 0.0);
        let mut m = [one, c(0.0, 0.0), c(0.0, 0.0), one];
        for (i, pf) in self.pf.iter().enumerate() {
            let x = 1.0 / (w * pf * 1e-12);
            let z = c(if loss { x * f / self.block.qc } else { 0.0 }, -x);
            m = [m[0], m[0] * z + m[1], m[2], m[2] * z + m[3]];
            if let Some(l) = self.len.get(i) {
                let y = self.block.y(*l, f, loss, self.rough);
                m = [m[0] + m[1] * y, m[1], m[2] + m[3] * y, m[3]];
            }
        }
        let (b, cc) = (m[1] / c(self.z0, 0.0), m[2] * c(self.z0, 0.0));
        let d = m[0] + b + cc + m[3];
        [(m[0] + b - cc - m[3]) / d, c(2.0, 0.0) / d]
    }

    pub fn response(&self, f: &[f64]) -> Vec<[f64; 2]> {
        (f.iter())
            .map(|f| self.s(*f, true).map(|v| 20.0 * v.norm().max(1e-9).log10()))
            .collect()
    }

    /// Width and length of the row of blocks, mm.
    pub fn size(&self) -> [f64; 2] {
        let n = self.len.len() as f64;
        [
            n * self.block.side + (n - 1.0) * self.apart(),
            self.len.iter().copied().fold(0.0, f64::max),
        ]
    }

    /// From block to block, mm.
    pub fn apart(&self) -> f64 {
        0.1 * self.block.side
    }
}

/// The prototype's S11 and S21, as sizes.
fn ideal(b: &Band, f: f64) -> [f64; 2] {
    let t = 10f64.powf(-b.shape.loss_db(b.order, b.to_low_pass(f)) / 10.0);
    [(1.0 - t).max(0.0).sqrt(), t.sqrt()]
}

/// What the ceramic filter's band is asked to be, when none is given.
pub fn usual() -> Band {
    Band {
        shape: Shape::Chebyshev(0.05),
        order: 5,
        lo: 0.645,
        hi: 0.695,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The band is where it was asked; the next one is near three times the
    /// middle, lower as the capacitors load the blocks.
    #[test]
    fn a_ceramic_filter_meets_its_band() {
        let b = usual();
        let p = CoaxFilter::design(b, 50.0, Block::new(b.f0()), 0.0).unwrap();
        assert!(p.miss < 0.03, "{}", p.miss);
        for i in 0..=20 {
            let f = b.lo + (b.hi - b.lo) * f64::from(i) / 20.0;
            assert!(p.s(f, false)[0].norm() < 0.16, "{f}");
            let [r, t] = p.s(f, true).map(|v| v.norm());
            assert!(r * r + t * t < 1.0);
        }
        let near = |a: f64, z: f64| {
            (0..200).any(|i| p.s(a + (z - a) * f64::from(i) / 200.0, false)[1].norm() > 0.5)
        };
        assert!(!near(0.8, 1.5));
        assert!(near(1.6, 2.02));
    }
}

#[cfg(test)]
mod against {
    use super::*;

    /// `LO= HI= N= RIPPLE= F=0.6,0.7`: prints one.
    #[test]
    #[ignore]
    fn print_one() {
        let v = |k: &str, d: &str| -> Vec<f64> {
            let t = std::env::var(k).unwrap_or(d.into());
            t.split(',').map(|x| x.parse().unwrap()).collect()
        };
        let b = Band {
            shape: Shape::Chebyshev(v("RIPPLE", "0.05")[0]),
            order: v("N", "5")[0] as usize,
            lo: v("LO", "0.645")[0],
            hi: v("HI", "0.695")[0],
        };
        let k = Block::new(b.f0());
        let p = CoaxFilter::design(b, 50.0, k, 0.0).unwrap();
        println!(
            "{k:?} Z {:.2} Q {:.0} miss {:.3}",
            k.impedance(),
            k.q(b.f0(), 0.0),
            p.miss
        );
        println!("len {:.3?} pf {:.3?} size {:.1?}", p.len, p.pf, p.size());
        for f in v("F", "0.5,0.6,0.62,0.64,0.65,0.66,0.67,0.68,0.69,0.7,0.72,0.74,0.76,0.8,1.1,1.5,1.7,1.8,1.9,2.0") {
            let r = p.response(&[f])[0];
            println!("{f:6.3} S21 {:7.2} S11 {:7.2}", r[1], r[0]);
        }
    }
}
