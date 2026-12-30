//! Matching networks: from a source to a load, either of which may change
//! with frequency (R, L and C, or a Touchstone file), over a band. Every
//! ladder of lumped parts, lines or both, up to so many parts, is tuned
//! for the least reflection anywhere in the band; what comes out is a
//! list, the fewest parts that do it first.
//!
//! Parts go from the load to the source.

use crate::coupler::least_squares;
use crate::divider::e24;
use crate::filter_line::Sub;
use crate::reflectless::wave;
use faer::c64;
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// nH, in the line's way.
    SeriesL,
    /// pF.
    SeriesC,
    /// nH, to ground.
    ShuntL,
    /// pF.
    ShuntC,
    /// Degrees at the band's middle, and its impedance.
    Line,
    /// A stub to nowhere, across the line.
    Open,
    /// A stub to ground.
    Short,
}

impl Kind {
    pub fn lumped(self) -> bool {
        !matches!(self, Kind::Line | Kind::Open | Kind::Short)
    }

    pub fn shunt(self) -> bool {
        !matches!(self, Kind::SeriesL | Kind::SeriesC | Kind::Line)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::SeriesL => "Series L",
            Kind::SeriesC => "Series C",
            Kind::ShuntL => "Shunt L",
            Kind::ShuntC => "Shunt C",
            Kind::Line => "Line",
            Kind::Open => "Open stub",
            Kind::Short => "Shorted stub",
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Kind::SeriesL | Kind::ShuntL => "nH",
            Kind::SeriesC | Kind::ShuntC => "pF",
            _ => "°",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub kind: Kind,
    /// nH, pF, or degrees at the band's middle.
    pub v: f64,
    /// A line's impedance, ohm; nothing to lumped parts.
    pub z: f64,
}

/// What is at either end.
#[derive(Clone, Debug, PartialEq)]
pub enum End {
    /// The same at every frequency, ohm.
    Fixed([f64; 2]),
    /// R, L (nH), C (pF) one after another; none of an L or C is 0.
    Series([f64; 3]),
    /// The same side by side.
    Parallel([f64; 3]),
    /// A file: its name, GHz and ohm.
    Table(String, Vec<(f64, [f64; 2])>),
}

impl End {
    /// A port of a Touchstone file, its others ended in the file's ohms.
    pub fn from_network(
        n: &crate::touchstone::Network,
        port: usize,
        name: &str,
    ) -> Result<End, String> {
        let c = crate::smith::from_network(n, port, port, name)?;
        let of = |g| {
            let z = crate::touchstone::gamma_to_z(g, n.z_ref);
            [z.re, z.im]
        };
        let t = c.points.iter().map(|(f, g)| (*f, of(*g))).collect();
        Ok(End::Table(name.into(), t))
    }

    /// `25-j30`, `50`, `series:R,L,C`, `parallel:R,L,C`.
    pub fn parse(s: &str) -> Result<End, String> {
        let s = s.trim().to_ascii_lowercase().replace(' ', "");
        let three = |t: &str| {
            let v: Vec<f64> = t.split(',').filter_map(|x| x.parse().ok()).collect();
            match v[..] {
                [r, l, c] if t.split(',').count() == 3 => Ok([r, l, c]),
                _ => Err(format!("{t}: R,L,C in ohm, nH and pF, 0 for none")),
            }
        };
        if let Some(t) = s.strip_prefix("series:") {
            return Ok(End::Series(three(t)?));
        }
        if let Some(t) = s.strip_prefix("parallel:") {
            return Ok(End::Parallel(three(t)?));
        }
        let bad = || format!("{s}: an impedance such as 25-j30");
        let Some(j) = s.find('j') else {
            return s.parse().map(|r| End::Fixed([r, 0.0])).map_err(|_| bad());
        };
        // R+jX, R+Xj, jX.
        let (before, after) = (&s[..j], &s[j + 1..]);
        let cut = before.rfind(['+', '-']);
        let (r, x) = if !after.is_empty() {
            match cut {
                Some(c) if c + 1 == j => (&before[..c], format!("{}{after}", &before[c..])),
                None if before.is_empty() => ("", after.to_string()),
                _ => return Err(bad()),
            }
        } else {
            let c = cut.unwrap_or(0);
            (&before[..c], before[c..].to_string())
        };
        let r = if r.is_empty() { Ok(0.0) } else { r.parse() };
        match (r, x.parse()) {
            (Ok(r), Ok(x)) => Ok(End::Fixed([r, x])),
            _ => Err(bad()),
        }
    }

    /// Ohm at `f` GHz; a table's ends hold beyond it.
    pub fn z(&self, f: f64) -> c64 {
        let w = 2.0 * PI * f;
        match self {
            End::Fixed([r, x]) => wave(*r, *x),
            End::Series([r, l, c]) => {
                let x = if *c > 0.0 { 1e3 / (w * c) } else { 0.0 };
                wave(*r, w * l - x)
            }
            End::Parallel([r, l, c]) => {
                let b = if *l > 0.0 { 1.0 / (w * l) } else { 0.0 };
                wave(1.0, 0.0) / wave(1.0 / r, w * c * 1e-3 - b)
            }
            End::Table(_, t) => {
                let k = t.partition_point(|v| v.0 < f);
                let one = |i: usize| wave(t[i].1[0], t[i].1[1]);
                if k == 0 {
                    return one(0);
                }
                if k == t.len() {
                    return one(k - 1);
                }
                let u = (f - t[k - 1].0) / (t[k].0 - t[k - 1].0);
                one(k - 1) * (1.0 - u) + one(k) * u
            }
        }
    }

    pub fn told(&self) -> String {
        match self {
            End::Fixed([r, x]) if *x == 0.0 => format!("{r} Ω"),
            End::Fixed([r, x]) => {
                format!("{r} {} j{} Ω", if *x < 0.0 { "−" } else { "+" }, x.abs())
            }
            End::Series(v) | End::Parallel(v) => {
                let mut t = format!("{} Ω", v[0]);
                let how = if matches!(self, End::Series(_)) {
                    " in series with "
                } else {
                    " across "
                };
                for (v, u) in [(v[1], "nH"), (v[2], "pF")] {
                    if v > 0.0 {
                        t += &format!("{how}{v} {u}");
                    }
                }
                t
            }
            End::Table(n, _) => n.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Lumped,
    Lines,
    Both,
}

impl Style {
    pub const ALL: [(&'static str, Style, &'static str); 3] = [
        ("lumped", Style::Lumped, "Inductors and capacitors"),
        ("lines", Style::Lines, "Lines and stubs"),
        ("both", Style::Both, "Lines with parts"),
    ];
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    /// The band, GHz.
    pub lo: f64,
    pub hi: f64,
    pub source: End,
    pub load: End,
    pub style: Style,
    /// Parts at most.
    pub most: usize,
    /// How far down the reflection should be, dB.
    pub goal: f64,
    /// Quality of the inductors and capacitors.
    pub ql: f64,
    pub qc: f64,
    /// The least and greatest inductor (nH) and capacitor (pF).
    pub l: [f64; 2],
    pub c: [f64; 2],
    /// The lines' least and greatest impedance.
    pub z: [f64; 2],
    /// Only values of the E24 row.
    pub e24: bool,
    pub sub: Sub,
}

impl Default for Ask {
    fn default() -> Ask {
        Ask {
            lo: 2.4,
            hi: 2.5,
            source: End::Fixed([50.0, 0.0]),
            load: End::Fixed([25.0, -30.0]),
            style: Style::Lumped,
            most: 4,
            goal: 20.0,
            ql: 40.0,
            qc: 200.0,
            l: [0.3, 1e5],
            c: [0.2, 1e5],
            z: [25.0, 110.0],
            e24: false,
            sub: Sub {
                strip: false,
                er: 3.66,
                tand: 0.0031,
                h: 0.508,
                t: 0.035,
                rough: 0.0,
                sigma: crate::filter_line::COPPER,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub ask: Ask,
    /// From the load to the source.
    pub parts: Vec<Part>,
    /// The lines' loss at the band's middle, dB a wavelength.
    pub wave_db: f64,
}

/// At one frequency.
#[derive(Clone, Copy, Debug)]
pub struct At {
    pub f: f64,
    /// What the source sees, ohm.
    pub z: c64,
    /// How much of the source's power comes back, dB.
    pub back: f64,
    /// How much of it gets into the load, dB.
    pub gain: f64,
}

const MOST: usize = 6;

impl Ask {
    fn check(&self) -> Result<(), String> {
        if !(self.lo > 0.0 && self.hi >= self.lo && self.hi.is_finite()) {
            return Err("The band: from a frequency above 0 to a higher one.".into());
        }
        if !(1..=MOST).contains(&self.most) {
            return Err(format!("Parts: 1 to {MOST}."));
        }
        if !(self.ql > 0.0 && self.qc > 0.0 && self.goal > 0.0) {
            return Err("Qualities and the goal: above 0.".into());
        }
        if [self.l, self.c, self.z]
            .iter()
            .any(|v| !(v[0] > 0.0 && v[1] > v[0]))
        {
            return Err("The least and greatest values: above 0, and rising.".into());
        }
        for (e, n) in [(&self.source, "source"), (&self.load, "load")] {
            if let End::Table(name, t) = e {
                let (Some(a), Some(b)) = (t.first(), t.last()) else {
                    return Err(format!("{name}: empty."));
                };
                if a.0 > self.lo * 1.0001 || b.0 < self.hi * 0.9999 {
                    return Err(format!(
                        "{name} holds {:.4} to {:.4} GHz, not all of the band.",
                        a.0, b.0
                    ));
                }
            }
            if self
                .within(21)
                .iter()
                .any(|f| !e.z(*f).re.is_finite() || e.z(*f).re <= 0.0)
            {
                return Err(format!(
                    "The {n} has no resistance above 0 somewhere in the band: nothing can be matched to that."
                ));
            }
        }
        Ok(())
    }

    pub fn mid(&self) -> f64 {
        (self.lo * self.hi).sqrt()
    }

    pub(crate) fn within(&self, n: usize) -> Vec<f64> {
        if self.hi - self.lo < 1e-6 * self.hi {
            return vec![self.mid()];
        }
        let d = (self.hi - self.lo) / (n - 1) as f64;
        (0..n).map(|i| self.lo + d * i as f64).collect()
    }

    /// The load's own quality: of its reactance's slope, or its
    /// susceptance's, whichever says more (Yaghjian and Best).
    pub fn load_q(&self) -> f64 {
        let (f, d) = (self.mid(), 1e-3 * self.mid());
        let q = |g: &dyn Fn(f64) -> c64| {
            let (v, s) = (g(f), (g(f + d) - g(f - d)) * (f / (2.0 * d)));
            (s.re).hypot(s.im + v.im.abs() * s.im.signum()) / (2.0 * v.re)
        };
        q(&|f| self.load.z(f)).max(q(&|f| wave(1.0, 0.0) / self.load.z(f)))
    }

    /// The least reflection any network at all can have over the whole
    /// band, dB (Bode and Fano, of a load of one reactance and that Q).
    pub fn limit(&self) -> f64 {
        let part = (self.hi - self.lo) / self.mid();
        let q = self.load_q();
        if part < 1e-6 || q < 1e-3 {
            return f64::NEG_INFINITY;
        }
        -20.0 * PI / (part * q) / std::f64::consts::LN_10
    }

    fn range(&self, k: Kind) -> [f64; 2] {
        match k {
            Kind::SeriesL | Kind::ShuntL => self.l,
            Kind::SeriesC | Kind::ShuntC => self.c,
            Kind::Line => [2.0, 178.0],
            _ => [4.0, 172.0],
        }
    }
}

impl Made {
    /// The part's own two-port at `f`: A, B, C, D.
    pub(crate) fn abcd(&self, p: &Part, f: f64) -> [c64; 4] {
        let (o, n) = (wave(1.0, 0.0), wave(0.0, 0.0));
        let w = 2.0 * PI * f;
        let a = &self.ask;
        let along = || {
            let u = f / a.mid();
            let th = p.v.to_radians() * u;
            // Conductor loss mostly, growing as the root of frequency.
            let al = self.wave_db / 8.685_889_638 * p.v / 360.0 * u.sqrt();
            // cosh and sinh of the sum.
            let (s, c) = th.sin_cos();
            (
                wave(al.cosh() * c, al.sinh() * s),
                wave(al.sinh() * c, al.cosh() * s),
            )
        };
        match p.kind {
            Kind::SeriesL => [o, wave(w * p.v / a.ql, w * p.v), n, o],
            Kind::SeriesC => {
                let x = 1e3 / (w * p.v);
                [o, wave(x / a.qc, -x), n, o]
            }
            Kind::ShuntL => [o, n, o / wave(w * p.v / a.ql, w * p.v), o],
            Kind::ShuntC => {
                let b = w * p.v * 1e-3;
                [o, n, wave(b / a.qc, b), o]
            }
            Kind::Line => {
                let (c, s) = along();
                [c, s * p.z, s * (1.0 / p.z), c]
            }
            Kind::Open => {
                let (c, s) = along();
                [o, n, s / c * (1.0 / p.z), o]
            }
            Kind::Short => {
                let (c, s) = along();
                [o, n, c / s * (1.0 / p.z), o]
            }
        }
    }

    /// The whole of it, from the source to the load.
    pub(crate) fn chain(&self, f: f64) -> [c64; 4] {
        let start = [
            wave(1.0, 0.0),
            wave(0.0, 0.0),
            wave(0.0, 0.0),
            wave(1.0, 0.0),
        ];
        self.parts.iter().fold(start, |m, p| {
            let a = self.abcd(p, f);
            [
                a[0] * m[0] + a[1] * m[2],
                a[0] * m[1] + a[1] * m[3],
                a[2] * m[0] + a[3] * m[2],
                a[2] * m[1] + a[3] * m[3],
            ]
        })
    }

    pub fn at(&self, f: f64) -> At {
        self.seen(f, self.chain(f), self.ask.load.z(f))
    }

    /// What the source sees of a load `zl` through a chain.
    pub(crate) fn seen(&self, f: f64, [a, b, c, d]: [c64; 4], zl: c64) -> At {
        let zs = self.ask.source.z(f);
        let (v, i) = (a * zl + b, c * zl + d);
        let z = v / i;
        let g = (v - zs.conj() * i) / (v + zs * i);
        // Of the source's best, into the load.
        let t = 4.0 * zs.re * zl.re / (v + zs * i).norm_sqr();
        At {
            f,
            z,
            back: 10.0 * g.norm_sqr().max(1e-20).log10(),
            gain: 10.0 * t.max(1e-30).log10(),
        }
    }

    fn back2(&self, f: f64, zs: c64, zl: c64) -> f64 {
        let [a, b, c, d] = self.chain(f);
        let (v, i) = (a * zl + b, c * zl + d);
        let g = ((v - zs.conj() * i) / (v + zs * i)).norm_sqr();
        // What the parts burn does not come back: a poor match all the same.
        if g.is_finite() {
            g
        } else {
            1.0
        }
    }

    /// In the band: the most that comes back and the least that gets
    /// through, dB.
    pub fn worst(&self) -> [f64; 2] {
        self.ask.within(41).iter().fold([-200.0, 0.0], |w, f| {
            let a = self.at(*f);
            [a.back.max(w[0]), a.gain.min(w[1])]
        })
    }

    /// Over the band and as much again to either side.
    pub fn swept(&self) -> Vec<At> {
        let (lo, hi) = self.span();
        (0..=200)
            .map(|i| self.at(lo + (hi - lo) * f64::from(i) / 200.0))
            .collect()
    }

    /// What a plot shows, GHz: as far as files at the ends go.
    pub fn span(&self) -> (f64, f64) {
        let a = &self.ask;
        let d = (a.hi - a.lo).max(0.1 * a.mid());
        let (mut lo, mut hi) = ((a.lo - d).max(0.2 * a.lo), a.hi + d);
        for e in [&a.source, &a.load] {
            if let End::Table(_, t) = e {
                (lo, hi) = (lo.max(t[0].0), hi.min(t[t.len() - 1].0));
            }
        }
        (lo, hi)
    }

    /// The way over the Smith chart at `f`, about `z0`: a curve for each
    /// part, the load at the first one's start.
    pub fn path(&self, f: f64, z0: f64) -> Vec<Vec<[f64; 2]>> {
        let mut z = self.ask.load.z(f);
        let round = |z: c64| {
            let g = (z - z0) / (z + z0);
            [g.re, g.im]
        };
        (self.parts.iter())
            .map(|p| {
                let through = |u: f64| {
                    let mut q = *p;
                    // A series capacitor or an inductor across is nothing
                    // when it is huge.
                    q.v = if matches!(p.kind, Kind::SeriesC | Kind::ShuntL) {
                        p.v / u
                    } else {
                        p.v * u
                    };
                    let [a, b, c, d] = self.abcd(&q, f);
                    (a * z + b) / (c * z + d)
                };
                let mut way = vec![round(z)];
                // A shorted stub is nothing at a quarter wave.
                if p.kind == Kind::Short {
                    let whole = through(1.0);
                    let (y0, y1) = (z.inv(), whole.inv());
                    way.extend((1..=48).map(|i| {
                        let u = f64::from(i) / 48.0;
                        round((y0 * (1.0 - u) + y1 * u).inv())
                    }));
                } else {
                    way.extend((1..=48).map(|i| round(through(f64::from(i) / 48.0))));
                }
                z = through(1.0);
                way
            })
            .collect()
    }

    /// The network alone, port 1 to the source: S about `z0`.
    pub fn touchstone(&self, z0: f64) -> String {
        use std::fmt::Write;
        let mut o = format!(
            "! Matching network designed in Trace: port 1 to the source, 2 to the load\n# GHz S RI R {z0}\n"
        );
        for a in self.swept() {
            let s = self.s(a.f, z0);
            let g = |v: c64| format!(" {:.7} {:.7}", v.re, v.im);
            let _ = writeln!(o, "{:.6}{}{}{}{}", a.f, g(s[0]), g(s[1]), g(s[1]), g(s[2]));
        }
        o
    }

    /// S11, S21, S22 of the network alone.
    pub fn s(&self, f: f64, z0: f64) -> [c64; 3] {
        let [a, b, c, d] = self.chain(f);
        let (b, c) = (b * (1.0 / z0), c * z0);
        let den = a + b + c + d;
        [
            (a + b - c - d) / den,
            wave(2.0, 0.0) / den,
            (b + d - a - c) / den,
        ]
    }

    /// A line's width and length on the laminate, mm.
    pub fn copper(&self, p: &Part) -> Option<[f64; 2]> {
        self.laid(p).map(|[w, l, _]| [w, l])
    }

    /// Its width, its length, and that with what an open end adds.
    pub fn laid(&self, p: &Part) -> Option<[f64; 3]> {
        if p.kind.lumped() {
            return None;
        }
        let w = self.ask.sub.width(p.z)?;
        let e = self.ask.sub.line(w)?.eeff;
        let len = p.v / 360.0 * 299.792_458 / (self.ask.mid() * e.sqrt());
        let less = if p.kind == Kind::Open {
            self.ask.sub.open_end(w, e)
        } else {
            0.0
        };
        Some([w, (len - less).max(0.0), len])
    }

    /// From the source to the load, in words.
    pub fn sizes(&self) -> Vec<(String, String)> {
        (self.parts.iter().rev())
            .map(|p| {
                let mut t = if p.kind.lumped() {
                    format!("{} {}", said(p.v), p.kind.unit())
                } else {
                    format!("{:.1} Ω, {:.1}°", p.z, p.v)
                };
                if let Some([w, l]) = self.copper(p) {
                    t += &format!(" ({w:.3} mm wide, {l:.2} mm long)");
                }
                (p.kind.label().to_string(), t)
            })
            .collect()
    }

    /// The kinds, from the source to the load, short.
    pub fn name(&self) -> String {
        let n: Vec<&str> = (self.parts.iter().rev()).map(|p| p.kind.label()).collect();
        n.join(" – ")
    }

    /// How many of 100 keep the goal when every value is off by up to
    /// `off` (0.05 is 5%), and the reflection nine in ten stay below, dB.
    pub fn yields(&self, off: f64) -> [f64; 2] {
        const N: usize = 1000;
        let fs = self.ask.within(11);
        let ends: Vec<(c64, c64)> = (fs.iter())
            .map(|f| (self.ask.source.z(*f), self.ask.load.z(*f)))
            .collect();
        let mut seed = 0x2545_F491_4F6C_DD1D_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
        };
        let mut m = self.clone();
        let mut all: Vec<f64> = (0..N)
            .map(|_| {
                for (p, q) in m.parts.iter_mut().zip(&self.parts) {
                    p.v = q.v * (1.0 + off * next());
                    if !q.kind.lumped() {
                        p.z = q.z * (1.0 + off * next());
                    }
                }
                (fs.iter().zip(&ends))
                    .map(|(f, e)| m.back2(*f, e.0, e.1))
                    .fold(0.0, f64::max)
            })
            .collect();
        all.sort_by(f64::total_cmp);
        let goal = 10f64.powf(-self.ask.goal / 10.0) * (1.0 + 1e-9);
        let ok = all.partition_point(|v| *v <= goal);
        let nine = 10.0 * all[N * 9 / 10 - 1].max(1e-20).log10();
        [100.0 * ok as f64 / N as f64, nine]
    }

    /// Tuned: again from where it is.
    pub fn tuned(&self, n: usize, rounds: usize) -> Made {
        let fs = self.ask.within(n);
        let ends: Vec<(c64, c64)> = (fs.iter())
            .map(|f| (self.ask.source.z(*f), self.ask.load.z(*f)))
            .collect();
        let mut m = self.clone();
        for power in [1, 4] {
            let worst = |m: &Made| {
                (fs.iter().zip(&ends))
                    .map(|(f, e)| m.back2(*f, e.0, e.1))
                    .fold(1e-6, f64::max)
            };
            let top = if power == 1 { 1.0 } else { worst(&m) };
            let miss = |x: &[f64]| {
                let q = m.with(x);
                let mut r: Vec<f64> = (fs.iter().zip(&ends))
                    .map(|(f, e)| {
                        let g = q.back2(*f, e.0, e.1);
                        if power == 1 {
                            g.sqrt()
                        } else {
                            (g / top).powi(2)
                        }
                    })
                    .collect();
                r.extend(q.beyond());
                r
            };
            let x = least_squares(&miss, m.values(), rounds);
            let next = m.with(&x).inside();
            if power == 1 || worst(&next) < worst(&m) {
                m = next;
            }
        }
        m
    }

    pub(crate) fn values(&self) -> Vec<f64> {
        (self.parts.iter())
            .flat_map(|p| {
                let z = (!p.kind.lumped()).then_some(p.z.ln());
                [Some(p.v.ln()), z].into_iter().flatten()
            })
            .collect()
    }

    pub(crate) fn with(&self, x: &[f64]) -> Made {
        let mut m = self.clone();
        let mut x = x.iter().map(|v| v.clamp(-30.0, 30.0).exp());
        for p in &mut m.parts {
            p.v = x.next().unwrap_or(p.v);
            if !p.kind.lumped() {
                p.z = x.next().unwrap_or(p.z);
            }
        }
        m
    }

    /// How far values are outside what is allowed.
    pub(crate) fn beyond(&self) -> Vec<f64> {
        let out = |v: f64, r: [f64; 2]| 3.0 * ((r[0] / v).ln().max((v / r[1]).ln()).max(0.0));
        (self.parts.iter())
            .flat_map(|p| {
                let z = (!p.kind.lumped()).then(|| out(p.z, self.ask.z));
                [Some(out(p.v, self.ask.range(p.kind))), z]
                    .into_iter()
                    .flatten()
            })
            .collect()
    }

    pub(crate) fn inside(mut self) -> Made {
        for p in &mut self.parts {
            let r = self.ask.range(p.kind);
            p.v = p.v.clamp(r[0], r[1]);
            if !p.kind.lumped() {
                p.z = p.z.clamp(self.ask.z[0], self.ask.z[1]);
            }
        }
        self
    }

    /// Lumped values as they are sold: each in turn tried a step or two up
    /// and down until none is better, the lines tuned round them.
    fn bought(&self) -> Made {
        let mut m = self.clone();
        for p in m.parts.iter_mut().filter(|p| p.kind.lumped()) {
            p.v = e24(p.v);
        }
        for _ in 0..6 {
            let was = m.clone();
            for i in 0..m.parts.len() {
                if !m.parts[i].kind.lumped() {
                    continue;
                }
                let v = m.parts[i].v;
                let r = m.ask.range(m.parts[i].kind);
                for k in [0.82, 0.91, 1.1, 1.22] {
                    let mut q = m.clone();
                    q.parts[i].v = e24(v * k);
                    if (r[0]..=r[1]).contains(&q.parts[i].v) && q.worst()[0] < m.worst()[0] {
                        m = q;
                    }
                }
            }
            if m == was {
                break;
            }
        }
        m
    }
}

/// Three figures, without needless noughts.
pub fn said(v: f64) -> String {
    let n = (2 - v.abs().max(1e-12).log10().floor() as i32).clamp(0, 6) as usize;
    let t = format!("{v:.n$}");
    if t.contains('.') {
        t.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        t
    }
}

/// Every order of `n` kinds that is not another one in disguise.
fn ladders(style: Style, n: usize) -> Vec<Vec<Kind>> {
    use Kind::*;
    let of: &[Kind] = match style {
        Style::Lumped => &[SeriesL, SeriesC, ShuntL, ShuntC],
        Style::Lines => &[Line, Open, Short],
        Style::Both => &[Line, SeriesL, SeriesC, ShuntL, ShuntC],
    };
    let mut all: Vec<Vec<Kind>> = vec![vec![]];
    for _ in 0..n {
        all = (all.iter())
            .flat_map(|l| of.iter().map(move |k| (l, *k)))
            .filter(|(l, k)| match l.last() {
                None => true,
                Some(p) if *p == Line && *k == Line => true,
                // Two of a place side by side swap freely: one order only.
                Some(p) if (*p != Line && *k != Line) && p.shunt() == k.shunt() => {
                    style == Style::Lumped && (*p as u8) < (*k as u8)
                }
                _ => true,
            })
            .map(|(l, k)| [l.as_slice(), &[k]].concat())
            .collect();
    }
    if style == Style::Both {
        all.retain(|l| l.contains(&Line) && l.iter().any(|k| k.lumped()));
    }
    all
}

/// The networks there are, best first: those that reach the goal by the
/// fewest parts and least loss, then the rest by what comes back.
pub fn design(ask: &Ask) -> Result<Vec<Made>, String> {
    ask.check()?;
    let wave_db = if ask.style == Style::Lumped {
        0.0
    } else {
        wave_loss(ask)?
    };
    let (zs, zl) = (ask.source.z(ask.mid()), ask.load.z(ask.mid()));
    let mean = (zs.norm() * zl.norm()).sqrt();
    let w = 2.0 * PI * ask.mid();
    let mut found: Vec<Made> = Vec::new();
    for n in 1..=ask.most {
        let all = ladders(ask.style, n);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
        let mut got: Vec<Made> = std::thread::scope(|s| {
            let work: Vec<_> = (0..threads)
                .map(|_| {
                    s.spawn(|| {
                        let mut mine = Vec::new();
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some(l) = all.get(i) else {
                                break mine;
                            };
                            mine.push((i, best(ask, l, wave_db, mean, w)));
                        }
                    })
                })
                .collect();
            let mut v: Vec<(usize, Made)> = (work.into_iter())
                .flat_map(|t| t.join().unwrap_or_default())
                .collect();
            v.sort_by_key(|v| v.0);
            v.into_iter().map(|v| v.1).collect()
        });
        got.sort_by(|a, b| rank(a).total_cmp(&rank(b)));
        got.truncate(5);
        found.extend(got);
    }
    found.sort_by(|a, b| rank(a).total_cmp(&rank(b)));
    // A longer one is of no use when a shorter does as well.
    let mut kept: Vec<Made> = Vec::new();
    for m in found {
        let same = |o: &Made| {
            o.parts.len() < m.parts.len()
                && o.worst()[0] < m.worst()[0] + 0.2
                && o.worst()[1] > m.worst()[1] - 0.02
        };
        if !kept.iter().any(same) {
            kept.push(m);
        }
    }
    kept.truncate(12);
    Ok(kept)
}

/// What the laminate takes, dB a wavelength of a 50 ohm line.
fn wave_loss(ask: &Ask) -> Result<f64, String> {
    let bad = "No line of 50 Ω on this laminate.";
    let s = &ask.sub;
    let l = s.line(s.width(50.0).ok_or(bad)?).ok_or(bad)?;
    let f = ask.mid();
    let wave = 0.299_792_458 / (f * l.eeff.sqrt());
    let copper = l.r_ghz / (2.0 * l.z0) * f.sqrt() * 8.685_889_638;
    Ok(PI * l.tan_eff * 8.685_889_638 + copper * wave)
}

/// Less is better.
fn rank(m: &Made) -> f64 {
    let [back, gain] = m.worst();
    if back <= -m.ask.goal {
        m.parts.len() as f64 - gain
    } else {
        100.0 + back
    }
}

fn best(ask: &Ask, kinds: &[Kind], wave_db: f64, mean: f64, w: f64) -> Made {
    // Starts spread evenly (Kronecker's sequence).
    let spread = |i: usize, k: usize| {
        const STEP: [f64; 7] = [
            0.618_034, 0.754_878, 0.569_840, 0.819_173, 0.671_044, 0.856_675, 0.445_042,
        ];
        ((i + 1) as f64 * STEP[k % 7] + 0.37 * (k / 7) as f64).fract()
    };
    let start = |i: usize| Made {
        ask: ask.clone(),
        parts: (kinds.iter().enumerate())
            .map(|(k, kind)| {
                let u = spread(i, k);
                let x = mean * (2.4 * u - 1.2).exp();
                let v = match kind {
                    Kind::SeriesL | Kind::ShuntL => x / w,
                    Kind::SeriesC | Kind::ShuntC => 1e3 / (w * x),
                    _ => 20.0 + 130.0 * u,
                };
                let z = ask.z[0] * (ask.z[1] / ask.z[0]).powf(spread(i, k + 3));
                Part { kind: *kind, v, z }
            })
            .collect(),
        wave_db,
    };
    let quick = |m: &Made| m.worst()[0];
    let mut got: Vec<(f64, Made)> = (0..4 + 3 * kinds.len())
        .map(|i| {
            let m = start(i).tuned(7, 12);
            (quick(&m), m)
        })
        .collect();
    got.sort_by(|a, b| a.0.total_cmp(&b.0));
    got.truncate(3);
    (got.into_iter())
        .map(|(_, m)| {
            let mut m = m.tuned(17, 25);
            if ask.e24 {
                m = m.bought();
            }
            (quick(&m), m)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map_or_else(|| start(0), |v| v.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impedances_are_read() {
        for (t, r, x) in [
            ("50", 50.0, 0.0),
            ("25-j30", 25.0, -30.0),
            ("25 + 30j", 25.0, 30.0),
            ("j12.5", 0.0, 12.5),
            ("-j4", 0.0, -4.0),
            ("1e2+j2", 100.0, 2.0),
        ] {
            assert_eq!(End::parse(t), Ok(End::Fixed([r, x])), "{t}");
        }
        assert_eq!(
            End::parse("series:5,0.8,2"),
            Ok(End::Series([5.0, 0.8, 2.0]))
        );
        assert!(End::parse("25-30").is_err() && End::parse("series:5,1").is_err());
    }

    /// The textbook's L: 200 ohm to 50 is Q = √3, by hand.
    #[test]
    fn an_l_by_hand() {
        let ask = Ask {
            lo: 1.0,
            hi: 1.0,
            load: End::Fixed([200.0, 0.0]),
            most: 2,
            ql: 1e9,
            qc: 1e9,
            ..Default::default()
        };
        let all = design(&ask).unwrap();
        let (l, c) = (
            50.0 * 3f64.sqrt() / (2.0 * PI),
            3f64.sqrt() / 200.0 / (2.0 * PI) * 1e3,
        );
        let m = (all.iter())
            .find(|m| m.name() == "Series L – Shunt C")
            .unwrap();
        assert!((m.parts[0].v - c).abs() < 1e-2 * c, "{:?} {c}", m.parts);
        assert!((m.parts[1].v - l).abs() < 1e-2 * l, "{:?} {l}", m.parts);
        assert!(m.worst()[0] < -50.0 && m.worst()[1] > -0.01);
        // Its S between its own ends says the same.
        let [a, _, _] = m.s(1.0, 50.0);
        assert!((a.re - 0.0).hypot(a.im) > 0.3);
        // The way over the chart ends in the middle.
        let p = m.path(1.0, 50.0);
        let e = p.last().unwrap().last().unwrap();
        assert!(p.len() == 2 && e[0].hypot(e[1]) < 0.01, "{e:?}");
    }

    /// A quarter wave of the mean impedance.
    #[test]
    fn a_quarter_wave() {
        let ask = Ask {
            lo: 1.0,
            hi: 1.0,
            load: End::Fixed([100.0, 0.0]),
            style: Style::Lines,
            most: 1,
            ..Default::default()
        };
        let m = &design(&ask).unwrap()[0];
        let p = m.parts[0];
        assert!(p.kind == Kind::Line && (p.z - 70.7).abs() < 0.5, "{p:?}");
        assert!((p.v - 90.0).abs() < 1.0, "{p:?}");
        assert!(m.copper(&p).unwrap()[0] > 0.3);
    }

    /// More parts take a wide band closer to Bode and Fano's limit, never
    /// past it.
    #[test]
    fn a_wide_band_and_its_limit() {
        // 50 ohm across 1.5 pF, 2 to 4 GHz.
        let ask = Ask {
            lo: 2.0,
            hi: 4.0,
            load: End::Parallel([50.0, 0.0, 1.5]),
            ql: 1e6,
            qc: 1e6,
            l: [0.05, 1e3],
            c: [0.05, 1e3],
            goal: 40.0,
            ..Default::default()
        };
        let exact = -20.0 * (1.0 / (2.0 * 2.0 * 50.0 * 1.5e-3)) / std::f64::consts::LN_10;
        assert!((ask.limit() - exact).abs() < 0.03 * exact.abs());
        let by = |most: usize| {
            design(&Ask {
                most,
                ..ask.clone()
            })
            .unwrap()[0]
                .worst()[0]
        };
        let (two, four) = (by(2), by(4));
        assert!(four < two - 3.0 && four > exact, "{two} {four} {exact}");
    }

    #[test]
    fn values_there_are_and_their_spread() {
        let ask = Ask {
            e24: true,
            ..Default::default()
        };
        let all = design(&ask).unwrap();
        let m = &all[0];
        assert!(m.parts.iter().all(|p| (e24(p.v) - p.v).abs() < 1e-9));
        assert!(m.worst()[0] < -20.0, "{:?}", m.worst());
        let (tight, loose) = (m.yields(0.001), m.yields(0.2));
        assert!(tight[0] == 100.0 && loose[0] < 100.0 && loose[1] > tight[1]);
        // Power is accounted for: none is gained.
        assert!(all.iter().all(|m| m.swept().iter().all(|a| a.gain <= 1e-9)));
    }

    #[test]
    fn what_cannot_be_matched_is_said() {
        let bad = |load| {
            design(&Ask {
                load,
                ..Default::default()
            })
        };
        assert!(bad(End::Fixed([0.0, 20.0])).is_err());
        assert!(bad(End::Table("a.s1p".into(), vec![(1.0, [50.0, 0.0])])).is_err());
    }
}
