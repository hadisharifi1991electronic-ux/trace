//! Measurements on SPICE waveforms, the way a power designer reads a
//! scope: ripple, switching frequency and jitter, start-up (rise time,
//! overshoot, settling), a load step's dip and recovery, efficiency and
//! the inductor's current. Simulator steps are uneven, so averages are
//! time-weighted (trapezoids) and edges are interpolated.

use crate::spice::{Deck, Results};

/// Average, RMS and extremes of `y(t)` over [from, to].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub avg: f64,
    pub rms: f64,
    /// RMS of what is left once the average is taken away (ripple).
    pub ac_rms: f64,
    pub min: f64,
    pub max: f64,
}

impl Stats {
    pub fn pp(&self) -> f64 {
        self.max - self.min
    }
}

/// `y` at `x` on the polyline (t, y), clamped at the ends.
fn at(t: &[f64], y: &[f64], x: f64) -> f64 {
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
}

/// The points in [from, to], with the ends interpolated.
fn span(t: &[f64], y: &[f64], from: f64, to: f64) -> (Vec<f64>, Vec<f64>) {
    let (mut tt, mut yy) = (vec![from], vec![at(t, y, from)]);
    for (&a, &b) in t.iter().zip(y) {
        if a > from && a < to {
            tt.push(a);
            yy.push(b);
        }
    }
    tt.push(to);
    yy.push(at(t, y, to));
    (tt, yy)
}

pub fn stats(t: &[f64], y: &[f64], from: f64, to: f64) -> Option<Stats> {
    if t.len() < 2 || t.len() != y.len() || to <= from {
        return None;
    }
    let (tt, yy) = span(t, y, from, to);
    let (mut s1, mut s2) = (0.0, 0.0);
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for i in 0..tt.len() {
        lo = lo.min(yy[i]);
        hi = hi.max(yy[i]);
        if i > 0 {
            let dt = tt[i] - tt[i - 1];
            let (a, b) = (yy[i - 1], yy[i]);
            s1 += 0.5 * (a + b) * dt;
            // Exact for a straight piece: (a² + ab + b²)/3.
            s2 += (a * a + a * b + b * b) / 3.0 * dt;
        }
    }
    let w = to - from;
    let (avg, ms) = (s1 / w, s2 / w);
    Some(Stats {
        avg,
        rms: ms.max(0.0).sqrt(),
        ac_rms: (ms - avg * avg).max(0.0).sqrt(),
        min: lo,
        max: hi,
    })
}

/// Times `y` crosses `level` (interpolated) in [from, to], once it has
/// been past `level ∓ hyst` on the other side: rising, falling or both.
pub fn crossings(
    t: &[f64],
    y: &[f64],
    level: f64,
    hyst: f64,
    rising: Option<bool>,
    from: f64,
    to: f64,
) -> Vec<f64> {
    let mut out = Vec::new();
    // Which side the signal was last clearly on (true: above).
    let mut side: Option<bool> = None;
    let mut last_mid: Option<f64> = None;
    for i in 1..t.len() {
        if t[i] < from || t[i - 1] > to {
            continue;
        }
        let (a, b) = (y[i - 1] - level, y[i] - level);
        if a <= 0.0 && b > 0.0 || a >= 0.0 && b < 0.0 {
            let x = t[i - 1] + (t[i] - t[i - 1]) * (-a / (b - a));
            last_mid = Some(x);
        }
        let now = if y[i] > level + hyst {
            Some(true)
        } else if y[i] < level - hyst {
            Some(false)
        } else {
            None
        };
        if let Some(up) = now {
            if side == Some(!up) {
                if let Some(x) = last_mid {
                    if (x >= from && x <= to) && rising.is_none_or(|r| r == up) {
                        out.push(x);
                    }
                }
            }
            side = Some(up);
        }
    }
    out
}

/// A switching waveform's frequency, duty and period jitter.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Switching {
    pub cycles: usize,
    pub period: f64,
    pub freq: f64,
    /// Time high over the period, 0..1.
    pub duty: f64,
    /// Period jitter: standard deviation and peak to peak of the periods.
    pub jitter_rms: f64,
    pub jitter_pp: f64,
    /// Cycle-to-cycle jitter: RMS of one period less the one before.
    pub c2c_rms: f64,
    /// Rise and fall times, 10 to 90% of the swing, averaged.
    pub rise: f64,
    pub fall: f64,
}

pub fn switching(t: &[f64], y: &[f64], from: f64, to: f64) -> Option<Switching> {
    let s = stats(t, y, from, to)?;
    let swing = s.pp();
    if swing <= 0.0 {
        return None;
    }
    let mid = s.min + 0.5 * swing;
    let hyst = 0.1 * swing;
    let up = crossings(t, y, mid, hyst, Some(true), from, to);
    let down = crossings(t, y, mid, hyst, Some(false), from, to);
    if up.len() < 3 {
        return None;
    }
    let periods: Vec<f64> = up.windows(2).map(|w| w[1] - w[0]).collect();
    let n = periods.len() as f64;
    let mean = periods.iter().sum::<f64>() / n;
    let var = periods.iter().map(|p| (p - mean).powi(2)).sum::<f64>() / n;
    let (pmin, pmax) = periods
        .iter()
        .fold((f64::MAX, f64::MIN), |(a, b), &p| (a.min(p), b.max(p)));
    let c2c: Vec<f64> = periods.windows(2).map(|w| w[1] - w[0]).collect();
    let c2c_rms = if c2c.is_empty() {
        0.0
    } else {
        (c2c.iter().map(|d| d * d).sum::<f64>() / c2c.len() as f64).sqrt()
    };
    // Each period's high time: its rising edge to the next falling one.
    let mut highs = Vec::new();
    for w in up.windows(2) {
        if let Some(&f) = down.iter().find(|&&f| f > w[0] && f < w[1]) {
            highs.push((f - w[0]) / (w[1] - w[0]));
        }
    }
    let duty = if highs.is_empty() {
        0.0
    } else {
        highs.iter().sum::<f64>() / highs.len() as f64
    };
    // 10-90% edges about each mid crossing.
    let (l10, l90) = (s.min + 0.1 * swing, s.min + 0.9 * swing);
    let edge = |times: &[f64], rising: bool| -> f64 {
        let half = 0.5 * mean;
        let mut v = Vec::new();
        for &c in times {
            let a = crossings(t, y, l10, 0.0, Some(rising), c - half, c + half);
            let b = crossings(t, y, l90, 0.0, Some(rising), c - half, c + half);
            let (Some(x10), Some(x90)) = (
                a.iter()
                    .copied()
                    .min_by(|p, q| (p - c).abs().total_cmp(&(q - c).abs())),
                b.iter()
                    .copied()
                    .min_by(|p, q| (p - c).abs().total_cmp(&(q - c).abs())),
            ) else {
                continue;
            };
            v.push((x90 - x10).abs());
        }
        if v.is_empty() {
            0.0
        } else {
            v.iter().sum::<f64>() / v.len() as f64
        }
    };
    Some(Switching {
        cycles: periods.len(),
        period: mean,
        freq: 1.0 / mean,
        duty,
        jitter_rms: var.sqrt(),
        jitter_pp: pmax - pmin,
        c2c_rms,
        rise: edge(&up, true),
        fall: edge(&down, false),
    })
}

/// How a signal settles onto `final_v` after `t0`: its 10-90% rise, the
/// time it reaches 90%, its overshoot past the final value, and when it
/// last leaves the band `final_v ± band` before `until`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Startup {
    pub final_v: f64,
    pub t10: Option<f64>,
    pub t90: Option<f64>,
    pub rise: Option<f64>,
    pub peak: f64,
    /// Past the final value, volts and percent of it (0 when none).
    pub overshoot: f64,
    pub overshoot_pct: f64,
    /// From t0 to staying within the band.
    pub settle: Option<f64>,
}

pub fn startup(
    t: &[f64],
    y: &[f64],
    t0: f64,
    until: f64,
    final_v: f64,
    band: f64,
) -> Option<Startup> {
    if t.len() < 2 || until <= t0 {
        return None;
    }
    let start = at(t, y, t0);
    let step = final_v - start;
    let first = |frac: f64| -> Option<f64> {
        let level = start + frac * step;
        let rising = step > 0.0;
        crossings(t, y, level, 0.0, Some(rising), t0, until)
            .first()
            .copied()
    };
    let (t10, t90) = (first(0.1), first(0.9));
    let s = stats(t, y, t0, until)?;
    let (peak, over) = if step >= 0.0 {
        (s.max, (s.max - final_v).max(0.0))
    } else {
        (s.min, (final_v - s.min).max(0.0))
    };
    // The last point outside the band; settled from the one after it.
    let mut settle = Some(0.0);
    for i in 0..t.len() {
        if t[i] < t0 || t[i] > until {
            continue;
        }
        if (y[i] - final_v).abs() > band {
            settle = t.get(i + 1).filter(|&&x| x <= until).map(|&x| x - t0);
        }
    }
    Some(Startup {
        final_v,
        t10: t10.map(|x| x - t0),
        t90: t90.map(|x| x - t0),
        rise: match (t10, t90) {
            (Some(a), Some(b)) => Some(b - a),
            _ => None,
        },
        peak,
        overshoot: over,
        overshoot_pct: if final_v.abs() > 0.0 {
            100.0 * over / final_v.abs()
        } else {
            0.0
        },
        settle,
    })
}

/// A load step at `t_step`: the level before and after, the largest dip
/// (or rise) past the new level, the overshoot the other way, and the
/// time to stay within `band` of the new level.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LoadStep {
    pub before: f64,
    pub after: f64,
    /// Furthest below and above the new level after the step (volts, 0
    /// when it stays on that side).
    pub undershoot: f64,
    pub overshoot: f64,
    pub recovery: Option<f64>,
}

pub fn load_step(
    t: &[f64],
    y: &[f64],
    t_step: f64,
    before: (f64, f64),
    after: (f64, f64),
    until: f64,
    band: f64,
) -> Option<LoadStep> {
    let b = stats(t, y, before.0, before.1)?;
    let a = stats(t, y, after.0, after.1)?;
    let s = stats(t, y, t_step, until)?;
    let mut recovery = Some(0.0);
    for i in 0..t.len() {
        if t[i] < t_step || t[i] > until {
            continue;
        }
        if (y[i] - a.avg).abs() > band {
            recovery = t.get(i + 1).filter(|&&x| x <= until).map(|&x| x - t_step);
        }
    }
    Some(LoadStep {
        before: b.avg,
        after: a.avg,
        undershoot: (a.avg - s.min).max(0.0),
        overshoot: (s.max - a.avg).max(0.0),
        recovery,
    })
}

/// What to measure on a power circuit's transient run. Nodes and parts
/// as the deck names them (nets `OUT`, `SW`; parts by designator).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PowerSetup {
    /// The output node.
    pub out: String,
    /// The input source (a V part).
    pub input: Option<String>,
    /// The loads on the output (R or I parts, or the load step).
    pub loads: Vec<String>,
    /// The switch node, for frequency, duty and jitter.
    pub sw: Option<String>,
    /// The power inductor.
    pub inductor: Option<String>,
    /// The steady-state window, seconds (default: the last 20% of the
    /// run, or of the run before the load step).
    pub from: Option<f64>,
    pub to: Option<f64>,
    /// Settling band, a fraction of the output (0.01 = ±1%), on top of
    /// half the ripple.
    pub tol: f64,
    /// A load step at this time: dip and recovery measured.
    pub step_at: Option<f64>,
    /// Ambient temperature, °C (default 25), and thermal resistances
    /// given per part (K/W): part temperatures from their losses.
    pub ambient: Option<f64>,
    pub rth: Vec<(String, f64)>,
}

/// The load step's source line for a deck: `I_LSTEP OUT 0 PULSE(i1 i2 at
/// rise rise width)` drawing i1 then i2 amps from `out`, back to i1 after
/// `width` seconds (0: stays).
pub fn load_step_line(out: &str, i1: f64, i2: f64, at: f64, rise: f64, width: f64) -> String {
    let w = if width > 0.0 { width } else { 1e3 };
    format!("I_LSTEP {out} 0 PULSE({i1:e} {i2:e} {at:e} {rise:e} {rise:e} {w:e} 1e4)")
}

/// One measured quantity: what, the value as text, and a note.
pub type Row = (String, String);

/// Engineering notation: 3.30 V, 12.5 mV, 1.20 MHz.
pub fn eng(v: f64, unit: &str) -> String {
    if !v.is_finite() {
        return format!("— {unit}");
    }
    let a = v.abs();
    let (k, p) = [
        (1e12, "T"),
        (1e9, "G"),
        (1e6, "M"),
        (1e3, "k"),
        (1.0, ""),
        (1e-3, "m"),
        (1e-6, "µ"),
        (1e-9, "n"),
        (1e-12, "p"),
        (1e-15, "f"),
    ]
    .into_iter()
    .find(|(k, _)| a >= *k * 0.9995)
    .unwrap_or((1e-15, "f"));
    let x = v / k;
    let d = if x.abs() >= 100.0 {
        1
    } else if x.abs() >= 10.0 {
        2
    } else {
        3
    };
    format!("{x:.d$} {p}{unit}")
}

/// The power circuit's measurements: output level and ripple, start-up,
/// switching and jitter, efficiency, the inductor, a load step. Rows
/// whose signals are missing are left out, with a note why.
pub fn power_report(r: &Results, d: &Deck, ps: &PowerSetup) -> Result<Vec<Row>, String> {
    let t = r.axis();
    if t.len() < 3 || r.complex {
        return Err("power measurements need a transient run".into());
    }
    let (t_start, t_end) = (t[0], t[t.len() - 1]);
    let vout = r
        .voltage(&ps.out)
        .ok_or(format!("no node {} in the results", ps.out))?;
    let span_end = ps
        .step_at
        .filter(|&s| s > t_start && s < t_end)
        .unwrap_or(t_end);
    let to = ps.to.unwrap_or(span_end).min(t_end);
    let from = ps.from.unwrap_or(to - 0.2 * (to - t_start)).max(t_start);
    let mut rows: Vec<Row> = Vec::new();
    let mut row = |a: &str, b: String| rows.push((a.to_string(), b));
    let s = stats(&t, &vout, from, to).ok_or("the window is empty")?;
    row("Window", format!("{} to {}", eng(from, "s"), eng(to, "s")));
    row("Vout average", eng(s.avg, "V"));
    row(
        "Ripple",
        format!(
            "{} p-p, {} RMS ({:.2}% p-p)",
            eng(s.pp(), "V"),
            eng(s.ac_rms, "V"),
            100.0 * s.pp() / s.avg.abs().max(1e-30)
        ),
    );
    row(
        "Vout min / max",
        format!("{} / {}", eng(s.min, "V"), eng(s.max, "V")),
    );
    let band = ps.tol.max(0.0) * s.avg.abs() + 0.5 * s.pp();
    if let Some(su) = startup(&t, &vout, t_start, span_end, s.avg, band) {
        let o = |x: Option<f64>| x.map_or("not reached".into(), |x| eng(x, "s"));
        row("Start-up: 10-90% rise", o(su.rise));
        row("Start-up: to 90%", o(su.t90));
        row(
            "Start-up: overshoot",
            format!("{} ({:.2}%)", eng(su.overshoot, "V"), su.overshoot_pct),
        );
        row(
            "Start-up: settled",
            format!("{} (±{})", o(su.settle), eng(band, "V")),
        );
    }
    if let Some(sw) = &ps.sw {
        match r.voltage(sw).and_then(|y| switching(&t, &y, from, to)) {
            Some(x) => {
                row(
                    "Switching",
                    format!(
                        "{}, duty {:.2}%, {} cycles",
                        eng(x.freq, "Hz"),
                        100.0 * x.duty,
                        x.cycles
                    ),
                );
                row(
                    "Period jitter",
                    format!(
                        "{} RMS, {} p-p; cycle to cycle {} RMS",
                        eng(x.jitter_rms, "s"),
                        eng(x.jitter_pp, "s"),
                        eng(x.c2c_rms, "s")
                    ),
                );
                row(
                    "Switch edges",
                    format!("rise {}, fall {}", eng(x.rise, "s"), eng(x.fall, "s")),
                );
            }
            None => row("Switching", format!("{sw}: under 3 cycles in the window")),
        }
    }
    let by_ref = |des: &str| {
        d.placed
            .iter()
            .find(|p| p.designator.eq_ignore_ascii_case(des) || p.name.eq_ignore_ascii_case(des))
    };
    // Power into an element (from its first node to its second): the
    // voltage across it times the current through it.
    let power = |des: &str| -> Option<f64> {
        let p = by_ref(des)?;
        let va = r.voltage(&p.nodes[0])?;
        let vb = r.voltage(p.nodes.get(1)?)?;
        let v: Vec<f64> = va.iter().zip(&vb).map(|(a, b)| a - b).collect();
        let pw: Vec<f64> = match r.current(&p.name) {
            Some(i) => v.iter().zip(&i).map(|(v, i)| v * i).collect(),
            None if p.name.starts_with('R') => {
                let rv = p.value?;
                v.iter().map(|v| v * v / rv).collect()
            }
            None => return None,
        };
        Some(stats(&t, &pw, from, to)?.avg)
    };
    let pin = ps.input.as_deref().and_then(|i| power(i).map(|p| -p));
    let mut pout = 0.0;
    let mut have_out = !ps.loads.is_empty();
    for l in &ps.loads {
        let p = if l.eq_ignore_ascii_case("I_LSTEP") {
            r.current("I_LSTEP").and_then(|i| {
                let pw: Vec<f64> = vout.iter().zip(&i).map(|(v, i)| v * i).collect();
                stats(&t, &pw, from, to).map(|s| s.avg)
            })
        } else {
            power(l)
        };
        match p {
            Some(p) => pout += p,
            None => {
                have_out = false;
                row(
                    "Output power",
                    format!("{l}: no current for it in the results"),
                );
            }
        }
    }
    if let Some(pi) = pin {
        row("Input power", eng(pi, "W"));
    } else if let Some(i) = &ps.input {
        row(
            "Input power",
            format!("{i}: no current for it in the results"),
        );
    }
    if have_out {
        row("Output power", eng(pout, "W"));
    }
    if let (Some(pi), true) = (pin, have_out) {
        if pi > 0.0 {
            row(
                "Efficiency",
                format!("{:.2}% (loss {})", 100.0 * pout / pi, eng(pi - pout, "W")),
            );
        }
    }
    if let Some(l) = &ps.inductor {
        let name = by_ref(l).map(|p| p.name.clone()).unwrap_or(l.clone());
        match r
            .current(&name)
            .and_then(|i| stats(&t, &i, from, to).map(|s| (s, i)))
        {
            Some((si, i)) => {
                let all = stats(&t, &i, t_start, t_end).unwrap_or(si);
                row(
                    "Inductor current",
                    format!(
                        "{} average, {} p-p ripple, peak {} (whole run {})",
                        eng(si.avg, "A"),
                        eng(si.pp(), "A"),
                        eng(si.max.abs().max(si.min.abs()), "A"),
                        eng(all.max.abs().max(all.min.abs()), "A")
                    ),
                );
            }
            None => row(
                "Inductor current",
                format!("{l}: no current in the results"),
            ),
        }
    }
    if let Some(ts) = ps.step_at.filter(|&s| s > t_start && s < t_end) {
        let pre = (ts - 0.2 * (ts - t_start)).max(t_start);
        let post = (t_end - 0.2 * (t_end - ts)).max(ts);
        if let Some(ls) = load_step(&t, &vout, ts, (pre, ts), (post, t_end), t_end, band) {
            row(
                "Load step",
                format!(
                    "{} → {} ({})",
                    eng(ls.before, "V"),
                    eng(ls.after, "V"),
                    eng(ls.after - ls.before, "V")
                ),
            );
            row(
                "Load step: undershoot / overshoot",
                format!("{} / {}", eng(ls.undershoot, "V"), eng(ls.overshoot, "V")),
            );
            row(
                "Load step: recovery",
                ls.recovery
                    .map_or("not within the band by the end".into(), |x| eng(x, "s")),
            );
        }
    }
    let lost: Vec<(String, f64)> = losses(r, d, from, to)
        .into_iter()
        .filter(|(p, w)| !ps.loads.iter().any(|l| l.eq_ignore_ascii_case(p)) && w.abs() > 1e-6)
        .collect();
    if !lost.is_empty() {
        let total: f64 = lost.iter().map(|x| x.1).sum();
        let parts: Vec<String> = lost
            .iter()
            .take(8)
            .map(|(p, w)| format!("{p} {}", eng(*w, "W")))
            .collect();
        row(
            "Losses by part",
            format!("{} (these {})", parts.join(", "), eng(total, "W")),
        );
        let ambient = ps.ambient.unwrap_or(25.0);
        let (heat, rated) = crate::spice_thermal::assess(
            &lost,
            |p| {
                d.placed
                    .iter()
                    .find(|x| x.designator.eq_ignore_ascii_case(p))
                    .map(|x| x.footprint.clone())
            },
            &ps.rth,
            ambient,
        );
        if !heat.is_empty() {
            let t: Vec<String> = heat
                .iter()
                .take(6)
                .map(|h| {
                    format!(
                        "{} {:.0} °C ({} × {:.0} K/W, {})",
                        h.part,
                        h.temp,
                        eng(h.loss, "W"),
                        h.rth,
                        h.from
                    )
                })
                .collect();
            row(
                &format!("Part temperatures (ambient {ambient:.0} °C)"),
                t.join("; "),
            );
        }
        let over: Vec<String> = rated
            .iter()
            .filter(|r| r.loss > 0.5 * r.rated)
            .map(|r| {
                format!(
                    "{} {} of {} ({}, {:.0}%)",
                    r.part,
                    eng(r.loss, "W"),
                    eng(r.rated, "W"),
                    r.size,
                    100.0 * r.loss / r.rated
                )
            })
            .collect();
        if !over.is_empty() {
            row("Resistors over half their rating", over.join("; "));
        }
    }
    for (n, v) in &r.measures {
        row(&format!(".meas {n}"), format!("{v:.6e}"));
    }
    Ok(rows)
}

/// The average power each part takes over [from, to], largest first:
/// resistors, capacitors and inductors with their parasitics (DCR, ESR),
/// diodes (V × I) and MOSFETs (drain to source); sources and parts whose
/// current the results lack are left out.
pub fn losses(r: &Results, d: &Deck, from: f64, to: f64) -> Vec<(String, f64)> {
    let t = r.axis();
    let mut out = Vec::new();
    for p in &d.placed {
        let kind = p.name.chars().next().unwrap_or(' ');
        if !matches!(kind, 'R' | 'C' | 'L' | 'D' | 'M') || p.nodes.len() < 2 {
            continue;
        }
        // Drain and source for a MOSFET, else the two ends.
        let (na, nb) = if kind == 'M' {
            (&p.nodes[0], &p.nodes[2.min(p.nodes.len() - 1)])
        } else {
            (&p.nodes[0], &p.nodes[1])
        };
        let (Some(va), Some(vb)) = (r.voltage(na), r.voltage(nb)) else {
            continue;
        };
        let i = match r.current(&p.name) {
            Some(i) => i,
            None if kind == 'R' => match p.value {
                Some(rv) if rv > 0.0 => va.iter().zip(&vb).map(|(a, b)| (a - b) / rv).collect(),
                _ => continue,
            },
            None => continue,
        };
        let pw: Vec<f64> = va
            .iter()
            .zip(&vb)
            .zip(&i)
            .map(|((a, b), i)| (a - b) * i)
            .collect();
        if let Some(s) = stats(&t, &pw, from, to) {
            out.push((p.designator.clone(), s.avg));
        }
    }
    // Loads are output, not loss: a resistor straight from the output to
    // ground is likely one, but which is the caller's to say; keep all,
    // largest first.
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

/// Quick measurements of any transient vector over [from, to]: average,
/// p-p, RMS and, when it switches, frequency, duty and jitter.
pub fn trace_report(t: &[f64], y: &[f64], from: f64, to: f64) -> Option<String> {
    let s = stats(t, y, from, to)?;
    let mut out = format!(
        "avg {:.6}, p-p {:.6}, RMS {:.6}, min {:.6}, max {:.6}",
        s.avg,
        s.pp(),
        s.rms,
        s.min,
        s.max
    );
    if let Some(x) = switching(t, y, from, to) {
        if x.cycles >= 3 {
            out += &format!(
                "; {}, duty {:.2}%, jitter {} RMS {} p-p",
                eng(x.freq, "Hz"),
                100.0 * x.duty,
                eng(x.jitter_rms, "s"),
                eng(x.jitter_pp, "s")
            );
        }
    }
    Some(out)
}

/// Every combination of the swept values: each sweep is a part's
/// designator and its values; a corner is a (designator, value) list.
pub fn corners(sweeps: &[(String, Vec<String>)]) -> Vec<Vec<(String, String)>> {
    let mut out: Vec<Vec<(String, String)>> = vec![Vec::new()];
    for (d, vals) in sweeps {
        let mut next = Vec::new();
        for c in &out {
            for v in vals {
                let mut c = c.clone();
                c.push((d.clone(), v.clone()));
                next.push(c);
            }
        }
        out = next;
    }
    out
}

/// The frequency response measured at each corner.
#[derive(Clone, Debug)]
pub struct FraSpec {
    pub freqs: Vec<f64>,
    pub amp: f64,
    pub settle: f64,
    pub cycles: f64,
    pub max_step: f64,
}

/// Runs every corner: the deck with the corner's values, then the power
/// report (with `power`) and the loop's margins (with `fra`) as rows.
/// `deck` builds the deck for the options and analysis; `progress` gets
/// (corners done, total) and stops the sweep when it returns false.
#[allow(clippy::too_many_arguments)]
pub fn run_corners(
    sim: crate::spice::Sim,
    exe: &std::path::Path,
    dir: &std::path::Path,
    base: &crate::spice::Options,
    analysis: &crate::spice::Analysis,
    corners: &[Vec<(String, String)>],
    power: Option<&PowerSetup>,
    fra: Option<&FraSpec>,
    deck: impl Fn(&crate::spice::Options, &crate::spice::Analysis) -> Deck,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Vec<Result<Vec<Row>, String>> {
    use crate::spice_loop as sl;
    let mut out = Vec::new();
    for (k, c) in corners.iter().enumerate() {
        if !progress(k, corners.len()) {
            break;
        }
        let o = crate::spice::Options {
            values: c.clone(),
            ..base.clone()
        };
        let one = || -> Result<Vec<Row>, String> {
            let mut rows = Vec::new();
            if let Some(ps) = power {
                let d = deck(&o, analysis);
                let (r, _) = crate::spice::run_with(sim, exe, &d.text, dir)?;
                rows.extend(power_report(&r, &d, ps)?);
            }
            if let Some(f) = fra {
                let t = sl::fra(
                    sim,
                    exe,
                    dir,
                    &f.freqs,
                    f.amp,
                    f.settle,
                    f.cycles,
                    f.max_step,
                    |inj, an| {
                        let oo = crate::spice::Options {
                            inject: inj.to_string(),
                            ..o.clone()
                        };
                        deck(&oo, an)
                    },
                    |_, _| true,
                )?;
                rows.extend(sl::report(&sl::margins(&t)));
            }
            Ok(rows)
        };
        out.push(one());
    }
    progress(out.len(), corners.len());
    out
}

/// Sweeps typed one a line as `PART=V1,V2,...` (blank lines skipped).
pub fn parse_sweeps(text: &str) -> Result<Vec<(String, Vec<String>)>, String> {
    let mut out = Vec::new();
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (d, vals) = l
            .split_once('=')
            .ok_or(format!("{l:?}: write PART=V1,V2,..."))?;
        let vals: Vec<String> = vals
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if d.trim().is_empty() || vals.is_empty() {
            return Err(format!("{l:?}: write PART=V1,V2,..."));
        }
        out.push((d.trim().to_string(), vals));
    }
    Ok(out)
}

/// The rows a corner table shows, in this order, when a corner has them.
pub const CORNER_ROWS: &[(&str, &str)] = &[
    ("Vout average", "Vout"),
    ("Ripple", "Ripple p-p"),
    ("Start-up: overshoot", "Start-up overshoot"),
    ("Efficiency", "Efficiency"),
    ("Load step: undershoot / overshoot", "Step under / over"),
    ("Load step: recovery", "Step recovery"),
    ("Crossover", "Crossover"),
    ("Phase margin", "Phase margin"),
    ("Gain margin", "Gain margin"),
];

/// A report value cut to its first figure ("85.6 mV p-p, 24 mV RMS (2.6%)"
/// gives "85.6 mV p-p"; "92.1% (loss 280 mW)" gives "92.1%").
pub fn short(v: &str) -> String {
    if v.contains("never") {
        return "outside the sweep".into();
    }
    let v = v.split(", ").next().unwrap_or(v);
    let v = match v.find(" (") {
        Some(i) => &v[..i],
        None => v,
    };
    v.trim().to_string()
}

/// One table of the corners: a header (swept parts, then the rows any
/// corner has) and a line per corner. `results` holds each corner's rows,
/// or why it failed.
pub fn corner_table(
    corners: &[Vec<(String, String)>],
    results: &[Result<Vec<Row>, String>],
) -> (Vec<String>, Vec<Vec<String>>) {
    let mut head: Vec<String> = corners
        .first()
        .map(|c| c.iter().map(|(d, _)| d.clone()).collect())
        .unwrap_or_default();
    let keys: Vec<(&str, &str)> = CORNER_ROWS
        .iter()
        .copied()
        .filter(|(k, _)| {
            results
                .iter()
                .any(|r| r.as_ref().is_ok_and(|r| r.iter().any(|(a, _)| a == k)))
        })
        .collect();
    head.extend(keys.iter().map(|(_, h)| h.to_string()));
    let lines = corners
        .iter()
        .zip(results)
        .map(|(c, r)| {
            let mut l: Vec<String> = c.iter().map(|(_, v)| v.clone()).collect();
            match r {
                Ok(rows) => l.extend(keys.iter().map(|(k, _)| {
                    rows.iter()
                        .find(|(a, _)| a == k)
                        .map_or("-".into(), |(_, v)| short(v))
                })),
                Err(e) => l.push(format!("failed: {e}")),
            }
            l
        })
        .collect();
    (head, lines)
}

/// The table as text, columns padded.
pub fn table_text(head: &[String], lines: &[Vec<String>]) -> String {
    let n = head.len();
    let mut w: Vec<usize> = head.iter().map(|h| h.chars().count()).collect();
    for l in lines {
        for (i, c) in l.iter().enumerate().take(n.saturating_sub(1)) {
            w[i] = w[i].max(c.chars().count());
        }
    }
    let fmt = |cells: &[String]| {
        let mut s = String::new();
        for (i, c) in cells.iter().enumerate() {
            if i + 1 < cells.len() && i < n {
                s += &format!("{c:<width$}  ", width = w[i]);
            } else {
                s += c;
            }
        }
        s.trim_end().to_string() + "\n"
    };
    let mut s = fmt(head);
    for l in lines {
        s += &fmt(l);
    }
    s
}

/// The table as CSV (cells with a comma or quote are quoted).
pub fn table_csv(head: &[String], lines: &[Vec<String>]) -> String {
    let cell = |c: &String| {
        if c.contains([',', '"']) {
            format!("\"{}\"", c.replace('"', "\"\""))
        } else {
            c.clone()
        }
    };
    let mut s = String::new();
    for l in std::iter::once(head).chain(lines.iter().map(|l| l.as_slice())) {
        s += &l.iter().map(cell).collect::<Vec<_>>().join(",");
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn corners_and_their_table() {
        let c = corners(&[
            ("V1".into(), vec!["DC 9".into(), "DC 16".into()]),
            ("R1".into(), vec!["1".into(), "10".into(), "100".into()]),
        ]);
        assert_eq!(c.len(), 6);
        assert_eq!(
            c[5],
            vec![("V1".into(), "DC 16".into()), ("R1".into(), "100".into())]
        );
        let ok: Vec<Row> = vec![
            ("Vout average".into(), "3.300 V".into()),
            ("Efficiency".into(), "92.10% (loss 282.9 mW)".into()),
        ];
        let res: Vec<Result<Vec<Row>, String>> = (0..6)
            .map(|i| {
                if i == 2 {
                    Err("no".into())
                } else {
                    Ok(ok.clone())
                }
            })
            .collect();
        let (h, l) = corner_table(&c, &res);
        assert_eq!(h, ["V1", "R1", "Vout", "Efficiency"]);
        assert_eq!(l[0], ["DC 9", "1", "3.300 V", "92.10%"]);
        assert_eq!(l[2], ["DC 9", "100", "failed: no"]);
        assert!(table_csv(&h, &l).starts_with("V1,R1,Vout,Efficiency\nDC 9,1,"));
        assert_eq!(short("85.6 mV p-p, 24 mV RMS (2.6%)"), "85.6 mV p-p");
    }

    use super::*;

    #[test]
    fn stats_of_a_sine_and_a_square() {
        let n = 10_000;
        let t: Vec<f64> = (0..=n).map(|i| i as f64 * 1e-6 / n as f64).collect();
        // 1 V + 0.1 V sine, 10 cycles.
        let y: Vec<f64> = t
            .iter()
            .map(|&x| 1.0 + 0.1 * (2.0 * std::f64::consts::PI * 1e7 * x).sin())
            .collect();
        let s = stats(&t, &y, 0.0, 1e-6).unwrap();
        assert!((s.avg - 1.0).abs() < 1e-6, "{s:?}");
        assert!((s.pp() - 0.2).abs() < 1e-5);
        assert!((s.ac_rms - 0.1 / 2f64.sqrt()).abs() < 1e-5);
        // A 1 MHz square, 30% duty, with jittered edges.
        let mut t = Vec::new();
        let mut y = Vec::new();
        for k in 0..20 {
            let j = if k % 2 == 0 { 1e-9 } else { -1e-9 };
            let t0 = k as f64 * 1e-6 + j;
            for (dt, v) in [(0.0, 0.0), (5e-9, 5.0), (300e-9, 5.0), (305e-9, 0.0)] {
                t.push(t0 + dt);
                y.push(v);
            }
        }
        let sw = switching(&t, &y, 0.0, 20e-6).unwrap();
        assert!((sw.freq - 1e6).abs() < 1e3, "{sw:?}");
        assert!((sw.duty - 0.3).abs() < 0.01, "{sw:?}");
        // Periods alternate 1 µs ± 2 ns: 2 ns RMS, 4 ns p-p.
        assert!((sw.jitter_rms - 2e-9).abs() < 1e-10, "{sw:?}");
        assert!((sw.jitter_pp - 4e-9).abs() < 1e-10, "{sw:?}");
        assert!((sw.rise - 4e-9).abs() < 1e-10, "{sw:?}");
    }

    #[test]
    fn startup_and_load_step() {
        // A second-order rise to 1 V with 10% overshoot by 1 ms, then a
        // 50 mV dip at 2 ms that recovers.
        let n = 30_000;
        let t: Vec<f64> = (0..=n).map(|i| i as f64 * 3e-3 / n as f64).collect();
        let zeta: f64 = 0.59;
        let wn = 2.0 * std::f64::consts::PI * 2e3;
        let wd = wn * (1.0 - zeta * zeta).sqrt();
        let y: Vec<f64> = t
            .iter()
            .map(|&x| {
                let mut v = 1.0
                    - (-zeta * wn * x).exp()
                        * ((wd * x).cos() + zeta / (1.0 - zeta * zeta).sqrt() * (wd * x).sin());
                if x > 2e-3 {
                    v -= 0.05 * (-(x - 2e-3) / 50e-6).exp();
                }
                v
            })
            .collect();
        let su = startup(&t, &y, 0.0, 2e-3, 1.0, 0.01).unwrap();
        assert!((su.overshoot_pct - 10.0).abs() < 0.5, "{su:?}");
        assert!(su.rise.unwrap() > 0.0 && su.t90.unwrap() < 0.3e-3, "{su:?}");
        assert!(
            su.settle.unwrap() > su.t90.unwrap() && su.settle.unwrap() < 1e-3,
            "{su:?}"
        );
        let ls = load_step(&t, &y, 2e-3, (1.8e-3, 2e-3), (2.8e-3, 3e-3), 3e-3, 0.01).unwrap();
        assert!((ls.undershoot - 0.05).abs() < 1e-3, "{ls:?}");
        // 50 mV e^(-t/50 µs) inside 10 mV after 50 µs·ln 5 = 80 µs.
        let rec = ls.recovery.unwrap();
        assert!((rec - 80.5e-6).abs() < 2e-6, "{rec}");
        assert_eq!(eng(0.0125, "V"), "12.50 mV");
        assert_eq!(eng(1.2e6, "Hz"), "1.200 MHz");
    }
}
