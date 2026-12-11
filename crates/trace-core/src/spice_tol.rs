//! Tolerance analysis of a SPICE circuit: parts given a tolerance
//! (`R1 R2=1%`, `C1=20%`, `V1=5%`) are run at random values within it
//! (Monte Carlo, uniform as LTspice's `mc()` or Gaussian with the
//! tolerance at 3 sigma) or at every combination of their extremes
//! (worst case), and each measurement's spread is reported.

use crate::spice::{self, Deck};
use crate::spice_meas::{self, Row};

/// A part's tolerance, as a fraction (0.01 for 1%).
#[derive(Clone, Debug, PartialEq)]
pub struct Tol {
    pub part: String,
    pub frac: f64,
}

/// How the values are drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Method {
    /// N runs, each value uniform within its tolerance.
    Uniform(usize),
    /// N runs, each value Gaussian with the tolerance at 3 sigma (cut
    /// there).
    Gauss(usize),
    /// Every combination of the extremes (2^parts runs).
    WorstCase,
}

/// The most parts worst case runs (2^8 = 256 runs).
pub const WORST_CASE_MAX: usize = 8;

/// Tolerances typed one group a line: `R1 R2=1%`, `C1, C2 = 20`
/// (percent; the % sign optional).
pub fn parse_tols(text: &str) -> Result<Vec<Tol>, String> {
    let mut out: Vec<Tol> = Vec::new();
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (parts, pct) = l
            .split_once('=')
            .ok_or(format!("{l:?}: write PARTS=TOL% (R1 R2=1%)"))?;
        let pct = pct.trim().trim_end_matches('%').trim();
        let pct: f64 = pct
            .parse()
            .map_err(|_| format!("{l:?}: {pct:?} is not a percentage"))?;
        if !(0.0..100.0).contains(&pct) {
            return Err(format!("{l:?}: the tolerance must be 0-100%"));
        }
        let mut any = false;
        for p in parts.split([' ', ',', ';']).filter(|p| !p.is_empty()) {
            any = true;
            out.retain(|t| !t.part.eq_ignore_ascii_case(p));
            out.push(Tol {
                part: p.to_string(),
                frac: pct / 100.0,
            });
        }
        if !any {
            return Err(format!("{l:?}: name the parts before ="));
        }
    }
    Ok(out)
}

/// A value scaled by `k`: the first number in it (after `DC`, for a
/// source) multiplied, the rest kept (`22uF Rser=5m` at 1.1 is
/// `2.42e-5 Rser=5m`; `DC 12` at 0.95 is `DC 11.4`). None when there
/// is no plain number to scale (a PULSE, a model name).
pub fn scale_value(v: &str, k: f64) -> Option<String> {
    let v = v.trim();
    let (head, rest) = match v.get(..2) {
        Some(h) if h.eq_ignore_ascii_case("DC") => ("DC ", v[2..].trim_start()),
        _ => ("", v),
    };
    let (word, tail) = match rest.find(char::is_whitespace) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    // A source's value must be all number (not PULSE(...) or SINE).
    if word.contains('(') {
        return None;
    }
    let x = spice::number(word)?;
    Some(format!("{head}{}{tail}", g(x * k)))
}

fn g(x: f64) -> String {
    // SPICE's suffixes, six significant figures: 80u, 22.77k, DC 11.4.
    let a = x.abs();
    let (k, p) = [
        (1e9, "g"),
        (1e6, "meg"),
        (1e3, "k"),
        (1.0, ""),
        (1e-3, "m"),
        (1e-6, "u"),
        (1e-9, "n"),
        (1e-12, "p"),
        (1e-15, "f"),
    ]
    .into_iter()
    .find(|(k, _)| a >= *k)
    .unwrap_or((1.0, ""));
    let r: f64 = format!("{:.5e}", x / k).parse().unwrap_or(x / k);
    format!("{r}{p}")
}

/// A small random generator (xorshift64*): the runs repeat for a seed.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.max(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    /// Uniform in [0, 1).
    pub fn uniform(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Standard normal (Box-Muller).
    pub fn normal(&mut self) -> f64 {
        let u = self.uniform().max(1e-300);
        let v = self.uniform();
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
}

/// The factor each part is run at, a list a run.
pub fn factors(tols: &[Tol], method: Method, seed: u64) -> Result<Vec<Vec<f64>>, String> {
    let mut rng = Rng::new(seed);
    Ok(match method {
        Method::Uniform(n) => (0..n)
            .map(|_| {
                tols.iter()
                    .map(|t| 1.0 + t.frac * (2.0 * rng.uniform() - 1.0))
                    .collect()
            })
            .collect(),
        Method::Gauss(n) => (0..n)
            .map(|_| {
                tols.iter()
                    .map(|t| 1.0 + t.frac * (rng.normal() / 3.0).clamp(-1.0, 1.0))
                    .collect()
            })
            .collect(),
        Method::WorstCase => {
            if tols.len() > WORST_CASE_MAX {
                return Err(format!(
                    "worst case of {} parts is {} runs: give at most {WORST_CASE_MAX}, or use Monte Carlo",
                    tols.len(),
                    1u64 << tols.len().min(63)
                ));
            }
            (0..1usize << tols.len())
                .map(|m| {
                    tols.iter()
                        .enumerate()
                        .map(|(i, t)| {
                            if m >> i & 1 == 1 {
                                1.0 + t.frac
                            } else {
                                1.0 - t.frac
                            }
                        })
                        .collect()
                })
                .collect()
        }
    })
}

/// Each run's values: (designator, value) with the factors applied to
/// the parts' values in the deck. Parts not in the deck, or whose value
/// has no number to scale, are an error.
pub fn runs(
    d: &Deck,
    tols: &[Tol],
    factors: &[Vec<f64>],
) -> Result<Vec<Vec<(String, String)>>, String> {
    let nominal: Vec<&str> = tols
        .iter()
        .map(|t| {
            d.placed
                .iter()
                .find(|p| p.designator.eq_ignore_ascii_case(&t.part))
                .ok_or(format!("no part {} in the deck", t.part))
                .and_then(|p| {
                    // A diode's or transistor's value is a model name.
                    if p.name.starts_with(['R', 'C', 'L', 'V', 'I']) {
                        Ok(p.text.as_str())
                    } else {
                        Err(format!(
                            "{}: only R, C, L and source values can vary (a model's parameters go in its .model line)",
                            t.part
                        ))
                    }
                })
        })
        .collect::<Result<_, _>>()?;
    for (t, v) in tols.iter().zip(&nominal) {
        if scale_value(v, 1.0).is_none() {
            return Err(format!("{}: its value {v:?} has no number to vary", t.part));
        }
    }
    Ok(factors
        .iter()
        .map(|f| {
            tols.iter()
                .zip(&nominal)
                .zip(f)
                .map(|((t, v), k)| (t.part.clone(), scale_value(v, *k).unwrap_or_default()))
                .collect()
        })
        .collect())
}

/// A number read back from a report value ("68.50 mV p-p" is 0.0685,
/// "92.10%" is 92.1, "41.0°" is 41).
pub fn read_eng(s: &str) -> Option<f64> {
    let s = spice_meas::short(s);
    let s = s.trim();
    let n = s
        .char_indices()
        .take_while(|(i, c)| {
            c.is_ascii_digit() || *c == '.' || (*i == 0 && (*c == '-' || *c == '+'))
        })
        .count();
    let x: f64 = s.get(..n)?.parse().ok()?;
    let rest = s[n..].trim_start();
    let mut ch = rest.chars();
    let k = match (ch.next(), ch.next()) {
        (Some(p), Some(u)) if u.is_alphabetic() || u == 'Ω' => match p {
            'T' => 1e12,
            'G' => 1e9,
            'M' => 1e6,
            'k' => 1e3,
            'm' => 1e-3,
            'µ' | 'u' => 1e-6,
            'n' => 1e-9,
            'p' => 1e-12,
            'f' => 1e-15,
            _ => 1.0,
        },
        _ => 1.0,
    };
    Some(x * k)
}

/// The spread of one measurement over the runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Spread {
    pub name: String,
    pub unit: String,
    pub n: usize,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub sigma: f64,
    /// The run (index) at the minimum and at the maximum.
    pub at_min: usize,
    pub at_max: usize,
}

/// The unit a report value is in, after its number and prefix.
fn unit_of(v: &str) -> String {
    let s = spice_meas::short(v);
    let u: String = s
        .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-' || c == '+')
        .trim()
        .to_string();
    let mut ch = u.chars();
    match (ch.next(), ch.clone().next()) {
        (Some(p), Some(_)) if "TGMkmµunpf".contains(p) => ch.collect(),
        _ => u,
    }
}

/// Each measurement's spread over the runs that worked (the rows of
/// spice_meas::CORNER_ROWS that read as numbers).
pub fn spreads(results: &[Result<Vec<Row>, String>]) -> Vec<Spread> {
    let mut out = Vec::new();
    for (key, name) in spice_meas::CORNER_ROWS {
        let mut xs: Vec<(usize, f64)> = Vec::new();
        let mut unit = String::new();
        for (i, r) in results.iter().enumerate() {
            let Ok(rows) = r else { continue };
            if let Some((_, v)) = rows.iter().find(|(k, _)| k == key) {
                if let Some(x) = read_eng(v) {
                    if unit.is_empty() {
                        unit = unit_of(v);
                    }
                    xs.push((i, x));
                }
            }
        }
        if xs.is_empty() {
            continue;
        }
        let n = xs.len() as f64;
        let mean = xs.iter().map(|x| x.1).sum::<f64>() / n;
        let sigma = if xs.len() > 1 {
            (xs.iter().map(|x| (x.1 - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt()
        } else {
            0.0
        };
        let lo = xs.iter().min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        let hi = xs.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        out.push(Spread {
            name: name.to_string(),
            unit,
            n: xs.len(),
            min: lo.1,
            max: hi.1,
            mean,
            sigma,
            at_min: lo.0,
            at_max: hi.0,
        });
    }
    out
}

/// The spreads as a table: measurement, min, mean, max, sigma, runs.
pub fn spread_table(s: &[Spread]) -> (Vec<String>, Vec<Vec<String>>) {
    let f = |x: f64, u: &str| {
        if u == "%" || u == "°" {
            format!("{x:.2}{u}")
        } else {
            spice_meas::eng(x, u)
        }
    };
    let head = ["Measurement", "Min", "Mean", "Max", "σ", "Runs"]
        .map(String::from)
        .to_vec();
    let lines = s
        .iter()
        .map(|s| {
            vec![
                s.name.clone(),
                f(s.min, &s.unit),
                f(s.mean, &s.unit),
                f(s.max, &s.unit),
                f(s.sigma, &s.unit),
                s.n.to_string(),
            ]
        })
        .collect();
    (head, lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_scale_and_parse() {
        assert_eq!(scale_value("10k", 1.01).as_deref(), Some("10.1k"));
        assert_eq!(scale_value("DC 12", 0.95).as_deref(), Some("DC 11.4"));
        assert_eq!(
            scale_value("22uF Rser=5m", 1.1).as_deref(),
            Some("24.2u Rser=5m")
        );
        assert_eq!(scale_value("PULSE(0 5 0 1n)", 1.1), None);
        let t = parse_tols("R1 R2=1%\nC1, C2 = 20\nR1=5").unwrap();
        assert_eq!(t.len(), 4);
        assert_eq!(t.iter().find(|t| t.part == "R1").unwrap().frac, 0.05);
        assert!(parse_tols("R1").is_err());
        assert_eq!(read_eng("68.50 mV p-p"), Some(0.0685));
        assert_eq!(read_eng("92.10% (loss 1 W)"), Some(92.1));
        assert_eq!(read_eng("41.0° (marginal)"), Some(41.0));
        assert_eq!(read_eng("1.200 MHz"), Some(1.2e6));
        assert_eq!(unit_of("68.50 mV p-p"), "V p-p");
        assert_eq!(unit_of("92.10%"), "%");
    }

    #[test]
    fn worst_case_and_monte_carlo_factors() {
        let t = parse_tols("R1=1%\nR2=10%").unwrap();
        let w = factors(&t, Method::WorstCase, 1).unwrap();
        assert_eq!(w.len(), 4);
        assert!(w.contains(&vec![0.99, 1.1]));
        let u = factors(&t, Method::Uniform(500), 7).unwrap();
        assert!(u
            .iter()
            .all(|f| (0.99..=1.01).contains(&f[0]) && (0.9..=1.1).contains(&f[1])));
        let mean = u.iter().map(|f| f[1]).sum::<f64>() / 500.0;
        assert!((mean - 1.0).abs() < 0.01, "{mean}");
        let g = factors(&t, Method::Gauss(2000), 3).unwrap();
        let sd = (g.iter().map(|f| (f[1] - 1.0).powi(2)).sum::<f64>() / 2000.0).sqrt();
        assert!((sd - 0.1 / 3.0).abs() < 0.004, "{sd}");
        let many: Vec<Tol> = (0..9)
            .map(|i| Tol {
                part: format!("R{i}"),
                frac: 0.01,
            })
            .collect();
        assert!(factors(&many, Method::WorstCase, 1).is_err());
    }

    #[test]
    fn spreads_of_runs() {
        let r: Vec<Result<Vec<Row>, String>> = vec![
            Ok(vec![("Vout average".into(), "3.300 V".into())]),
            Ok(vec![("Vout average".into(), "3.400 V".into())]),
            Err("no".into()),
            Ok(vec![("Vout average".into(), "3.200 V".into())]),
        ];
        let s = spreads(&r);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].at_min, s[0].at_max, s[0].n), (3, 1, 3));
        assert!((s[0].mean - 3.3).abs() < 1e-9);
        assert!((s[0].sigma - 0.1).abs() < 1e-9);
        assert_eq!(s[0].unit, "V");
    }
}
