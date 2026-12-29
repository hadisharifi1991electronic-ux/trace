//! An amplifier from its transistor's S-parameters (and noise data): is it
//! stable, what gain and noise can it have, for which source and load, what
//! resistor makes it stable, and the matching networks on both sides, tuned
//! together over a band.
//!
//! Reflections are about the file's impedance; the amplifier's own source
//! and load are that, too.

use crate::coupler::least_squares;
use crate::matching::{self, End};
use crate::reflectless::wave;
use crate::touchstone::{Network, Noise};
use faer::c64;
use std::f64::consts::PI;

/// S11, S12, S21, S22.
pub type S = [c64; 4];

fn one() -> c64 {
    wave(1.0, 0.0)
}

fn db(p: f64) -> f64 {
    10.0 * p.max(1e-30).log10()
}

fn turned(mag: f64, deg: f64) -> c64 {
    let a = deg.to_radians();
    wave(mag * a.cos(), mag * a.sin())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Circle {
    pub c: c64,
    pub r: f64,
}

impl Circle {
    pub fn holds(&self, g: c64) -> bool {
        (g - self.c).norm_sqr() < self.r * self.r
    }

    pub fn at(&self, deg: f64) -> c64 {
        self.c + turned(self.r, deg)
    }
}

/// Noise at one frequency: the least factor, the source's reflection for
/// it, the resistance over the reference.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoiseAt {
    pub least: f64,
    pub best: c64,
    pub rn: f64,
}

impl NoiseAt {
    /// The noise factor from a source of reflection `g`.
    pub fn factor(&self, g: c64) -> f64 {
        let d = (g - self.best).norm_sqr();
        let e = (one() + self.best).norm_sqr() * (1.0 - g.norm_sqr());
        self.least + 4.0 * self.rn * d / e.max(1e-12)
    }

    /// The sources that give a noise figure of `nf` dB.
    pub fn circle(&self, nf: f64) -> Option<Circle> {
        let n =
            (10f64.powf(nf / 10.0) - self.least) / (4.0 * self.rn) * (one() + self.best).norm_sqr();
        let g = self.best.norm_sqr();
        (n >= 0.0).then(|| Circle {
            c: self.best * (1.0 / (1.0 + n)),
            r: (n * (n + 1.0 - g)).sqrt() / (1.0 + n),
        })
    }

    /// As the noise of a voltage and a current before a silent two-port, in
    /// 4kT: their squares, and what they have in common.
    fn chain(&self) -> [c64; 4] {
        let y = (one() - self.best) / (one() + self.best);
        let c = wave((self.least - 1.0) / 2.0, 0.0) - y.conj() * self.rn;
        [
            wave(self.rn, 0.0),
            c,
            c.conj(),
            wave(self.rn * y.norm_sqr(), 0.0),
        ]
    }

    fn of_chain(c: [c64; 4]) -> NoiseAt {
        let rn = c[0].re.max(1e-12);
        let b = c[1].im / rn;
        let g = (c[3].re / rn - b * b).max(0.0).sqrt();
        let y = wave(g, b);
        NoiseAt {
            least: 1.0 + 2.0 * (c[1].re + rn * g),
            best: (one() - y) / (one() + y),
            rn,
        }
    }
}

fn det(s: &S) -> c64 {
    s[0] * s[3] - s[1] * s[2]
}

/// Rollett's K: above 1, with |Δ| below 1, nothing passive makes it howl.
pub fn k(s: &S) -> f64 {
    (1.0 - s[0].norm_sqr() - s[3].norm_sqr() + det(s).norm_sqr())
        / (2.0 * (s[1] * s[2]).norm_sqr().sqrt()).max(1e-15)
}

/// How far the nearest load that could make it howl is from the chart's
/// middle: above 1, none can.
pub fn mu(s: &S) -> f64 {
    let d = (s[3] - det(s) * s[0].conj()).norm_sqr().sqrt() + (s[1] * s[2]).norm_sqr().sqrt();
    (1.0 - s[0].norm_sqr()) / d.max(1e-15)
}

/// The most gain, dB: matched on both sides where it is stable, and else
/// the most that is left once it is made so.
pub fn most(s: &S) -> f64 {
    let (k, r) = (k(s), (s[2].norm_sqr() / s[1].norm_sqr().max(1e-30)).sqrt());
    if mu(s) > 1.0 {
        db(r * (k - (k * k - 1.0).max(0.0).sqrt()))
    } else {
        db(r)
    }
}

/// The other way round: port 2 first.
fn flipped(s: &S) -> S {
    [s[3], s[2], s[1], s[0]]
}

/// The loads at which port 1 sends back just what it gets, and whether it
/// is stable inside.
pub fn load_circle(s: &S) -> (Circle, bool) {
    let d = det(s);
    let e = s[3].norm_sqr() - d.norm_sqr();
    let c = Circle {
        c: (s[3] - d * s[0].conj()).conj() * (1.0 / e),
        r: ((s[1] * s[2]).norm_sqr().sqrt() / e).abs(),
    };
    // The middle is stable where S11 is below 1.
    let middle = s[0].norm_sqr() < 1.0;
    (c, c.holds(wave(0.0, 0.0)) == middle)
}

pub fn source_circle(s: &S) -> (Circle, bool) {
    load_circle(&flipped(s))
}

/// What port 1 sends back with a load of `gl` at port 2.
pub fn seen_in(s: &S, gl: c64) -> c64 {
    s[0] + s[1] * s[2] * gl / (one() - s[3] * gl)
}

/// What port 2 sends back with a source of `gs` at port 1.
pub fn seen_out(s: &S, gs: c64) -> c64 {
    seen_in(&flipped(s), gs)
}

/// Gain with the load matched to what comes of a source of `gs`.
pub fn available(s: &S, gs: c64) -> f64 {
    let go = seen_out(s, gs);
    (1.0 - gs.norm_sqr()) * s[2].norm_sqr()
        / ((one() - s[0] * gs).norm_sqr() * (1.0 - go.norm_sqr())).max(1e-12)
}

/// The sources that leave `gain` dB available.
pub fn gain_circle(s: &S, gain: f64) -> Option<Circle> {
    let g = 10f64.powf(gain / 10.0) / s[2].norm_sqr();
    let d = det(s);
    let c = s[0] - d * s[3].conj();
    let e = 1.0 + g * (s[0].norm_sqr() - d.norm_sqr());
    let m = (s[1] * s[2]).norm_sqr().sqrt();
    let q = 1.0 - 2.0 * k(s) * g * m + (g * m).powi(2);
    (q >= 0.0).then(|| Circle {
        c: c.conj() * (g / e),
        r: (q.sqrt() / e).abs(),
    })
}

/// The loads that leave `gain` dB (of the power that goes in).
pub fn load_gain_circle(s: &S, gain: f64) -> Option<Circle> {
    gain_circle(&flipped(s), gain + db(s[1].norm_sqr() / s[2].norm_sqr()))
}

/// Source and load matched at once; only where it is stable whatever they
/// are.
pub fn matched(s: &S) -> Option<[c64; 2]> {
    if mu(s) <= 1.0 {
        return None;
    }
    let one_side = |s: &S| {
        let d = det(s);
        let b = 1.0 + s[0].norm_sqr() - s[3].norm_sqr() - d.norm_sqr();
        let c = s[0] - d * s[3].conj();
        let m = c.norm_sqr();
        if m < 1e-24 {
            return wave(0.0, 0.0);
        }
        // (The root inside the chart.)
        let r = (b * b - 4.0 * m).max(0.0).sqrt();
        c.conj() * ((b - r * b.signum()) / (2.0 * m))
    };
    Some([one_side(s), one_side(&flipped(s))])
}

fn chain_of(s: &S) -> [c64; 4] {
    let [a, b, c, d] = *s;
    let t = c * 2.0;
    let n = b * c;
    [
        ((one() + a) * (one() - d) + n) / t,
        ((one() + a) * (one() + d) - n) / t,
        ((one() - a) * (one() - d) - n) / t,
        ((one() - a) * (one() + d) + n) / t,
    ]
}

fn s_of(m: &[c64; 4]) -> S {
    let [a, b, c, d] = *m;
    let e = a + b + c + d;
    [
        (a + b - c - d) / e,
        (a * d - b * c) * 2.0 / e,
        wave(2.0, 0.0) / e,
        (b + d - a - c) / e,
    ]
}

fn times(a: &[c64; 4], b: &[c64; 4]) -> [c64; 4] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
    ]
}

/// Where a resistor goes to make it stable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    SeriesIn,
    ShuntIn,
    SeriesOut,
    ShuntOut,
}

impl Place {
    pub const ALL: [(&'static str, Place, &'static str); 4] = [
        ("series-in", Place::SeriesIn, "In series at the input"),
        ("shunt-in", Place::ShuntIn, "To ground at the input"),
        ("series-out", Place::SeriesOut, "In series at the output"),
        ("shunt-out", Place::ShuntOut, "To ground at the output"),
    ];

    pub fn label(self) -> &'static str {
        Place::ALL.iter().find(|p| p.1 == self).map_or("", |p| p.2)
    }

    fn series(self) -> bool {
        matches!(self, Place::SeriesIn | Place::SeriesOut)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub name: String,
    pub z0: f64,
    /// GHz.
    pub f: Vec<f64>,
    pub s: Vec<S>,
    pub noise: Vec<(f64, NoiseAt)>,
}

/// A resistor that makes it stable at every frequency of its data.
#[derive(Clone, Copy, Debug)]
pub struct Steady {
    pub place: Place,
    pub ohm: f64,
}

impl Device {
    pub fn new(n: &Network, noise: &[Noise], name: &str) -> Result<Device, String> {
        if n.ports != 2 {
            return Err(format!(
                "{name}: a transistor has two ports, this has {}.",
                n.ports
            ));
        }
        if n.f.is_empty() || n.f.windows(2).any(|w| w[1] <= w[0]) {
            return Err(format!("{name}: its frequencies do not rise."));
        }
        let at = |v: crate::fdtd::Cx| wave(v.re, v.im);
        Ok(Device {
            name: name.into(),
            z0: n.z_ref,
            f: n.f.clone(),
            s: (n.s.iter())
                .map(|s| [at(s[0]), at(s[1]), at(s[2]), at(s[3])])
                .collect(),
            noise: (noise.iter())
                .map(|n| {
                    let v = NoiseAt {
                        least: 10f64.powf(n.least / 10.0),
                        best: at(n.best),
                        rn: n.rn,
                    };
                    (n.f, v)
                })
                .collect(),
        })
    }

    pub fn read(p: &std::path::Path) -> Result<Device, String> {
        let t = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
        let n = crate::touchstone::parse(&t, 2)?;
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        Device::new(&n, &crate::touchstone::noise(&t), &name)
    }

    /// S at `f` GHz, straight between the file's points; its ends hold.
    /// Its data as a file, without the noise.
    pub fn touchstone(&self) -> String {
        use std::fmt::Write;
        let mut o = format!("! {}\n# GHz S RI R {}\n", self.name, self.z0);
        for (f, s) in self.f.iter().zip(&self.s) {
            let g = |v: c64| format!(" {:.9} {:.9}", v.re, v.im);
            let _ = writeln!(o, "{f:.9}{}{}{}{}", g(s[0]), g(s[2]), g(s[1]), g(s[3]));
        }
        o
    }

    pub fn at(&self, f: f64) -> S {
        let k = self.f.partition_point(|v| *v < f);
        if k == 0 {
            return self.s[0];
        }
        if k == self.f.len() {
            return self.s[k - 1];
        }
        let u = (f - self.f[k - 1]) / (self.f[k] - self.f[k - 1]);
        std::array::from_fn(|i| self.s[k - 1][i] * (1.0 - u) + self.s[k][i] * u)
    }

    pub fn noise_at(&self, f: f64) -> Option<NoiseAt> {
        let n = &self.noise;
        let k = n.partition_point(|v| v.0 < f);
        let (a, b) = (n.get(k.max(1) - 1)?, n.get(k.min(n.len() - 1))?);
        let u = ((f - a.0) / (b.0 - a.0).max(1e-12)).clamp(0.0, 1.0);
        let mix = |x: f64, y: f64| x * (1.0 - u) + y * u;
        Some(NoiseAt {
            least: mix(a.1.least, b.1.least),
            best: a.1.best * (1.0 - u) + b.1.best * u,
            rn: mix(a.1.rn, b.1.rn),
        })
    }

    /// The least mu over all its data, and where.
    pub fn worst(&self) -> (f64, f64) {
        (self.f.iter().zip(&self.s))
            .map(|(f, s)| (mu(s), *f))
            .fold((f64::MAX, 0.0), |a, b| if b.0 < a.0 { b } else { a })
    }

    /// With a resistor of `ohm` at `place`, its noise (at 290 K) included.
    pub fn with(&self, place: Place, ohm: f64) -> Device {
        let (r, o) = (ohm / self.z0, wave(0.0, 0.0));
        // The resistor's chain matrix, and the noise it makes.
        let (m, n) = if place.series() {
            ([one(), wave(r, 0.0), o, one()], [wave(r, 0.0), o, o, o])
        } else {
            (
                [one(), o, wave(1.0 / r, 0.0), one()],
                [o, o, o, wave(1.0 / r, 0.0)],
            )
        };
        let first = matches!(place, Place::SeriesIn | Place::ShuntIn);
        // What makes noise second, seen before the first.
        let moved = |a: &[c64; 4], c: &[c64; 4]| {
            let h = [a[0].conj(), a[2].conj(), a[1].conj(), a[3].conj()];
            times(&times(a, c), &h)
        };
        let sum = |a: [c64; 4], b: [c64; 4]| std::array::from_fn(|i| a[i] + b[i]);
        let mut d = self.clone();
        for s in &mut d.s {
            let t = chain_of(s);
            *s = s_of(&if first { times(&m, &t) } else { times(&t, &m) });
        }
        for (f, v) in &mut d.noise {
            let own = v.chain();
            *v = NoiseAt::of_chain(if first {
                sum(n, moved(&m, &own))
            } else {
                sum(own, moved(&chain_of(&self.at(*f)), &n))
            });
        }
        d
    }

    /// The mildest resistor at each place that makes it stable at every
    /// frequency of its data, with a little to spare.
    pub fn steadied(&self) -> Vec<Steady> {
        const SPARE: f64 = 1.02;
        let ok = |p: Place, r: f64| self.with(p, r).worst().0 >= SPARE;
        (Place::ALL.iter())
            .filter_map(|(_, p, _)| {
                // From hardly there to drastic.
                let step = |i: usize| {
                    let u = i as f64 / 90.0;
                    if p.series() {
                        0.5 * 1000f64.powf(u)
                    } else {
                        2e4 * 2000f64.powf(-u)
                    }
                };
                let i = (0..=90).find(|i| ok(*p, step(*i)))?;
                let (mut good, mut bad) = (step(i), step(i.max(1) - 1));
                for _ in 0..12 {
                    let m = (good * bad).sqrt();
                    if ok(*p, m) {
                        good = m;
                    } else {
                        bad = m;
                    }
                }
                Some(Steady {
                    place: *p,
                    ohm: good,
                })
            })
            .collect()
    }
}

/// What the amplifier is to be.
#[derive(Clone, Debug)]
pub struct Ask {
    pub lo: f64,
    pub hi: f64,
    /// Gain given up for less noise, dB: 0 matches both sides.
    pub give: f64,
    /// The reflections wanted at input and output, dB down.
    pub back: [f64; 2],
    /// Gain and noise figure wanted, dB; none: what the device can do.
    pub gain: Option<f64>,
    pub noise: Option<f64>,
    /// The parts and lines both networks may have (its band and ends are
    /// not looked at).
    pub parts: matching::Ask,
}

impl Default for Ask {
    fn default() -> Ask {
        Ask {
            lo: 2.4,
            hi: 2.5,
            give: 0.0,
            back: [15.0, 15.0],
            gain: None,
            noise: None,
            parts: matching::Ask {
                most: 3,
                ..Default::default()
            },
        }
    }
}

/// At one frequency.
#[derive(Clone, Copy, Debug)]
pub struct At {
    pub f: f64,
    /// S of the whole, about the file's impedance.
    pub s: S,
    /// Noise figure, dB.
    pub noise: Option<f64>,
}

impl At {
    /// Gain, input and output reflection, dB.
    pub fn told(&self) -> [f64; 3] {
        [2, 0, 3].map(|i| db(self.s[i].norm_sqr()))
    }
}

#[derive(Clone, Debug)]
pub struct Made {
    pub ask: Ask,
    pub device: Device,
    /// From the source to the device, and from it to the load.
    pub input: matching::Made,
    pub output: matching::Made,
}

/// The best source for the gain that may be given up, at one frequency.
pub fn source_for(s: &S, n: Option<NoiseAt>, give: f64) -> c64 {
    let both = matched(s);
    // Where some source or load makes it howl, none is taken near those.
    let give = if both.is_some() { give } else { give.max(1.5) };
    if let (Some([g, _]), true) = (both, give <= 0.0 || n.is_none()) {
        return g;
    }
    let gain = most(s) - give;
    let good = |g: c64| {
        let o = seen_out(s, g).norm_sqr();
        g.norm_sqr() < 0.9 && o < 0.9
    };
    let poor = |g: c64| n.map_or(g.norm_sqr(), |n| n.factor(g));
    if let Some(n) = n.filter(|n| good(n.best) && db(available(s, n.best)) >= gain) {
        return n.best;
    }
    let around = gain_circle(s, gain).map(|c| {
        (0..720)
            .map(|i| c.at(f64::from(i) * 0.5))
            .filter(|g| good(*g))
            .min_by(|a, b| poor(*a).total_cmp(&poor(*b)))
    });
    (around.flatten())
        .or(both.map(|b| b[0]))
        .unwrap_or(wave(0.0, 0.0))
}

impl Made {
    pub fn at(&self, f: f64) -> At {
        let d = self.device.at(f);
        let z = self.device.z0;
        let unit = |m: &matching::Made| {
            let [a, b, c, d] = m.chain(f);
            [a, b * (1.0 / z), c * z, d]
        };
        let (i, o) = (unit(&self.input), unit(&self.output));
        let s = s_of(&times(&times(&i, &chain_of(&d)), &o));
        let noise = self.device.noise_at(f).map(|n| {
            // Each stage's share, after what is before it (Friis): what
            // is passive makes as much noise as it loses.
            let (i, o) = (s_of(&i), s_of(&o));
            let g1 = available(&i, wave(0.0, 0.0));
            let from = seen_out(&i, wave(0.0, 0.0));
            let g2 = available(&d, from);
            let g3 = available(&o, seen_out(&d, from));
            db(1.0 / g1 + (n.factor(from) - 1.0) / g1 + (1.0 / g3 - 1.0) / (g1 * g2))
        });
        At { f, s, noise }
    }

    fn within(&self, n: usize) -> Vec<f64> {
        self.input.ask.within(n)
    }

    /// In the band: the least gain, the most reflected at input and output,
    /// the most noise, dB.
    pub fn worst(&self) -> ([f64; 3], Option<f64>) {
        let all: Vec<At> = (self.within(41).iter()).map(|f| self.at(*f)).collect();
        let t = all.iter().map(At::told);
        let w = t.fold([f64::MAX, -200.0, -200.0], |w, t| {
            [w[0].min(t[0]), w[1].max(t[1]), w[2].max(t[2])]
        });
        let n = all.iter().filter_map(|a| a.noise).reduce(f64::max);
        (w, n)
    }

    /// Over the band and as much again to either side, where the device
    /// has data.
    pub fn swept(&self) -> Vec<At> {
        let (lo, hi) = self.input.span();
        let f = &self.device.f;
        let (lo, hi) = (lo.max(f[0]), hi.min(f[f.len() - 1]));
        (0..=200)
            .map(|i| self.at(lo + (hi - lo) * f64::from(i) / 200.0))
            .collect()
    }

    /// How far off what is wanted, in dB, at each frequency.
    fn misses(&self, fs: &[f64], want: &Want) -> Vec<f64> {
        let mut o = Vec::new();
        for f in fs {
            let a = self.at(*f);
            let [g, i, u] = a.told();
            // (Some pull past the goal, so none is met by a hair.)
            let soft = |v: f64| if v > 0.0 { v } else { 0.03 * v.max(-10.0) };
            o.push(1.5 * (want.gain - g).max(0.0));
            o.push(0.35 * soft(i + want.back[0]) + 0.1);
            o.push(0.35 * soft(u + want.back[1]) + 0.1);
            if let (Some(n), Some(w)) = (a.noise, want.noise) {
                o.push(4.0 * (n - w).max(0.0));
            }
        }
        o.extend(self.input.beyond());
        o.extend(self.output.beyond());
        o
    }

    fn poor(&self, fs: &[f64], want: &Want) -> f64 {
        self.misses(fs, want).iter().map(|v| v * v).sum()
    }

    fn with(&self, x: &[f64]) -> Made {
        let n = self.input.values().len();
        Made {
            input: self.input.with(&x[..n]),
            output: self.output.with(&x[n..]),
            ..self.clone()
        }
    }

    fn tuned(&self, want: &Want, rounds: usize) -> Made {
        let fs = self.within(9);
        let miss = |x: &[f64]| self.with(x).misses(&fs, want);
        let mut x = self.input.values();
        x.extend(self.output.values());
        let mut m = self.with(&least_squares(&miss, x, rounds));
        m.input = m.input.inside();
        m.output = m.output.inside();
        if m.poor(&fs, want) < self.poor(&fs, want) {
            m
        } else {
            self.clone()
        }
    }

    /// The whole amplifier, as a file.
    pub fn touchstone(&self) -> String {
        use std::fmt::Write;
        let mut o = format!(
            "! Amplifier designed in Trace round {}\n# GHz S RI R {}\n",
            self.device.name, self.device.z0
        );
        let all = self.swept();
        for a in &all {
            let g = |v: c64| format!(" {:.7} {:.7}", v.re, v.im);
            let s = &a.s;
            let _ = writeln!(o, "{:.6}{}{}{}{}", a.f, g(s[0]), g(s[2]), g(s[1]), g(s[3]));
        }
        o
    }
}

struct Want {
    gain: f64,
    back: [f64; 2],
    noise: Option<f64>,
}

/// Amplifiers round `device`, the best first: both networks chosen for the
/// source and load it wants at each frequency, then tuned together.
pub fn design(device: &Device, ask: &Ask) -> Result<Vec<Made>, String> {
    let (first, last) = (device.f[0], device.f[device.f.len() - 1]);
    if !(ask.lo > 0.0 && ask.hi >= ask.lo) {
        return Err("The band: from a frequency above 0 to a higher one.".into());
    }
    if ask.lo < first * 0.9999 || ask.hi > last * 1.0001 {
        return Err(format!(
            "{} holds {first} to {last} GHz, not all of the band.",
            device.name
        ));
    }
    let mut base = matching::Ask {
        lo: ask.lo,
        hi: ask.hi,
        goal: 25.0,
        ..ask.parts.clone()
    };
    let z0 = End::Fixed([device.z0, 0.0]);
    let ohm = |g: c64| {
        let z = (one() + g) / (one() - g) * device.z0;
        [z.re, z.im]
    };
    // (Beyond the band too: the ends are looked at a little past it.)
    let d = 0.1 * (ask.hi - ask.lo).max(0.02 * ask.lo);
    let fs: Vec<f64> = (0..=24)
        .map(|i| ask.lo - d + (ask.hi - ask.lo + 2.0 * d) * f64::from(i) / 24.0)
        .collect();
    let (mut ends, mut gain, mut noise) = ([Vec::new(), Vec::new()], f64::MAX, None::<f64>);
    for f in fs {
        let (s, n) = (device.at(f), device.noise_at(f));
        let g = source_for(&s, n, ask.give);
        let out = seen_out(&s, g);
        ends[0].push((f, ohm(g.conj())));
        ends[1].push((f, ohm(out)));
        if (ask.lo - 1e-9..=ask.hi + 1e-9).contains(&f) {
            gain = gain.min(db(available(&s, g)));
            noise = n.map(|n| db(n.factor(g)).max(noise.unwrap_or(0.0)));
        }
    }
    let [i, o] = ends;
    base.source = z0.clone();
    base.load = End::Table("the device's input".into(), i);
    let ins = matching::design(&base)?;
    base.source = End::Table("the device's output".into(), o);
    base.load = z0;
    let outs = matching::design(&base)?;
    let want = Want {
        gain: ask.gain.unwrap_or(gain - 0.3),
        back: ask.back,
        noise: ask.noise.or(noise.map(|n| n + 0.1)),
    };
    let mut all: Vec<Made> = Vec::new();
    std::thread::scope(|t| {
        let jobs: Vec<_> = (ins.iter().take(4))
            .map(|i| {
                let (outs, want) = (&outs, &want);
                t.spawn(move || {
                    (outs.iter().take(4))
                        .map(|o| {
                            let m = Made {
                                ask: ask.clone(),
                                device: device.clone(),
                                input: i.clone(),
                                output: o.clone(),
                            };
                            m.tuned(want, 30)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for j in jobs {
            all.extend(j.join().unwrap_or_default());
        }
    });
    let fs = base.within(21);
    let score = |m: &Made| {
        let parts = m.input.parts.len() + m.output.parts.len();
        m.poor(&fs, &want) / fs.len() as f64 + 0.02 * parts as f64
    };
    let mut all: Vec<(f64, Made)> = all.into_iter().map(|m| (score(&m), m)).collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(all.into_iter().map(|m| m.1).collect())
}

/// Phase and size, as data sheets give them.
pub fn polar(g: c64) -> String {
    format!(
        "{:.3} at {:.1}°",
        g.norm_sqr().sqrt(),
        g.im.atan2(g.re) * 180.0 / PI
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is(a: f64, b: f64, by: f64) {
        assert!((a - b).abs() < by, "{a} is not {b}");
    }

    fn near(g: c64, mag: f64, deg: f64, by: f64) {
        let d = (g - turned(mag, deg)).norm_sqr().sqrt();
        assert!(d < by, "{} is not {mag} at {deg}", polar(g));
    }

    fn fet() -> S {
        [
            turned(0.72, -116.0),
            turned(0.03, 57.0),
            turned(2.6, 76.0),
            turned(0.73, -54.0),
        ]
    }

    /// Pozar, Microwave Engineering: the examples on stability circles,
    /// conjugate match and noise.
    #[test]
    fn as_in_the_book() {
        let s = [
            turned(0.894, -60.6),
            turned(0.02, 62.4),
            turned(3.122, 123.6),
            turned(0.781, -27.6),
        ];
        is(k(&s), 0.607, 0.01);
        is(det(&s).norm_sqr().sqrt(), 0.696, 0.005);
        let ((l, inside), (c, _)) = (load_circle(&s), source_circle(&s));
        near(l.c, 1.361, 47.0, 0.03);
        is(l.r, 0.5, 0.01);
        near(c.c, 1.132, 68.0, 0.03);
        is(c.r, 0.199, 0.005);
        assert!(!inside && mu(&s) < 1.0);

        let s = fet();
        is(k(&s), 1.195, 0.01);
        let [a, b] = matched(&s).unwrap();
        near(a, 0.872, 123.0, 0.01);
        near(b, 0.876, 61.0, 0.01);
        is(most(&s), 16.7, 0.1);

        let n = NoiseAt {
            least: 10f64.powf(0.16),
            best: turned(0.62, 100.0),
            rn: 0.4,
        };
        let c = n.circle(2.0).unwrap();
        near(c.c, 0.56, 100.0, 0.01);
        is(c.r, 0.24, 0.01);
        is(db(n.factor(c.at(40.0))), 2.0, 1e-9);
    }

    #[test]
    fn circles_hold_what_they_say() {
        let s = fet();
        for t in 0..12 {
            let a = 30.0 * f64::from(t);
            let c = gain_circle(&s, 14.0).unwrap();
            is(db(available(&s, c.at(a))), 14.0, 1e-6);
            let c = load_gain_circle(&s, 14.0).unwrap();
            is(
                db(available(&flipped(&s), c.at(a)) * s[2].norm_sqr() / s[1].norm_sqr()),
                14.0,
                1e-6,
            );
            let (c, _) = load_circle(&s);
            is(seen_in(&s, c.at(a)).norm_sqr(), 1.0, 1e-6);
        }
        let [a, b] = matched(&s).unwrap();
        assert!((seen_in(&s, b) - a.conj()).norm_sqr() < 1e-12);
        is(db(available(&s, a)), most(&s), 1e-9);
    }

    /// Made up, but shaped like a small-signal FET: unstable low down.
    fn made_up() -> Device {
        let mut t = String::from("! made up\n# MHz S MA R 50\n");
        for i in 1..=40 {
            let f = 0.2 * f64::from(i);
            let (g, u) = (4.8 / (1.0 + (f / 5.0).powi(2)).sqrt(), f / 8.0);
            t += &format!(
                "{} {} {} {} {} {} {} {} {}\n",
                1000.0 * f,
                0.97 - 0.33 * u,
                -150.0 * u,
                g,
                175.0 - 130.0 * u,
                0.09 * u.sqrt(),
                85.0 - 60.0 * u,
                0.6 - 0.2 * u,
                -80.0 * u
            );
        }
        t += "! noise\n1000 0.4 0.75 25 0.35\n4000 0.7 0.6 75 0.25\n8000 1.2 0.45 130 0.12\n";
        let n = crate::touchstone::parse(&t, 2).unwrap();
        assert_eq!(n.f.len(), 40);
        Device::new(&n, &crate::touchstone::noise(&t), "made up").unwrap()
    }

    #[test]
    fn made_stable_by_a_resistor() {
        let d = made_up();
        assert_eq!(d.noise.len(), 3);
        is(d.noise[1].0, 4.0, 1e-9);
        assert!(d.worst().0 < 1.0);
        let all = d.steadied();
        assert!(all.len() >= 2, "{all:?}");
        for r in all {
            let e = d.with(r.place, r.ohm);
            is(e.worst().0, 1.02, 0.01);
            // No resistor makes less noise.
            let (a, b) = (d.noise_at(3.0).unwrap(), e.noise_at(3.0).unwrap());
            assert!(b.least > a.least - 1e-9);
        }
        // In series with a matched source, seen by hand: 60 ohm of noise
        // where 50 are the source's.
        let n = d.noise_at(4.0).unwrap();
        let e = d.with(Place::SeriesIn, 10.0).noise_at(4.0).unwrap();
        let g = wave(10.0 / 110.0, 0.0);
        is(e.factor(wave(0.0, 0.0)), 1.2 * n.factor(g), 1e-9);
    }

    #[test]
    fn an_amplifier() {
        let d = made_up();
        let r = (d.steadied().into_iter())
            .find(|r| r.place == Place::ShuntOut)
            .unwrap();
        let d = d.with(r.place, r.ohm);
        let mut a = Ask {
            lo: 3.4,
            hi: 3.6,
            ..Default::default()
        };
        let m = &design(&d, &a).unwrap()[0];
        let ([g, i, o], n) = m.worst();
        let best = most(&d.at(3.6));
        assert!(
            g > best - 1.2 && i < -13.0 && o < -13.0,
            "{g} of {best}, {i} {o}"
        );
        // Less noise for less gain.
        a.give = 1.5;
        a.back[0] = 6.0;
        let q = &design(&d, &a).unwrap()[0];
        assert!(
            q.worst().1.unwrap() < n.unwrap() - 0.05,
            "{:?} {n:?}",
            q.worst()
        );
        // The whole can be read back.
        let n = crate::touchstone::parse(&m.touchstone(), 2).unwrap();
        let s = n.at(3.5).unwrap();
        is(20.0 * s[2].abs().log10(), m.at(3.5).told()[0], 0.01);
    }
}
