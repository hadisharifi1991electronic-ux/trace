//! Loop gain of a feedback circuit from SPICE, by Middlebrook's voltage
//! injection: the loop is broken at one pin (`spice::Options::loop_break`)
//! and a source between that pin's own node `a` and the net `b` drives
//! it; the loop gain is T = -v(b) / v(a). Either from an AC sweep
//! (linear circuits, averaged models: LDOs, op-amp loops) or, for a
//! switching regulator whose model only works in time, from transient
//! runs with a small sine injected at each frequency, read by a Fourier
//! sum over whole cycles (frequency response analysis).

use crate::spice::Results;

pub type C = [f64; 2];

fn div(a: C, b: C) -> C {
    let d = b[0] * b[0] + b[1] * b[1];
    if d == 0.0 {
        return [f64::NAN, f64::NAN];
    }
    [
        (a[0] * b[0] + a[1] * b[1]) / d,
        (a[1] * b[0] - a[0] * b[1]) / d,
    ]
}

pub fn db(c: C) -> f64 {
    20.0 * c[0].hypot(c[1]).max(1e-300).log10()
}

pub fn deg(c: C) -> f64 {
    c[1].atan2(c[0]).to_degrees()
}

/// T = -b / a.
pub fn gain(a: C, b: C) -> C {
    let t = div(b, a);
    [-t[0], -t[1]]
}

/// The loop gain from an AC sweep's results: (frequency, T) at each
/// point; None when a node is missing.
pub fn from_ac(r: &Results, a: &str, b: &str) -> Option<Vec<(f64, C)>> {
    let va = r.get(&format!("v({a})"))?;
    let vb = r.get(&format!("v({b})"))?;
    let f = r.axis();
    Some(
        f.iter()
            .zip(va.iter().zip(vb))
            .map(|(&f, (&a, &b))| (f, gain(a, b)))
            .collect(),
    )
}

/// The complex amplitude at `f` of `y(t)` over [from, to] (trimmed to
/// whole cycles): (2/T) ∫ y e^(-jωt) dt, the waveform taken as straight
/// between points.
pub fn dft(t: &[f64], y: &[f64], f: f64, from: f64, to: f64) -> Option<C> {
    if f <= 0.0 || to <= from || t.len() < 2 {
        return None;
    }
    let cycles = ((to - from) * f).floor();
    if cycles < 1.0 {
        return None;
    }
    let to = from + cycles / f;
    let w = 2.0 * std::f64::consts::PI * f;
    let (mut re, mut im) = (0.0, 0.0);
    // y between points as a line; the integral of a line times e^(-jωt)
    // over each piece, exactly (fine for few points a cycle too).
    let at = |x: f64| -> f64 {
        match t.partition_point(|&v| v < x) {
            0 => y[0],
            i if i >= t.len() => y[t.len() - 1],
            i => {
                let (t0, t1) = (t[i - 1], t[i]);
                if t1 <= t0 {
                    y[i]
                } else {
                    y[i - 1] + (y[i] - y[i - 1]) * (x - t0) / (t1 - t0)
                }
            }
        }
    };
    let mut pts: Vec<(f64, f64)> = vec![(from, at(from))];
    pts.extend(
        t.iter()
            .zip(y)
            .filter(|(&x, _)| x > from && x < to)
            .map(|(&x, &v)| (x, v)),
    );
    pts.push((to, at(to)));
    for p in pts.windows(2) {
        let ((t0, y0), (t1, y1)) = (p[0], p[1]);
        let h = t1 - t0;
        if h <= 0.0 {
            continue;
        }
        // ∫ (y0 + s (t - t0)) e^(-jωt) dt from t0 to t1, s the slope.
        let s = (y1 - y0) / h;
        let e = |x: f64| [(w * x).cos(), -(w * x).sin()];
        let (e0, e1) = (e(t0), e(t1));
        // ∫ e^(-jωt) = e^(-jωt) / (-jω) = j e^(-jωt) / ω.
        // ∫ t e^(-jωt) = e^(-jωt) (j t/ω + 1/ω²).
        let jw = |c: C, k: f64| [-c[1] * k, c[0] * k];
        let i0 = {
            let a = jw(e1, 1.0 / w);
            let b = jw(e0, 1.0 / w);
            [a[0] - b[0], a[1] - b[1]]
        };
        let f1 = |c: C, x: f64| {
            let a = jw(c, x / w);
            [a[0] + c[0] / (w * w), a[1] + c[1] / (w * w)]
        };
        let i1 = {
            let a = f1(e1, t1);
            let b = f1(e0, t0);
            [a[0] - b[0], a[1] - b[1]]
        };
        // y0 ∫ e + s ∫ (t - t0) e = (y0 - s t0) i0 + s i1.
        let k = y0 - s * t0;
        re += k * i0[0] + s * i1[0];
        im += k * i0[1] + s * i1[1];
    }
    let n = 2.0 / (to - from);
    Some([re * n, im * n])
}

/// The loop gain at `f` from a transient run with a sine injected at
/// `f`, over [from, to].
pub fn from_tran(r: &Results, a: &str, b: &str, f: f64, from: f64, to: f64) -> Option<C> {
    let t = r.axis();
    let ya = r.real(&format!("v({a})"))?;
    let yb = r.real(&format!("v({b})"))?;
    Some(gain(dft(&t, &ya, f, from, to)?, dft(&t, &yb, f, from, to)?))
}

/// A transient frequency response: at each frequency the deck is made
/// with a `amp` volt sine injected (`deck(inject, analysis)` gives the
/// deck and its loop nodes), run for `settle` seconds plus `cycles`
/// cycles, and T read over the cycles. `progress(done, total)` is called
/// after each; false stops early.
#[allow(clippy::too_many_arguments)]
pub fn fra(
    sim: crate::spice::Sim,
    exe: &std::path::Path,
    dir: &std::path::Path,
    freqs: &[f64],
    amp: f64,
    settle: f64,
    cycles: f64,
    max_step: f64,
    mut deck: impl FnMut(&str, &crate::spice::Analysis) -> crate::spice::Deck,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<Vec<(f64, C)>, String> {
    let mut out = Vec::new();
    for (k, &f) in freqs.iter().enumerate() {
        let span = cycles.max(2.0) / f;
        // At least 100 points a cycle of the injection.
        let step = (1.0 / (100.0 * f)).min(if max_step > 0.0 { max_step } else { f64::MAX });
        let a = crate::spice::Analysis::Tran {
            step,
            stop: settle + span,
            start: settle,
            max_step: step,
            startup: false,
        };
        let d = deck(&format!("SINE(0 {amp:e} {f:e})"), &a);
        let (na, nb) = d
            .loop_nodes
            .clone()
            .ok_or("the loop break's pin is not on a net")?;
        let (r, log) = crate::spice::run_with(sim, exe, &d.text, dir)?;
        let t = from_tran(&r, &na, &nb, f, settle, settle + span).ok_or_else(|| {
            format!(
                "{}: no v({na}) or v({nb}) at {f} Hz\n{}",
                sim.name(),
                log.lines().take(20).collect::<Vec<_>>().join("\n")
            )
        })?;
        out.push((f, t));
        if !progress(k + 1, freqs.len()) {
            break;
        }
    }
    Ok(out)
}

/// `n` frequencies from `f1` to `f2`, evenly on a log scale.
pub fn log_freqs(f1: f64, f2: f64, n: usize) -> Vec<f64> {
    if n <= 1 || f2 <= f1 {
        return vec![f1];
    }
    (0..n)
        .map(|i| f1 * (f2 / f1).powf(i as f64 / (n - 1) as f64))
        .collect()
}

/// Crossover and margins of a loop gain.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Margins {
    /// Where |T| falls through 0 dB, Hz.
    pub crossover: Option<f64>,
    /// 180° plus T's phase there.
    pub phase_margin: Option<f64>,
    /// Where T's phase reaches -180°, and how far below 0 dB |T| is
    /// there.
    pub f180: Option<f64>,
    pub gain_margin: Option<f64>,
    /// T at the lowest frequency, dB.
    pub dc_gain: f64,
}

/// T's phase in degrees, unwrapped along frequency, starting in
/// (-270, 90] (an integrator's -90° stays -90°).
pub fn phases(t: &[(f64, C)]) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::with_capacity(t.len());
    for &(_, c) in t {
        let mut p = deg(c);
        match out.last() {
            None => {
                if p > 90.0 {
                    p -= 360.0;
                }
            }
            Some(&q) => {
                while p - q > 180.0 {
                    p -= 360.0;
                }
                while p - q < -180.0 {
                    p += 360.0;
                }
            }
        }
        out.push(p);
    }
    out
}

pub fn margins(t: &[(f64, C)]) -> Margins {
    let mut m = Margins::default();
    if t.is_empty() {
        return m;
    }
    let ph = phases(t);
    let mag: Vec<f64> = t.iter().map(|x| db(x.1)).collect();
    m.dc_gain = mag[0];
    // Interpolated in log frequency between two points.
    let lerp = |i: usize, k: f64| -> (f64, f64) {
        let (f0, f1) = (t[i - 1].0.ln(), t[i].0.ln());
        ((f0 + k * (f1 - f0)).exp(), k)
    };
    for i in 1..t.len() {
        if m.crossover.is_none() && mag[i - 1] >= 0.0 && mag[i] < 0.0 {
            let k = mag[i - 1] / (mag[i - 1] - mag[i]);
            let (f, k) = lerp(i, k);
            m.crossover = Some(f);
            m.phase_margin = Some(180.0 + ph[i - 1] + k * (ph[i] - ph[i - 1]));
        }
        if m.f180.is_none() && ph[i - 1] > -180.0 && ph[i] <= -180.0 {
            let k = (ph[i - 1] + 180.0) / (ph[i - 1] - ph[i]);
            let (f, k) = lerp(i, k);
            m.f180 = Some(f);
            m.gain_margin = Some(-(mag[i - 1] + k * (mag[i] - mag[i - 1])));
        }
    }
    m
}

/// The margins as text rows.
pub fn report(m: &Margins) -> Vec<(String, String)> {
    use crate::spice_meas::eng;
    let mut rows = vec![(
        "Low-frequency gain".to_string(),
        format!("{:.1} dB", m.dc_gain),
    )];
    rows.push((
        "Crossover".into(),
        m.crossover
            .map_or("|T| never falls through 0 dB".into(), |f| eng(f, "Hz")),
    ));
    if let Some(p) = m.phase_margin {
        let verdict = if p < 30.0 {
            "low: rings, may oscillate"
        } else if p < 45.0 {
            "marginal"
        } else {
            "good"
        };
        rows.push(("Phase margin".into(), format!("{p:.1}° ({verdict})")));
    }
    match (m.f180, m.gain_margin) {
        (Some(f), Some(g)) => rows.push((
            "Gain margin".into(),
            format!("{g:.1} dB at {}", eng(f, "Hz")),
        )),
        _ => rows.push((
            "Gain margin".into(),
            "phase never reaches -180° in the sweep".into(),
        )),
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dft_of_a_sampled_sine() {
        // 1 kHz, 0.3 V at 40°, a few uneven points a cycle and an offset.
        let f = 1e3;
        let mut t = Vec::new();
        let mut x = 0.0;
        let mut k = 0;
        while x < 5e-3 {
            t.push(x);
            x += if k % 3 == 0 { 7e-6 } else { 13e-6 };
            k += 1;
        }
        let ph = 40f64.to_radians();
        let y: Vec<f64> = t
            .iter()
            .map(|&x| 2.0 + 0.3 * (2.0 * std::f64::consts::PI * f * x + ph).cos())
            .collect();
        let c = dft(&t, &y, f, 1e-3, 5e-3).unwrap();
        assert!((c[0].hypot(c[1]) - 0.3).abs() < 1e-3, "{c:?}");
        assert!((deg(c) - 40.0).abs() < 0.2, "{c:?}");
    }

    #[test]
    fn margins_of_an_integrator_with_two_poles() {
        // T = wc/s / (1 + s/p1) / (1 + s/p2): 1 kHz unity crossing
        // (about), poles 2 kHz and 20 kHz.
        let tf = |f: f64| -> C {
            let s = [0.0, 2.0 * std::f64::consts::PI * f];
            let mul = |a: C, b: C| [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]];
            let wc = 2.0 * std::f64::consts::PI * 1e3;
            let p = |fp: f64| [1.0, s[1] / (2.0 * std::f64::consts::PI * fp)];
            div([wc, 0.0], mul(s, mul(p(2e3), p(20e3))))
        };
        let t: Vec<(f64, C)> = log_freqs(10.0, 1e6, 400)
            .into_iter()
            .map(|f| (f, tf(f)))
            .collect();
        let m = margins(&t);
        let fc = m.crossover.unwrap();
        // |T(fc)| = 1 by hand: fc ≈ 0.80 kHz; phase -90 - atan(fc/2k) -
        // atan(fc/20k).
        let ph = -90.0 - (fc / 2e3).atan().to_degrees() - (fc / 20e3).atan().to_degrees();
        assert!((db(tf(fc))).abs() < 0.05, "{m:?}");
        assert!(
            (m.phase_margin.unwrap() - (180.0 + ph)).abs() < 0.2,
            "{m:?}"
        );
        // -180 where atan(f/2k) + atan(f/20k) = 90: f = sqrt(2k·20k).
        assert!(
            (m.f180.unwrap() / (2e3f64 * 20e3).sqrt() - 1.0).abs() < 0.01,
            "{m:?}"
        );
        assert!(m.gain_margin.unwrap() > 10.0, "{m:?}");
    }
}
