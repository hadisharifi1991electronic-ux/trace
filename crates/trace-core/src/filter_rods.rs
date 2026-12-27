//! Round rods between the walls of a metal box: the lines of a cavity
//! (combline or interdigital) filter. Air all round, so one capacitance
//! matrix says everything; it comes from charges inside the rods and their
//! images in the walls.

use crate::filter_line::Modes;
use std::f64::consts::PI;
use std::sync::Arc;

const C0: f64 = 299_792_458.0;
const E0: f64 = 8.854_187_8e-12;

/// A metal box with a row of round rods, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cavity {
    /// Between the two broad walls (the rods stand midway).
    pub b: f64,
    /// Rod diameter.
    pub rod: f64,
    /// From the end rods' centres to the side walls.
    pub wall: f64,
    /// From an interdigital rod's open end to the wall it faces.
    pub gap: f64,
    /// Diameter of the wire from a connector to its rod.
    pub wire: f64,
    /// Conductivity of the metal's skin, S/m (silver 6.1e7).
    pub sigma: f64,
    /// Its roughness, RMS, µm.
    pub rough: f64,
}

impl Cavity {
    /// A box for `f0` GHz: a twelfth of a wave deep, rods of 77 ohm (about
    /// the least loss).
    pub fn new(f0: f64) -> Cavity {
        let b = C0 / (f0 * 1e9) * 1e3 / 12.0;
        let r1 = |v: f64| (v * 10.0).round() / 10.0;
        Cavity {
            b: r1(b),
            rod: r1(0.36 * b),
            wall: r1(0.6 * b),
            gap: r1(0.1 * b).max(0.5),
            wire: r1(0.08 * b).max(0.5),
            sigma: 5.8e7,
            rough: 0.0,
        }
    }

    /// What is wrong with it, if anything.
    pub fn check(&self) -> Result<(), String> {
        let all = [self.b, self.rod, self.wall, self.gap, self.wire, self.sigma];
        if all.iter().any(|v| v.is_nan() || *v <= 0.0) {
            return Err("The box and its rods must have sizes over zero.".into());
        }
        if self.rod > 0.8 * self.b || self.rod > 1.8 * self.wall {
            return Err("The rods are too thick for the box.".into());
        }
        Ok(())
    }

    /// Capacitance matrix (F/m) of rods `gaps` mm apart, edge to edge, with
    /// every metal face moved back by `back` mm.
    fn caps(&self, dia: f64, gaps: &[f64], back: f64) -> Vec<f64> {
        let (b, r) = (self.b + 2.0 * back, dia / 2.0 - back);
        let mut at = vec![self.wall + back];
        for g in gaps {
            at.push(at[at.len() - 1] + g.max(1e-4) + dia);
        }
        let n = at.len();
        let wide = at[n - 1] + self.wall + back;
        // A line charge's potential (times 4 pi e0) between two planes.
        let plane = |dx: f64, y: f64, y0: f64| {
            let u = (PI * dx / b).abs();
            if u > 40.0 {
                return 0.0;
            }
            let c = u.cosh();
            ((c - (PI * (y + y0) / b).cos()) / (c - (PI * (y - y0) / b).cos())).ln()
        };
        let green = |x: f64, y: f64, x0: f64, y0: f64| -> f64 {
            (-2..=2)
                .map(|m| {
                    let s = 2.0 * f64::from(m) * wide;
                    plane(x - x0 - s, y, y0) - plane(x + x0 - s, y, y0)
                })
                .sum()
        };
        // The closer the rods, the nearer their skins the charges must sit.
        let near = (gaps.iter().copied())
            .fold(self.b - dia, f64::min)
            .min(2.0 * self.wall - dia);
        let depth = (0.75 * near / dia).clamp(0.12, 0.45);
        let m = ((3.0 / depth) as usize).clamp(8, 24);
        let size = n * m;
        let spot = |k: usize, rr: f64| {
            let t = PI * (k as f64 + 0.5) / m as f64;
            (rr * t.cos(), b / 2.0 + rr * t.sin())
        };
        let mut a = vec![0.0; size * size];
        let mut v = vec![0.0; size * n];
        for i in 0..size {
            let (x, y) = spot(i % m, r);
            let x = x + at[i / m];
            v[i * n + i / m] = 1.0;
            for j in 0..size {
                let (x0, y0) = spot(j % m, r * (1.0 - depth));
                let x0 = x0 + at[j / m];
                // The charge and its mirror over the rods' plane.
                a[i * size + j] = green(x, y, x0, y0) + green(x, y, x0, b - y0);
            }
        }
        gauss(size, &mut a, n, &mut v);
        let mut c = vec![0.0; n * n];
        for i in 0..size {
            for j in 0..n {
                c[(i / m) * n + j] += 2.0 * v[i * n + j] * 4.0 * PI * E0;
            }
        }
        for i in 0..n {
            for j in 0..i {
                let s = (c[i * n + j] + c[j * n + i]) / 2.0;
                (c[i * n + j], c[j * n + i]) = (s, s);
            }
        }
        c
    }

    /// A lone rod of `dia` in the box: its impedance and resistance at
    /// 1 GHz (ohm a metre; Wheeler's rule).
    fn line(&self, dia: f64) -> (f64, f64) {
        // Two side walls far enough not to matter but for the end rods.
        let z = |back: f64| 1.0 / (C0 * self.caps(dia, &[], back)[0]);
        let z0 = z(0.0);
        let d = 1e-3 * dia;
        let rs = (PI * 1e9 * 4e-7 * PI / self.sigma).sqrt();
        // L = Z / c, and R = Rs / mu0 dL/dn.
        (z0, rs / (4e-7 * PI) * (z(d) - z0) / C0 / (d * 1e-3))
    }

    pub fn impedance(&self) -> f64 {
        self.line(self.rod).0
    }

    /// Unloaded Q at `f` GHz of a rod with its box (the ends left out).
    pub fn q(&self, f: f64) -> f64 {
        let (z, r) = self.line(self.rod);
        2.0 * PI * f * 1e9 * z / C0 / (r * f.sqrt() * crate::sim::loss::rough(f * 1e9, self.rough))
    }

    /// The rods' lines.
    pub fn modes(&self, gaps: &[f64]) -> Arc<Modes> {
        let (z, r) = self.line(self.rod);
        let c = self.caps(self.rod, gaps, 0.0);
        Arc::new(Modes::new(
            gaps.len() + 1,
            &c,
            &c,
            0.0,
            r / (2.0 * z),
            self.rough,
        ))
    }

    /// The connector's wire.
    pub fn feed(&self) -> Arc<Modes> {
        let (z, r) = self.line(self.wire);
        let c = self.caps(self.wire, &[], 0.0);
        Arc::new(Modes::new(1, &c, &c, 0.0, r / (2.0 * z), self.rough))
    }

    /// Farad from a rod's flat end to the wall `g` mm away: a plate and its
    /// edge (Kirchhoff).
    pub fn end_cap(&self, g: f64) -> f64 {
        let r = self.rod / 2.0;
        let x = 2.0 * g / (PI * r);
        E0 * PI * r * r / g * 1e-3 * (1.0 + x * ((1.0 / x).ln() + 1.7726).max(0.3))
    }

    /// The gap that gives this capacitance, mm.
    pub fn end_gap(&self, farad: f64) -> f64 {
        let (mut lo, mut hi) = (1e-3 * self.rod, 2.0 * self.rod);
        for _ in 0..60 {
            let m = (lo * hi).sqrt();
            if self.end_cap(m) > farad {
                lo = m;
            } else {
                hi = m;
            }
        }
        (lo * hi).sqrt()
    }
}

/// Gauss with row pivots; `k` right sides in `b`, in place.
fn gauss(n: usize, a: &mut [f64], k: usize, b: &mut [f64]) {
    for c in 0..n {
        let p = (c..n)
            .max_by(|i, j| a[i * n + c].abs().total_cmp(&a[j * n + c].abs()))
            .unwrap_or(c);
        if p != c {
            for j in 0..n {
                a.swap(p * n + j, c * n + j);
            }
            for j in 0..k {
                b.swap(p * k + j, c * k + j);
            }
        }
        for i in c + 1..n {
            let m = a[i * n + c] / a[c * n + c];
            if m != 0.0 {
                for j in c..n {
                    a[i * n + j] -= m * a[c * n + j];
                }
                for j in 0..k {
                    b[i * k + j] -= m * b[c * k + j];
                }
            }
        }
    }
    for c in (0..n).rev() {
        for j in 0..k {
            let s: f64 = (c + 1..n).map(|q| a[c * n + q] * b[q * k + j]).sum();
            b[c * k + j] = (b[c * k + j] - s) / a[c * n + c];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rod_between_planes_and_a_coaxial_line() {
        // Between planes, thin rod: Z = 60 ln(4 b / (pi d)).
        let c = Cavity {
            b: 10.0,
            rod: 2.0,
            wall: 60.0,
            gap: 1.0,
            wire: 1.0,
            sigma: 5.8e7,
            rough: 0.0,
        };
        let z = c.impedance();
        let want = 59.96 * (4.0 * 10.0 / (PI * 2.0)).ln();
        assert!((z / want - 1.0).abs() < 0.003, "{z} {want}");
        // In a square box: Z = 60 ln(1.0787 b / d), and by the same rule
        // R = Rs / (pi d) (1 + d dB/...) is over the rod's own share.
        let c = Cavity { wall: 5.0, ..c };
        let z = c.impedance();
        let want = 59.96f64 * (1.0787f64 * 5.0).ln();
        assert!((z / want - 1.0).abs() < 0.003, "{z} {want}");
        let rs = 8.25e-3;
        let (_, r) = c.line(2.0);
        let rod = rs / (PI * 2e-3);
        assert!(r > 1.1 * rod && r < 1.35 * rod, "{r} {rod}");
    }

    #[test]
    fn two_rods_couple_as_a_wire_pair_far_from_the_walls() {
        // Odd mode of two rods with far planes: 60 acosh(D/d) a side.
        let c = Cavity {
            b: 400.0,
            rod: 2.0,
            wall: 400.0,
            gap: 1.0,
            wire: 1.0,
            sigma: 5.8e7,
            rough: 0.0,
        };
        for gap in [0.3, 1.0, 3.0] {
            let m = c.caps(2.0, &[gap], 0.0);
            let odd = 1.0 / (C0 * (m[0] - m[1]));
            let want = 59.96 * ((gap + 2.0) / 2.0f64).acosh();
            assert!((odd / want - 1.0).abs() < 0.01, "{gap}: {odd} {want}");
        }
    }
}
