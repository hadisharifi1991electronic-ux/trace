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
}

/// What one step is made for: where between the bands, and the orders.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub low_to: f64,
    pub high_from: Option<f64>,
    pub orders: [usize; 2],
    pub channel: Channel,
    pub thin: f64,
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
                channel: s.channel,
                thin: s.thin,
            })
        };
        let splits: Result<Vec<Split>, String> = (steps.iter())
            .map(|s| {
                Ok(Split {
                    low: one(s, true).map_err(|e| format!("low-pass to {}: {e}", s.low_to))?,
                    high: match s.high_from {
                        Some(f) => Some(one(s, false).map_err(|e| format!("high-pass {f}: {e}"))?),
                        None => None,
                    },
                })
            })
            .collect();
        Ok(Metal {
            bands,
            splits: splits?,
            z0,
            back: 18.0,
        })
    }

    pub fn s(&self, f: f64, loss: bool) -> Out {
        let z = c(self.z0, 0.0);
        let one = c(1.0, 0.0);
        let full = |p: &Suspended, low: bool| -> M {
            let l = p.lead_line(f, loss);
            let m = if low {
                p.low_pass(f, loss)
            } else {
                p.high_pass(f, loss)
            };
            times(times(l, m), l)
        };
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
        for s in self.splits.iter().rev() {
            let (yl, vl) = into(&full(&s.low, true), load);
            let high = s.high.as_ref().map(|h| into(&full(h, false), one / z));
            load = yl + high.map_or(c(0.0, 0.0), |h| h.0);
            ways.push((vl, high.map(|h| h.1)));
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
        for s in &self.splits {
            for p in std::iter::once(&s.low).chain(&s.high) {
                let least = 2.0 * p.spec.thin;
                let room = (p.channel.a - p.wide) / 2.0 - least;
                let all = p.over.iter().chain(&p.stubs).chain(&p.low);
                r.extend(all.map(|v| 3.0 * (least / v).ln().max(0.0)));
                r.extend(p.stubs.iter().map(|v| 3.0 * (v / room).ln().max(0.0)));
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
        let db = |v: c64| 20.0 * v.norm().max(1e-9).log10();
        let grid = self.grid(200);
        let all = crate::reflectless::at_once(&grid, &|g: &(f64, Option<usize>, Vec<usize>)| {
            Some(self.s(g.0, loss))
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
            channel: Channel {
                a: 14.0,
                b: 4.0,
                d: 0.127,
                er: 2.2,
                tand: 9e-4,
                rough: 0.0,
            },
            thin: 0.2,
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
        let left = m.tune(6, 24);
        for b in m.worst(true) {
            println!("{b:.2?}");
            assert!(b[0] < -14.5 && b[1] < 1.1 && b[3] < -29.0, "{left} {b:?}");
        }
    }
}
