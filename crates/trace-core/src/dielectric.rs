//! Wideband dielectrics: the Djordjevic-Sarkar model (a wideband Debye
//! model, as HFSS and the field solvers of board vendors use), fitted to
//! the permittivity and loss tangent a laminate's datasheet gives at one
//! frequency. Er falls slowly with frequency and Df stays nearly flat, as
//! measured on FR-4 and most laminates, and the pair is causal (Kramers-
//! Kronig).

use std::f64::consts::{LN_10, PI};

/// The model's lower and upper corner frequencies, rad/s, as 10^m:
/// HFSS's defaults (m1 = 4, m2 = 12).
const M1: f64 = 4.0;
const M2: f64 = 12.0;

/// ε(ω) = ε∞ + Δε / (m2 − m1) · log10((ω2 + jω) / (ω1 + jω)).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DjordjevicSarkar {
    pub eps_inf: f64,
    pub d_eps: f64,
}

/// The model's frequency function at `w` rad/s: (real, −imaginary).
fn shape(w: f64) -> (f64, f64) {
    let (w1, w2) = (10f64.powf(M1), 10f64.powf(M2));
    let re = (w2.hypot(w) / w1.hypot(w)).log10() / (M2 - M1);
    let im = ((w / w1).atan() - (w / w2).atan()) / LN_10 / (M2 - M1);
    (re, im)
}

impl DjordjevicSarkar {
    /// The model through permittivity `er` and loss tangent `df` at
    /// `f_hz`.
    pub fn fit(er: f64, df: f64, f_hz: f64) -> DjordjevicSarkar {
        let (re, im) = shape(2.0 * PI * f_hz.max(1.0));
        let d_eps = if im > 0.0 { er * df.max(0.0) / im } else { 0.0 };
        DjordjevicSarkar {
            eps_inf: er - d_eps * re,
            d_eps,
        }
    }

    /// Permittivity and loss tangent at `f_hz`.
    pub fn at(&self, f_hz: f64) -> (f64, f64) {
        let (re, im) = shape(2.0 * PI * f_hz.max(1.0));
        let er = self.eps_inf + self.d_eps * re;
        (er, self.d_eps * im / er)
    }
}

impl DjordjevicSarkar {
    /// The model as HFSS expressions of `Freq` (Hz): permittivity and
    /// dielectric loss tangent, as HFSS's own frequency-dependent
    /// Djordjevic-Sarkar materials are written.
    pub fn hfss_exprs(&self) -> (String, String) {
        let (w1, w2) = (10f64.powf(M1), 10f64.powf(M2));
        let w = format!("({:.15}*Freq)", 2.0 * PI);
        let span = M2 - M1;
        let er = format!(
            "{} + {}*ln(({w2:e}^2 + {w}^2)/({w1:e}^2 + {w}^2))/{}",
            self.eps_inf,
            self.d_eps,
            2.0 * LN_10 * span
        );
        let tand = format!(
            "{}*(atan({w}/{w1:e}) - atan({w}/{w2:e}))/{}/({er})",
            self.d_eps,
            LN_10 * span
        );
        (er, tand)
    }
}

/// Permittivity and loss tangent at `f_hz` of a material given as `er`
/// and `df` at `spec_ghz`.
pub fn at(er: f64, df: f64, spec_ghz: f64, f_hz: f64) -> (f64, f64) {
    DjordjevicSarkar::fit(er, df, spec_ghz * 1e9).at(f_hz)
}

/// The stack-up with every dielectric and solder mask that gives the
/// frequency of its values (`spec_ghz`) moved to `ghz`.
pub fn stackup_at(stackup: &crate::Stackup, ghz: f64) -> crate::Stackup {
    let mut s = stackup.clone();
    for l in &mut s.layers {
        if let (Some(spec), Some(er)) = (l.spec_ghz, l.dielectric_constant) {
            if er > 1.0 && spec > 0.0 {
                let (e, d) = at(er, l.loss_tangent.unwrap_or(0.0), spec, ghz * 1e9);
                l.dielectric_constant = Some(e);
                if l.loss_tangent.is_some() {
                    l.loss_tangent = Some(d);
                }
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FR-4 given as 4.3 / 0.02 at 1 GHz: the model gives that back, Er
    /// falls about 0.1 per decade and Df stays near 0.02, as datasheets
    /// show.
    #[test]
    fn fr4_from_one_frequency() {
        let m = DjordjevicSarkar::fit(4.3, 0.02, 1e9);
        let (e1, d1) = m.at(1e9);
        assert!((e1 - 4.3).abs() < 1e-9 && (d1 - 0.02).abs() < 1e-9);
        let (e10, d10) = m.at(10e9);
        let (e01, _) = m.at(0.1e9);
        let step = 4.3 * 0.02 * LN_10 / (PI / 2.0) * 1.0;
        // Er falls by about er * df * ln 10 / (pi/2) per decade.
        assert!((e01 - e1 - step).abs() < 0.02, "{e01} {e1} {step}");
        assert!((e1 - e10 - step).abs() < 0.02, "{e1} {e10}");
        assert!(e10 < e1 && e1 < e01);
        assert!((d10 - 0.02).abs() < 0.001, "{d10}");
    }

    /// Without loss the permittivity holds at every frequency.
    #[test]
    fn lossless_is_flat() {
        let m = DjordjevicSarkar::fit(3.0, 0.0, 10e9);
        assert_eq!(m.at(1e6), (3.0, 0.0));
        assert_eq!(m.at(100e9), (3.0, 0.0));
    }
}
