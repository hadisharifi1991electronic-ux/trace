//! What a part known by its S-parameters does to data: its impedance along
//! the way as a TDR shows it, and its eye ([`crate::eye`]). A connector's
//! pair, or a .s2p or .s4p file.

use crate::eye::{self, Aggressor, EyeResult, EyeSetup};
use crate::fdtd::Cx;
use crate::pathloss::Report;
use crate::pinfield::Seen;
use crate::touchstone::Network;
use std::f64::consts::PI;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Channel {
    pub name: String,
    /// What its first and its second end are called; data goes to the first.
    pub ends: [String; 2],
    /// GHz, evenly spaced from zero.
    pub f: Vec<f64>,
    /// Sent back at the first end, passed on, sent back at the second.
    pub back: Vec<Cx>,
    pub on: Vec<Cx>,
    pub back2: Vec<Cx>,
    /// The neighbours, and what the first end hears of each one sending
    /// from there and from the second end.
    pub heard: Vec<(String, Vec<Cx>, Vec<Cx>)>,
    pub z: f64,
}

/// A TDR's picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tdr {
    /// Time there and back (ps; 0: the middle of the edge at the port).
    pub t: Vec<f64>,
    /// Impedance, ohm.
    pub z: Vec<f64>,
    /// The edge, 20 to 80 %, ps.
    pub rise: f64,
    /// Lowest and highest, ohm, after the edge has gone in.
    pub low: f64,
    pub high: f64,
}

fn conj(a: Cx) -> Cx {
    Cx::new(a.re, -a.im)
}

/// The curves at every multiple of one step. A part's delay turns S fast:
/// it is taken out to go between two points, and put back.
fn even(f: &[f64], curves: &mut [&mut Vec<Cx>]) -> Result<Vec<f64>, String> {
    // (A file's point at 0 is no use to the series.)
    let from = f.partition_point(|f| *f < 1e-9);
    let f = &f[from..];
    if f.len() < 4 || f.windows(2).any(|w| w[1] <= w[0]) {
        return Err("too few frequencies, or out of order".into());
    }
    for c in curves.iter_mut() {
        c.drain(..from);
    }
    let step = f[0];
    if (f.iter().enumerate()).all(|(k, f)| (f - step * (k + 1) as f64).abs() < 1e-4 * step) {
        return Ok(f.to_vec());
    }
    let top = f[f.len() - 1];
    let step = (f.windows(2).map(|w| w[1] - w[0])).fold(f64::MAX, f64::min);
    let n = (top / step + 1e-6).floor() as usize;
    if n > 20_000 {
        return Err("the frequencies are too unevenly spaced".into());
    }
    let out: Vec<f64> = (1..=n).map(|k| top * k as f64 / n as f64).collect();
    for c in curves.iter_mut() {
        // The mean delay, ns: weighted by what passes.
        let (mut turn, mut all) = (0.0, 0.0);
        for k in 1..f.len() {
            let d = c[k].mul(conj(c[k - 1]));
            let w = d.abs();
            turn -= w * d.im.atan2(d.re) / (2.0 * PI * (f[k] - f[k - 1]));
            all += w;
        }
        let delay = if all > 0.0 { turn / all } else { 0.0 };
        let still: Vec<Cx> = (f.iter().zip(c.iter()))
            .map(|(f, c)| c.mul(Cx::expj(2.0 * PI * f * delay)))
            .collect();
        **c = out
            .iter()
            .map(|x| {
                let k = f.partition_point(|f| f < x);
                let v = if k == 0 {
                    still[0]
                } else if k >= f.len() {
                    still[f.len() - 1]
                } else {
                    let a = (x - f[k - 1]) / (f[k] - f[k - 1]);
                    still[k - 1].scale(1.0 - a).add(still[k].scale(a))
                };
                v.mul(Cx::expj(-2.0 * PI * x * delay))
            })
            .collect();
    }
    Ok(out)
}

impl Channel {
    /// A connector's contact or pair: the board is its first end.
    pub fn of(v: &Seen, name: &str, z: f64) -> Result<Channel, String> {
        let cx = |v: &[crate::fem3d::c64]| v.iter().map(|c| Cx::new(c.re, c.im)).collect();
        Channel {
            name: name.into(),
            ends: ["the board".into(), "the contact".into()],
            f: v.f.clone(),
            back: cx(&v.back),
            on: cx(&v.on),
            back2: cx(&v.back2),
            heard: (v.heard.iter())
                .map(|h| (h.0.clone(), cx(&h.1), cx(&h.2)))
                .collect(),
            z,
        }
        .evened()
    }

    /// A 2-port, or a 4-port as a pair: which of its ports belong together is
    /// told from what passes best.
    pub fn from_file(n: &Network, name: &str) -> Result<Channel, String> {
        let k = n.ports;
        let get = |i: usize, j: usize| -> Vec<Cx> { n.s.iter().map(|s| s[i * k + j]).collect() };
        let ((a, b), (c, d), z) = match k {
            2 => ((0, 0), (1, 1), n.z_ref),
            4 => {
                let low = (n.s.first()).ok_or("the file has no points")?;
                let far = (1..4)
                    .max_by(|i, j| low[i * 4].abs().total_cmp(&low[j * 4].abs()))
                    .unwrap_or(1);
                let (a, b, c, d) = match far {
                    1 => (0, 2, 1, 3),
                    2 => (0, 1, 2, 3),
                    _ => (0, 1, 3, 2),
                };
                ((a, b), (c, d), 2.0 * n.z_ref)
            }
            _ => return Err(format!("{k} ports: a .s2p or .s4p file is needed")),
        };
        let pair = |(a, b): (usize, usize), (c, d): (usize, usize)| -> Vec<Cx> {
            if k == 2 {
                return get(a, c);
            }
            let x = [get(a, c), get(a, d), get(b, c), get(b, d)];
            (0..n.f.len())
                .map(|i| {
                    let m = |v: Cx| v.scale(-1.0);
                    (x[0][i].add(m(x[1][i])).add(m(x[2][i])).add(x[3][i])).scale(0.5)
                })
                .collect()
        };
        let end = |a: usize, b: usize| {
            if k == 2 {
                format!("port {}", a + 1)
            } else {
                format!("ports {} and {}", a + 1, b + 1)
            }
        };
        Channel {
            name: name.into(),
            ends: [end(a, b), end(c, d)],
            f: n.f.clone(),
            back: pair((a, b), (a, b)),
            on: pair((a, b), (c, d)),
            back2: pair((c, d), (c, d)),
            heard: Vec::new(),
            z,
        }
        .evened()
    }

    fn evened(mut self) -> Result<Channel, String> {
        let mut all = vec![&mut self.back, &mut self.on, &mut self.back2];
        for h in &mut self.heard {
            all.extend([&mut h.1, &mut h.2]);
        }
        self.f = even(&self.f, &mut all)?;
        Ok(self)
    }

    /// The eye at the first end, data sent into the second at `gbps` (two
    /// bits a symbol where `setup.pam4`); with the neighbours sending too,
    /// each as strong as the pair itself, if `crosstalk`.
    pub fn eye(&self, gbps: f64, setup: &EyeSetup, crosstalk: bool) -> Result<EyeResult, String> {
        eye::eye(&self.report(), &self.asked(gbps, setup, crosstalk))
    }

    /// The transmit taps and CTLE that open that eye most.
    pub fn equalise(&self, gbps: f64, setup: &EyeSetup) -> Result<eye::EqChoice, String> {
        eye::optimise(&self.report(), &self.asked(gbps, setup, false), true, true)
    }

    fn asked(&self, gbps: f64, setup: &EyeSetup, crosstalk: bool) -> EyeSetup {
        let mut s = setup.clone();
        s.gbps = if s.pam4 { gbps / 2.0 } else { gbps };
        s.aggressors.clear();
        if crosstalk {
            s.aggressors = (self.heard.iter())
                .map(|(n, near, far)| Aggressor {
                    name: n.clone(),
                    length: 0.0,
                    kb: 0.0,
                    kf: 0.0,
                    next: near.clone(),
                    fext: far.clone(),
                    swing: s.amplitude,
                    at: [0.0; 2],
                })
                .collect();
        }
        s
    }

    fn report(&self) -> Report {
        Report {
            start: self.ends[1].clone(),
            end: self.ends[0].clone(),
            f: self.f.clone(),
            s: (0..self.f.len())
                .map(|k| [self.back2[k], self.on[k], self.on[k], self.back[k]])
                .collect(),
            z_ref: [self.z; 2],
            ..Report::default()
        }
    }

    /// The fastest edge the sweep can carry (its spectrum 5 % at the top),
    /// 20 to 80 %, ps.
    pub fn fastest(&self) -> f64 {
        let top = self.f.last().copied().unwrap_or(1.0);
        1.683 * (20f64.ln() / 2.0).sqrt() / (PI * top) * 1e3
    }

    /// Its delay, ps, at a tenth of the sweep.
    pub fn delay(&self) -> f64 {
        let k = (self.f.len() / 10).max(1);
        let d = self.on[k].mul(conj(self.on[k - 1]));
        -d.im.atan2(d.re) / (2.0 * PI * (self.f[k] - self.f[k - 1])) * 1e3
    }

    /// What a TDR on its first end (or its second) shows, the other matched:
    /// a step with an edge of `rise` ps (0: the fastest there is). As every
    /// TDR it does not know of what came back twice.
    pub fn tdr(&self, second: bool, rise: f64) -> Tdr {
        let s = if second { &self.back2 } else { &self.back };
        let rise = if rise > 0.0 { rise } else { self.fastest() };
        let sigma = rise / 1.683;
        // (GHz and ps.)
        let df = self.f[0] * 1e-3;
        let fmax = self.f[self.f.len() - 1] * 1e-3;
        let dc = 2.0 * s[0].re - s[1].re;
        let part: Vec<(f64, Cx)> = (s.iter().zip(&self.f))
            .map(|(s, f)| {
                let f = f * 1e-3;
                let mut g = (-2.0 * (PI * sigma * f).powi(2)).exp();
                if f > 0.8 * fmax {
                    g *= 0.5 * (1.0 + (PI * (f / fmax - 0.8) / 0.2).cos());
                }
                let w = 2.0 * PI * f;
                // Over jw: the step.
                (w, Cx::new(s.im, -s.re).scale(2.0 * df * g / w))
            })
            .collect();
        let sum = |t: f64| -> f64 {
            dc * df * t
                + (part.iter())
                    .map(|(w, p)| {
                        let e = Cx::expj(w * t);
                        p.re * e.re - p.im * e.im
                    })
                    .sum::<f64>()
        };
        let lead = 1.5 * rise;
        // There and back, and what follows; no further than the series goes.
        let end = (2.0 * self.delay().max(0.0) + 6.0 * rise).min(0.8 / df);
        let n = 400;
        let zero = sum(-2.0 * lead);
        let mut o = Tdr {
            rise,
            low: f64::MAX,
            high: f64::MIN,
            ..Tdr::default()
        };
        for k in 0..=n {
            let t = -lead + (end + lead) * k as f64 / n as f64;
            let r = (sum(t) - zero).clamp(-0.99, 0.99);
            let z = self.z * (1.0 + r) / (1.0 - r);
            o.t.push(t);
            o.z.push(z);
            o.low = o.low.min(z);
            o.high = o.high.max(z);
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line of `z` ohm and `ps` between two of 100, with loss.
    fn line(z: f64, ps: f64, ghz: f64, n: usize) -> Channel {
        let r = (z - 100.0) / (z + 100.0);
        let one = Cx::new(1.0, 0.0);
        let mut c = Channel {
            name: "a line".into(),
            z: 100.0,
            ..Channel::default()
        };
        for k in 1..=n {
            let f = ghz * k as f64 / n as f64;
            let p = Cx::expj(-2.0 * PI * f * ps * 1e-3).scale((-0.002 * f).exp());
            let p2 = p.mul(p);
            let d = one.add(p2.scale(-r * r));
            c.f.push(f);
            c.back.push(one.add(p2.scale(-1.0)).scale(r).div(d));
            c.on.push(p.scale(1.0 - r * r).div(d));
        }
        c.back2 = c.back.clone();
        c
    }

    #[test]
    fn a_tdr_reads_a_line() {
        let c = line(80.0, 100.0, 40.0, 160);
        assert!((c.delay() - 100.0).abs() < 2.0, "{}", c.delay());
        let t = c.tdr(false, 0.0);
        let at = |x: f64| t.z[t.t.iter().position(|t| *t >= x).unwrap()];
        assert!((at(-1.4 * t.rise) - 100.0).abs() < 0.5);
        assert!((at(100.0) - 80.0).abs() < 1.0, "{}", at(100.0));
        // (Back at 100 ohm, less what the first step kept to itself.)
        assert!((at(230.0) - 100.0).abs() < 2.5, "{}", at(230.0));
        assert!(t.low > 78.5 && t.high < 102.5, "{} {}", t.low, t.high);
        // Half the way there is half the edge.
        assert!((at(0.0) - 89.5).abs() < 1.5, "{}", at(0.0));
        // The same out of uneven points, and with one at 0.
        let mut u = c.clone();
        let keep = |v: &Vec<Cx>| -> Vec<Cx> {
            let mut o = vec![Cx::default()];
            o.extend((0..160).filter(|k| k % 5 != 3).map(|k| v[k]));
            o
        };
        (u.back, u.on, u.back2) = (keep(&c.back), keep(&c.on), keep(&c.back2));
        u.f = [0.0]
            .into_iter()
            .chain((0..160).filter(|k| k % 5 != 3).map(|k| c.f[k]))
            .collect();
        let u = u.evened().unwrap();
        assert_eq!(u.f.len(), 160);
        let v = u.tdr(false, 0.0);
        for (a, b) in t.z.iter().zip(&v.z) {
            assert!((a - b).abs() < 1.0, "{a} {b}");
        }
    }

    #[test]
    fn a_pair_from_a_file() {
        // Two lines of 50 ohm that do not know of each other: ports 1, 2 in
        // and 3, 4 out, or 1, 3 and 2, 4.
        let c = line(100.0, 50.0, 40.0, 160);
        for (near, far) in [([0, 1], [2, 3]), ([0, 2], [1, 3])] {
            let n = Network {
                f: c.f.clone(),
                ports: 4,
                z_ref: 50.0,
                s: (c.on.iter())
                    .map(|on| {
                        let mut s = vec![Cx::default(); 16];
                        for (a, b) in near.iter().zip(&far) {
                            s[a * 4 + b] = *on;
                            s[b * 4 + a] = *on;
                        }
                        s
                    })
                    .collect(),
                comments: Vec::new(),
            };
            let p = Channel::from_file(&n, "x").unwrap();
            assert_eq!(p.z, 100.0);
            assert!((p.on[9].add(c.on[9].scale(-1.0))).abs() < 1e-12);
        }
    }

    /// A clean line's eye: open; four levels leave a third of it, and a
    /// neighbour closes some.
    #[test]
    fn eyes_of_two_and_four_levels() {
        let mut c = line(100.0, 60.0, 60.0, 240);
        let set = EyeSetup::default();
        let two = c.eye(25.0, &set, true).unwrap();
        assert!(two.height > 0.9 * set.amplitude * 0.9, "{}", two.height);
        let four = EyeSetup { pam4: true, ..set };
        let is = c.eye(50.0, &four, true).unwrap();
        assert_eq!(is.ui_ps, two.ui_ps);
        assert_eq!(is.eyes.len(), 3);
        assert!(
            (is.height / two.height - 1.0 / 3.0).abs() < 0.04,
            "{} {}",
            is.height,
            two.height
        );
        assert!(is.worst_height <= is.height + 1e-6 && is.worst_height > 0.0);
        assert!(is.width_ps < two.width_ps && is.width_ps > 0.3 * is.ui_ps);
        let loud = c.on.iter().map(|s| s.scale(0.03)).collect::<Vec<_>>();
        c.heard = vec![("n".into(), loud.clone(), loud)];
        let less = c.eye(50.0, &four, true).unwrap();
        // 3 % of the swing, both rails.
        let lost = is.height - less.height;
        assert!((lost / 0.8 - 0.03).abs() < 0.01, "{lost}");
        assert!(c.eye(50.0, &four, false).unwrap().height == is.height);
        // Taps that help are found.
        let q = c.equalise(100.0, &four).unwrap();
        assert!(q.after >= q.before);
    }
}
