//! Helical resonator filters: quarter-wave coils in square cans side by
//! side, coupled through openings in the walls between them. From the
//! design curves in Zverev's handbook (coil 0.55 of the can's diameter),
//! good to some percent: a screw in every can tunes the rest.

use crate::filter::Band;
use std::f64::consts::PI;

#[derive(Clone, Debug, PartialEq)]
pub struct Helix {
    pub band: Band,
    pub z0: f64,
    /// The square can's side and height inside, mm.
    pub side: f64,
    pub high: f64,
    /// The coil: mean diameter, length, turns, and the wire.
    pub dia: f64,
    pub long: f64,
    pub turns: f64,
    pub wire: f64,
    /// The coil's impedance as a line, and its unloaded Q.
    pub zc: f64,
    pub q: f64,
    /// Turns from the grounded end to the connector's tap.
    pub tap: f64,
    /// Height of each wall's opening, from the coil's open end, mm.
    pub open: Vec<f64>,
}

impl Helix {
    /// `side` mm: the can's inside, or 0 for one that keeps the loss near
    /// 1 dB. `rough`: the copper's roughness, RMS, µm.
    pub fn design(band: Band, z0: f64, side: f64, rough: f64) -> Result<Helix, String> {
        let mhz = band.f0() * 1e3;
        if !(band.lo > 0.0 && band.hi > band.lo && z0 > 0.0) || band.order < 2 {
            return Err("The band's edges must be positive, the order two or more.".into());
        }
        // Zverev, inches and MHz: Q = 60 S sqrt(f), N = 1600 / (f S),
        // Z = 81500 / (f S).
        let g: f64 = band.shape.g(band.order)[1..=band.order].iter().sum();
        let mut s = side / 25.4;
        if side <= 0.0 {
            let q = 4.343 * g / band.fbw();
            s = (q / (60.0 * mhz.sqrt())).clamp(0.3, 6.0);
            // A coil of under three turns or over forty is no helix.
            s = s.clamp(1600.0 / (mhz * 40.0), 1600.0 / (mhz * 3.0));
        }
        let turns = 1600.0 / (mhz * s);
        if turns < 2.5 {
            return Err("The coil would have under three turns: choose a smaller can, or a coaxial cavity at this frequency.".into());
        }
        let q = 60.0 * s * mhz.sqrt() / crate::sim::loss::rough(mhz * 1e6, rough);
        let zc = 81_500.0 / (mhz * s);
        let (dia, long) = (0.66 * s, s);
        let pitch = long / turns;
        // The tap: a point so far up a quarter wave that the port loads the
        // coil as the prototype asks, its own loss taken off.
        let load = 1.0 / band.external_q()[0];
        let x = PI / 4.0 * load * z0 / zc;
        if x >= 1.0 {
            return Err(
                "No tap loads the coil that much: the band is too wide for this can.".into(),
            );
        }
        let tap = x.sqrt().asin() / (PI / 2.0) * turns;
        // k = 0.071 (h / d)^1.91.
        let open: Vec<f64> = (band.couplings().iter())
            .map(|k| dia * (k / 0.071).powf(1.0 / 1.91))
            .collect();
        let high = 1.6 * s;
        if open.iter().any(|h| *h > high) {
            return Err("The cans would need no wall between them: the band is too wide for helical resonators.".into());
        }
        let mm = 25.4;
        Ok(Helix {
            band,
            z0,
            side: s * mm,
            high: high * mm,
            dia: dia * mm,
            long: long * mm,
            turns,
            wire: 0.5 * pitch * mm,
            zc,
            q,
            tap,
            open: open.iter().map(|h| h * mm).collect(),
        })
    }

    pub fn response(&self, f: &[f64]) -> Vec<[f64; 2]> {
        f.iter().map(|f| self.band.response(*f, self.q)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::Shape;

    #[test]
    fn a_vhf_helical_filter() {
        let band = Band {
            shape: Shape::Chebyshev(0.1),
            order: 3,
            lo: 0.144,
            hi: 0.148,
        };
        let h = Helix::design(band, 50.0, 40.0, 0.0).unwrap();
        println!("{h:.3?}");
        // A 1.57 in can at 146 MHz: 7 turns, 350 ohm, Q 1140.
        assert!((h.turns - 6.96).abs() < 0.05 && (h.q - 1142.0).abs() < 5.0);
        assert!(h.tap > 0.1 && h.tap < 1.0, "{}", h.tap);
        assert!(h.open[0] > 5.0 && h.open[0] < h.high);
        // Its loss is Cohn's.
        let mid = -h.response(&[band.f0()])[0][1];
        assert!((mid / band.mid_loss_db(h.q) - 1.0).abs() < 0.15, "{mid}");
        assert!(Helix::design(band, 50.0, 0.0, 0.0).unwrap().q > 500.0);
    }
}
