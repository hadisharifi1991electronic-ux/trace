//! Filters of parts: LC ladders, and ladders of crystals.

use crate::filter::{Band, Shape};
use crate::filter_copper::{cost, descend, size};
use faer::c64;
use std::f64::consts::PI;

fn c(re: f64, im: f64) -> c64 {
    c64::new(re, im)
}

/// One branch's parts (henry, farad, ohm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    L(f64),
    C(f64),
    /// L and C one after the other.
    Series(f64, f64),
    /// L and C side by side.
    Tank(f64, f64),
    Crystal(Crystal),
}

/// A quartz crystal's equivalent circuit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crystal {
    /// Series resonance, Hz.
    pub fs: f64,
    /// Motional inductance (henry) and resistance (ohm).
    pub lm: f64,
    pub rm: f64,
    /// The holder's capacitance, farad.
    pub c0: f64,
}

impl Crystal {
    pub fn cm(&self) -> f64 {
        1.0 / ((2.0 * PI * self.fs).powi(2) * self.lm)
    }

    /// From the series to the parallel resonance, Hz.
    pub fn span(&self) -> f64 {
        self.fs * ((1.0 + self.cm() / self.c0).sqrt() - 1.0)
    }

    pub fn q(&self) -> f64 {
        2.0 * PI * self.fs * self.lm / self.rm
    }

    fn z(&self, hz: f64, loss: bool) -> c64 {
        let w = 2.0 * PI * hz;
        // (Near resonance the two reactances all but cancel: written so
        // that nothing is lost to rounding.)
        let x = 2.0 * PI * self.lm * (hz - self.fs) * (hz + self.fs) / hz;
        let m = c(if loss { self.rm } else { 0.0 }, x);
        let one = c(1.0, 0.0);
        m / (one + m * c(0.0, w * self.c0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Branch {
    pub shunt: bool,
    pub part: Part,
}

/// Branches in a row between two ports of `r` ohm.
#[derive(Clone, Debug, PartialEq)]
pub struct Ladder {
    pub branches: Vec<Branch>,
    pub r: f64,
    /// The parts' own Q.
    pub ql: f64,
    pub qc: f64,
}

impl Ladder {
    fn z(&self, p: Part, hz: f64, loss: bool) -> c64 {
        let w = 2.0 * PI * hz;
        let lost = |x: f64, q: f64| if loss { x / q } else { 0.0 };
        let l = |v: f64| c(lost(w * v, self.ql), w * v);
        let k = |v: f64| c(lost(1.0 / (w * v), self.qc), -1.0 / (w * v));
        match p {
            Part::L(v) => l(v),
            Part::C(v) => k(v),
            Part::Series(a, b) => l(a) + k(b),
            Part::Tank(a, b) => {
                let (a, b) = (l(a), k(b));
                a * b / (a + b)
            }
            Part::Crystal(x) => x.z(hz, loss),
        }
    }

    /// S11 and S21 at `hz`.
    pub fn s(&self, hz: f64, loss: bool) -> [c64; 2] {
        let one = c(1.0, 0.0);
        let r = c(self.r, 0.0);
        // Back from the load: voltage and current at each branch.
        let (mut v, mut i) = (one, one / r);
        for b in self.branches.iter().rev() {
            let z = self.z(b.part, hz, loss);
            if b.shunt {
                i += v / z;
            } else {
                v += i * z;
            }
        }
        let (a, d) = (v + i * r, v - i * r);
        [d / a, c(2.0, 0.0) / a]
    }

    pub fn response(&self, hz: &[f64]) -> Vec<[f64; 2]> {
        (hz.iter())
            .map(|f| self.s(*f, true).map(|v| 20.0 * size(v).max(1e-10).log10()))
            .collect()
    }

    /// The same with the nearest E24 values.
    pub fn standard(&self) -> Ladder {
        let mut l = self.clone();
        for b in &mut l.branches {
            b.part = match b.part {
                Part::L(v) => Part::L(e24(v)),
                Part::C(v) => Part::C(e24(v)),
                Part::Series(a, b) => Part::Series(e24(a), e24(b)),
                Part::Tank(a, b) => Part::Tank(e24(a), e24(b)),
                x => x,
            };
        }
        l
    }

    /// Each part as text: "L1 series 12.3 nH".
    pub fn list(&self) -> Vec<(String, String)> {
        let (mut nl, mut nc, mut nx) = (0, 0, 0);
        let mut out = Vec::new();
        for b in &self.branches {
            let way = if b.shunt { "to ground" } else { "in line" };
            let mut l = |v: f64, how: &str, out: &mut Vec<(String, String)>| {
                nl += 1;
                out.push((format!("L{nl}"), format!("{}H {way}{how}", si(v))));
            };
            let mut k = |v: f64, how: &str, out: &mut Vec<(String, String)>| {
                nc += 1;
                out.push((format!("C{nc}"), format!("{}F {way}{how}", si(v))));
            };
            match b.part {
                Part::L(v) => l(v, "", &mut out),
                Part::C(v) => k(v, "", &mut out),
                Part::Series(x, y) | Part::Tank(x, y) => {
                    l(x, "", &mut out);
                    let how = if matches!(b.part, Part::Tank(..)) {
                        ", beside it"
                    } else {
                        ", after it"
                    };
                    k(y, how, &mut out);
                }
                Part::Crystal(x) => {
                    nx += 1;
                    out.push((
                        format!("X{nx}"),
                        format!("{:.6} MHz crystal {way}", x.fs / 1e6),
                    ));
                }
            }
        }
        out
    }

    /// The circuit as a SPICE deck with an AC sweep: V(out) in dB over
    /// V(in) unloaded, plus 6 dB, is S21.
    pub fn deck(&self, title: &str, lo: f64, hi: f64) -> String {
        let mut o = format!(
            "* {}\nV1 src 0 AC 2\nR1 src n0 {}\n",
            title.replace('\n', " "),
            self.r
        );
        let (mut at, mut mid) = (0, 0);
        for (k, b) in self.branches.iter().enumerate() {
            let k = k + 1;
            let from = format!("n{at}");
            let to = if b.shunt {
                "0".to_string()
            } else {
                at += 1;
                format!("n{at}")
            };
            let mut inner = || {
                mid += 1;
                format!("m{mid}")
            };
            o += &match b.part {
                Part::L(v) => format!("L{k} {from} {to} {v:.6e}\n"),
                Part::C(v) => format!("C{k} {from} {to} {v:.6e}\n"),
                Part::Tank(x, y) => {
                    format!("L{k} {from} {to} {x:.6e}\nC{k} {from} {to} {y:.6e}\n")
                }
                Part::Series(x, y) => {
                    let m = inner();
                    format!("L{k} {from} {m} {x:.6e}\nC{k} {m} {to} {y:.6e}\n")
                }
                Part::Crystal(x) => {
                    let (a, b) = (inner(), inner());
                    format!(
                        "L{k} {from} {a} {:.9e}\nC{k} {a} {b} {:.9e}\nR{k}m {b} {to} {}\nC{k}p {from} {to} {:.6e}\n",
                        x.lm, x.cm(), x.rm, x.c0
                    )
                }
            };
        }
        o += &format!(
            "R2 n{at} 0 {}\n.ac lin 1001 {lo:.9e} {hi:.9e}\n.print ac vdb(n{at})\n.end\n",
            self.r
        );
        o
    }
}

/// The nearest value of the E24 series.
fn e24(v: f64) -> f64 {
    const E: [f64; 25] = [
        1.0, 1.1, 1.2, 1.3, 1.5, 1.6, 1.8, 2.0, 2.2, 2.4, 2.7, 3.0, 3.3, 3.6, 3.9, 4.3, 4.7, 5.1,
        5.6, 6.2, 6.8, 7.5, 8.2, 9.1, 10.0,
    ];
    let d = 10f64.powf(v.log10().floor());
    let far = |e: &f64| (v / (e * d)).ln().abs();
    (E.iter())
        .min_by(|a, b| far(a).total_cmp(&far(b)))
        .map_or(v, |e| e * d)
}

/// "12.3 n".
pub fn si(v: f64) -> String {
    let (k, u) = match v.abs() {
        x if x >= 1.0 => (1.0, ""),
        x if x >= 1e-3 => (1e3, "m"),
        x if x >= 1e-6 => (1e6, "µ"),
        x if x >= 1e-9 => (1e9, "n"),
        _ => (1e12, "p"),
    };
    let v = v * k;
    let d = if v >= 100.0 {
        0
    } else if v >= 10.0 {
        1
    } else {
        2
    };
    format!("{v:.d$} {u}")
}

/// What an LC ladder lets through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pass {
    Low,
    High,
    Band,
    Stop,
}

impl Pass {
    pub const ALL: [Pass; 4] = [Pass::Low, Pass::High, Pass::Band, Pass::Stop];

    pub fn label(self) -> &'static str {
        match self {
            Pass::Low => "Low-pass",
            Pass::High => "High-pass",
            Pass::Band => "Band-pass",
            Pass::Stop => "Band-stop",
        }
    }
}

/// The order an equal-ripple filter between equal ports needs: odd.
fn odd(shape: Shape, n: usize) -> usize {
    match shape {
        Shape::Chebyshev(_) => n | 1,
        Shape::Butterworth => n.max(1),
    }
}

/// An LC ladder. A low-pass has its edge at `band.hi`, a high-pass at
/// `band.lo` (GHz). `coil` starts it with an inductor in line rather than a
/// capacitor to ground.
pub fn lc(pass: Pass, band: Band, r: f64, coil: bool) -> Result<Ladder, String> {
    let low = !matches!(pass, Pass::High) && band.hi <= 0.0;
    let two = matches!(pass, Pass::Band | Pass::Stop);
    if r.is_nan()
        || r <= 0.0
        || low
        || (pass != Pass::Low && band.lo <= 0.0)
        || (two && band.hi <= band.lo)
    {
        return Err(
            "The band and the ports must be positive, the upper edge over the lower.".into(),
        );
    }
    let n = odd(band.shape, band.order);
    let g = band.shape.g(n);
    let edge = 2e9
        * PI
        * match pass {
            Pass::Low => band.hi,
            Pass::High => band.lo,
            _ => band.f0(),
        };
    let d = if two { band.fbw() } else { 1.0 };
    let branches = (0..n)
        .map(|i| {
            let g = g[i + 1];
            let line = i.is_multiple_of(2) == coil;
            // In line: a reactance over r; to ground: a susceptance times r.
            let (l, k) = (r / edge, 1.0 / (r * edge));
            let part = match (pass, line) {
                (Pass::Low, true) => Part::L(g * l),
                (Pass::Low, false) => Part::C(g * k),
                (Pass::High, true) => Part::C(k / g),
                (Pass::High, false) => Part::L(l / g),
                (Pass::Band, true) => Part::Series(g * l / d, k * d / g),
                (Pass::Band, false) => Part::Tank(l * d / g, g * k / d),
                (Pass::Stop, true) => Part::Tank(g * l * d, k / (g * d)),
                (Pass::Stop, false) => Part::Series(l / (g * d), g * k * d),
            };
            Branch { shunt: !line, part }
        })
        .collect();
    Ok(Ladder {
        branches,
        r,
        ql: 50.0,
        qc: 400.0,
    })
}

/// A crystal ladder: like crystals in line, capacitors to ground between
/// them, and capacitors in line that bring every mesh to one frequency.
#[derive(Clone, Debug)]
pub struct CrystalFilter {
    pub crystal: Crystal,
    pub ladder: Ladder,
    /// Mid-band, Hz: a little over the crystals' series resonance.
    pub f0: f64,
    pub width: f64,
    pub miss: f64,
}

impl CrystalFilter {
    /// `width` Hz between the band's edges.
    pub fn design(
        x: Crystal,
        shape: Shape,
        order: usize,
        width: f64,
    ) -> Result<CrystalFilter, String> {
        if [x.fs, x.lm, x.rm, x.c0, width]
            .iter()
            .any(|v| v.is_nan() || *v <= 0.0)
            || order < 2
        {
            return Err("The crystal's values and the width must be positive.".into());
        }
        let most = 0.45 * x.span();
        if width > most {
            return Err(format!(
                "Such crystals reach {:.1} kHz at most: their two resonances lie only {:.1} kHz apart.",
                most / 1e3,
                x.span() / 1e3
            ));
        }
        let n = order;
        let g = shape.g(n);
        let cm = x.cm();
        // Mesh by mesh (Dishal): coupling by the shared capacitor.
        let elast = |i: usize| {
            // Cm over the capacitor between crystals i and i + 1.
            width / x.fs / (g[i + 1] * g[i + 2]).sqrt()
        };
        let sums: Vec<f64> = (0..n)
            .map(|i| {
                let l = if i > 0 { elast(i - 1) } else { 0.0 };
                let r = if i + 1 < n { elast(i) } else { 0.0 };
                l + r
            })
            .collect();
        let top = sums.iter().copied().fold(0.0, f64::max);
        let half = n.div_ceil(2);
        // Dials: the capacitors to ground (log), what each mesh needs in
        // line (in bandwidths), the ports (log), the middle (in bandwidths).
        let mut x0: Vec<f64> = (0..n - 1)
            .take((n - 1).div_ceil(2))
            .map(|i| (cm / elast(i)).ln())
            .collect();
        let nc = x0.len();
        x0.extend((0..half).map(|i| (top - sums[i]) * x.fs / width));
        x0.push((2.0 * PI * width * x.lm / (g[0] * g[1])).ln());
        x0.push(top * x.fs / width / 2.0);
        let build = |d: &[f64], floor: f64| -> (Ladder, f64) {
            let pick = |v: &[f64], n: usize, i: usize| v[i.min(n - 1 - i)];
            let mut b = Vec::new();
            for i in 0..n {
                let e = (pick(&d[nc..nc + half], n, i) - floor) * width / x.fs;
                if e.abs() > 1e-9 {
                    b.push(Branch {
                        shunt: false,
                        part: Part::C(cm / e),
                    });
                }
                b.push(Branch {
                    shunt: false,
                    part: Part::Crystal(x),
                });
                if i + 1 < n {
                    b.push(Branch {
                        shunt: true,
                        part: Part::C(pick(&d[..nc], n - 1, i).exp()),
                    });
                }
            }
            let l = Ladder {
                branches: b,
                r: d[nc + half].exp(),
                ql: 100.0,
                qc: 1000.0,
            };
            (l, x.fs + d[nc + half + 1] * width)
        };
        let grid: Vec<f64> = (-24..=24).map(|i| 1.6 * f64::from(i) / 24.0).collect();
        // One mesh keeps nothing in line; which one shows after a fit.
        let run = |x0: Vec<f64>, fixed: Option<usize>| {
            let off = |d: &[f64]| -> Vec<f64> {
                let mut d = d.to_vec();
                if let Some(k) = fixed {
                    d[nc + k] = 0.0;
                }
                let (l, f0) = build(&d, 0.0);
                (grid.iter())
                    .flat_map(|u| {
                        let t = 10f64.powf(-shape.loss_db(n, *u) / 10.0);
                        let s = l.s(f0 + u * width / 2.0, false);
                        let k = if u.abs() <= 1.0 { 1.0 } else { 0.3 };
                        [
                            k * (size(s[0]) - (1.0 - t).max(0.0).sqrt()),
                            k * (size(s[1]) - t.sqrt()),
                        ]
                    })
                    .collect()
            };
            descend(x0, off, |_| 0.2, 60)
        };
        let start = (0..half).min_by(|a, b| x0[nc + a].total_cmp(&x0[nc + b]));
        let (mut d, mut r) = run(x0, start);
        if let Some(k) = start {
            d[nc + k] = 0.0;
        }
        for _ in 0..3 {
            let k = (0..half)
                .min_by(|a, b| d[nc + a].total_cmp(&d[nc + b]))
                .unwrap_or(0);
            let low = d[nc + k];
            if low >= -1e-6 {
                break;
            }
            // A negative capacitor cannot be had: raise every mesh alike.
            for v in &mut d[nc..nc + half] {
                *v -= low;
            }
            d[nc + half + 1] -= low / 2.0;
            (d, r) = run(d, Some(k));
            d[nc + k] = 0.0;
        }
        let (ladder, f0) = build(&d, 0.0);
        Ok(CrystalFilter {
            crystal: x,
            ladder,
            f0,
            width,
            miss: (cost(&r) / r.len() as f64).sqrt(),
        })
    }
}

/// Two parts that take `r` ohm (the filter's) down or up to `z0`: the one
/// across the higher side and the one in line, at `hz`.
pub fn l_match(r: f64, z0: f64, hz: f64) -> Option<(f64, f64)> {
    let (hi, lo) = (r.max(z0), r.min(z0));
    let q = (hi / lo - 1.0).max(0.0).sqrt();
    (q > 0.01).then(|| (q / (2.0 * PI * hz * hi), q * lo / (2.0 * PI * hz)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lc_ladders_are_the_prototype() {
        let band = Band {
            shape: Shape::Chebyshev(0.1),
            order: 5,
            lo: 0.1,
            hi: 0.14,
        };
        for pass in Pass::ALL {
            for coil in [false, true] {
                let l = lc(pass, band, 50.0, coil).unwrap();
                for f in [0.03, 0.09, 0.1, 0.11, 0.12, 0.14, 0.2] {
                    let w = match pass {
                        Pass::Low => f / band.hi,
                        Pass::High => band.lo / f,
                        Pass::Band => band.to_low_pass(f),
                        Pass::Stop => 1.0 / band.to_low_pass(f),
                    };
                    let want = -band.shape.loss_db(5, w);
                    let got = 20.0 * size(l.s(f * 1e9, false)[1]).log10();
                    assert!((got - want).abs() < 1e-6, "{pass:?} {f}: {got} {want}");
                }
            }
        }
        assert!((e24(4.99e-9) * 1e9 - 5.1).abs() < 1e-9);
    }

    #[test]
    fn a_crystal_ladder_reaches_the_ideal_response() {
        // A 9 MHz HC-49 crystal, for 2.4 kHz of speech.
        let x = Crystal {
            fs: 8.9985e6,
            lm: 14e-3,
            rm: 10.0,
            c0: 3.5e-12,
        };
        // Half of Cm / C0 (22.3 fF over 3.5 pF) of its frequency.
        assert!((x.span() - 28.7e3).abs() < 200.0, "{}", x.span());
        for (n, shape) in [
            (4, Shape::Chebyshev(0.1)),
            (6, Shape::Chebyshev(0.1)),
            (8, Shape::Butterworth),
        ] {
            let p = CrystalFilter::design(x, shape, n, 2400.0).unwrap();
            println!("{n}: miss {:.4} r {:.1} f0 {:.0}", p.miss, p.ladder.r, p.f0);
            for l in p.ladder.list() {
                println!("   {} {}", l.0, l.1);
            }
            let at = |d: f64| p.ladder.response(&[p.f0 + d])[0];
            println!(
                "   {:.1?} {:.1?} {:.1?} {:.1?}",
                at(-3600.0),
                at(0.0),
                at(1200.0),
                at(3600.0)
            );
            assert!(p.miss < 0.03, "{n}: {}", p.miss);
            assert!((p.ladder.branches.iter()).all(|b| !matches!(b.part, Part::C(v) if v <= 0.0)));
        }
        assert!(CrystalFilter::design(x, Shape::Butterworth, 4, 40e3).is_err());
    }
}
