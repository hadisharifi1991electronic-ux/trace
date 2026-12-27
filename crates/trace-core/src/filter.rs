//! Filter synthesis: low-pass prototypes, and the couplings and external Q
//! of a band-pass made from them, with the response those promise.
//!
//! Every coupled-resonator band-pass (edge-coupled, hairpin, interdigital,
//! combline, helical, cavity, crystal) starts from the same numbers: how
//! strongly neighbours couple and how strongly the ends are loaded.
//! `filter_line` turns them into copper.

use std::f64::consts::PI;

/// The low-pass shape a filter is made from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// Maximally flat, -3 dB at the band's edge.
    Butterworth,
    /// Equal ripple of so many dB up to the band's edge.
    Chebyshev(f64),
}

impl Shape {
    /// The prototype's element values g0..g(n+1), for 1 ohm and 1 rad/s.
    pub fn g(self, n: usize) -> Vec<f64> {
        let nf = n as f64;
        let mut g = vec![1.0; n + 2];
        match self {
            Shape::Butterworth => {
                for (k, v) in g.iter_mut().enumerate().take(n + 1).skip(1) {
                    *v = 2.0 * ((2.0 * k as f64 - 1.0) * PI / (2.0 * nf)).sin();
                }
            }
            Shape::Chebyshev(db) => {
                let beta = (1.0 / (db / 17.371_779_276).tanh()).ln();
                let gamma = (beta / (2.0 * nf)).sinh();
                let a = |k: usize| ((2.0 * k as f64 - 1.0) * PI / (2.0 * nf)).sin();
                let b = |k: usize| gamma.powi(2) + (k as f64 * PI / nf).sin().powi(2);
                for k in 1..=n {
                    g[k] = if k == 1 {
                        2.0 * a(1) / gamma
                    } else {
                        4.0 * a(k - 1) * a(k) / (b(k - 1) * g[k - 1])
                    };
                }
                if n.is_multiple_of(2) {
                    g[n + 1] = 1.0 / (beta / 4.0).tanh().powi(2);
                }
            }
        }
        g
    }

    /// Insertion loss of the lossless prototype at `w` (1 at the band's
    /// edge), dB.
    pub fn loss_db(self, n: usize, w: f64) -> f64 {
        let (w, nf) = (w.abs(), n as f64);
        let e = match self {
            Shape::Butterworth => w.powf(2.0 * nf),
            Shape::Chebyshev(db) => {
                let t = if w <= 1.0 {
                    (nf * w.acos()).cos()
                } else {
                    (nf * w.acosh()).cosh()
                };
                (10f64.powf(db / 10.0) - 1.0) * t * t
            }
        };
        10.0 * (1.0 + e).log10()
    }

    /// The least order that reaches `db` at `w` (over 1), up to 15.
    pub fn order(self, w: f64, db: f64) -> Option<usize> {
        (1..=15).find(|&n| self.loss_db(n, w) >= db)
    }
}

/// What a band-pass filter is asked to be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub shape: Shape,
    pub order: usize,
    /// Band edges, GHz.
    pub lo: f64,
    pub hi: f64,
}

impl Band {
    /// The middle, GHz (geometric).
    pub fn f0(&self) -> f64 {
        (self.lo * self.hi).sqrt()
    }

    /// Bandwidth over the middle.
    pub fn fbw(&self) -> f64 {
        (self.hi - self.lo) / self.f0()
    }

    /// `f` GHz on the prototype's scale: ±1 at the band's edges.
    pub fn to_low_pass(&self, f: f64) -> f64 {
        let f0 = self.f0();
        (f / f0 - f0 / f) / self.fbw()
    }

    /// The least order that reaches `db` at `f` GHz.
    pub fn order_for(shape: Shape, lo: f64, hi: f64, f: f64, db: f64) -> Option<usize> {
        let b = Band {
            shape,
            order: 1,
            lo,
            hi,
        };
        shape.order(b.to_low_pass(f).abs(), db)
    }

    /// Couplings between neighbours, k12, k23, ...
    pub fn couplings(&self) -> Vec<f64> {
        let g = self.shape.g(self.order);
        (1..self.order)
            .map(|i| self.fbw() / (g[i] * g[i + 1]).sqrt())
            .collect()
    }

    /// External Q of the first and the last resonator.
    pub fn external_q(&self) -> [f64; 2] {
        let g = self.shape.g(self.order);
        let n = self.order;
        [g[0] * g[1], g[n] * g[n + 1]].map(|v| v / self.fbw())
    }

    /// The loss in mid-band from resonators of unloaded Q `qu`, dB
    /// (Cohn's sum over the prototype).
    pub fn mid_loss_db(&self, qu: f64) -> f64 {
        let g = self.shape.g(self.order);
        4.343 * g[1..=self.order].iter().sum::<f64>() / (self.fbw() * qu)
    }

    /// (S11, S21) in dB at `f` GHz of coupled resonators with these
    /// couplings, end loadings and unloaded Q.
    pub fn response(&self, f: f64, qu: f64) -> [f64; 2] {
        coupled_response(&self.couplings(), self.external_q(), self.f0(), qu, f)
    }
}

type C = (f64, f64);

fn mul(a: C, b: C) -> C {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

fn inv(a: C) -> C {
    let d = a.0 * a.0 + a.1 * a.1;
    (a.0 / d, -a.1 / d)
}

/// (S11, S21) in dB at `f` GHz of a chain of resonators tuned to `f0`.
pub fn coupled_response(k: &[f64], qe: [f64; 2], f0: f64, qu: f64, f: f64) -> [f64; 2] {
    let n = k.len() + 1;
    let p = (1.0 / qu, f / f0 - f0 / f);
    // The chain's matrix is tridiagonal: diagonal p (and the end loads),
    // off it -j k. Continued fractions from either end give the corners of
    // its inverse.
    let diag = |i: usize| -> C {
        let mut d = p;
        if i == 0 {
            d.0 += 1.0 / qe[0];
        }
        if i == n - 1 {
            d.0 += 1.0 / qe[1];
        }
        d
    };
    let mut z = diag(n - 1);
    let mut through: C = inv(z);
    for i in (0..n - 1).rev() {
        // (-j k)^2 = -k^2, so the Schur step adds k^2 / z.
        let r = inv(z);
        let d = diag(i);
        z = (d.0 + k[i] * k[i] * r.0, d.1 + k[i] * k[i] * r.1);
        through = mul(mul(through, (0.0, k[i])), inv(z));
    }
    let a11 = inv(z);
    let s11 = (1.0 - 2.0 / qe[0] * a11.0, -2.0 / qe[0] * a11.1);
    let t = 2.0 / (qe[0] * qe[1]).sqrt();
    let db = |c: C| 20.0 * c.0.hypot(c.1).max(1e-12).log10();
    [db(s11), db((through.0 * t, through.1 * t))]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tables in Matthaei, Young and Jones, and Pozar.
    #[test]
    fn prototype_values_are_the_tables() {
        let near = |a: &[f64], b: &[f64]| {
            assert_eq!(a.len(), b.len());
            for (x, y) in a.iter().zip(b) {
                assert!((x - y).abs() < 6e-4, "{a:?} {b:?}");
            }
        };
        near(&Shape::Butterworth.g(3), &[1.0, 1.0, 2.0, 1.0, 1.0]);
        near(
            &Shape::Chebyshev(0.5).g(3),
            &[1.0, 1.5963, 1.0967, 1.5963, 1.0],
        );
        near(
            &Shape::Chebyshev(0.1).g(5),
            &[1.0, 1.1468, 1.3712, 1.9750, 1.3712, 1.1468, 1.0],
        );
        near(
            &Shape::Chebyshev(0.5).g(2),
            &[1.0, 1.4029, 1.4029 / 1.9841, 1.9841],
        );
    }

    #[test]
    fn coupled_resonators_give_the_prototype_back() {
        for (shape, order) in [
            (Shape::Chebyshev(0.1), 5),
            (Shape::Chebyshev(0.5), 4),
            (Shape::Butterworth, 3),
            (Shape::Chebyshev(0.2), 1),
        ] {
            let b = Band {
                shape,
                order,
                lo: 3.8,
                hi: 4.2,
            };
            for f in [3.5, 3.8, 3.9, 4.0, 4.1, 4.2, 4.6] {
                let want = -shape.loss_db(order, b.to_low_pass(f));
                let got = b.response(f, 1e12)[1];
                assert!((want - got).abs() < 0.01, "{shape:?} {f}: {want} {got}");
            }
        }
    }

    #[test]
    fn order_and_loss() {
        let s = Shape::Chebyshev(0.1);
        let n = Band::order_for(s, 3.8, 4.2, 4.6, 40.0).unwrap();
        let b = |order| Band {
            shape: s,
            order,
            lo: 3.8,
            hi: 4.2,
        };
        assert!(b(n).response(4.6, 1e12)[1] < -40.0);
        assert!(b(n - 1).response(4.6, 1e12)[1] > -40.0);
        // Cohn's loss is what the lossy chain shows in the middle.
        let (want, got) = (b(3).mid_loss_db(400.0), -b(3).response(b(3).f0(), 400.0)[1]);
        assert!((want - got).abs() < 0.05 * want, "{want} {got}");
    }
}
