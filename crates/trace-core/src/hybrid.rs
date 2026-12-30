//! Hybrids of microstrip lines: the branch-line one, whose halves are a
//! quarter turn apart, and the ring (rat race), whose halves are alike from
//! one port and opposite from another. Copper alone, no parts. Each has a
//! wide-band sister of strips over each other, in `broadside`.
//!
//! The lines are a net of nodes solved whole, so S has every reflection
//! and loss in it; what corners and junctions add comes from a 3D solve,
//! by which `corrected` puts the sizes right.

use crate::broadside::Block;
use crate::coupler::db;
use crate::divider::{c, corners, islands, outlines, simplex, size, Widths};
use crate::filter_copper::Rect;
use crate::filter_line::Sub;
use faer::c64;
use std::f64::consts::PI;

const MM: f64 = 1e-3;
const C0: f64 = 299_792_458.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Two lines with branches between them: 1 in, 2 and 3 its halves a
    /// quarter turn apart, 4 isolated.
    Branch,
    /// A ring one and a half waves long: 1 gives 2 and 3 alike, 4 gives
    /// them opposite, 1 and 4 do not hear each other.
    Ring,
    /// Strips over each other: as `Branch`, over an octave and more.
    Wide90,
    /// The same with a folded pair after it: as `Ring`, wide.
    Wide180,
}

impl Kind {
    pub const ALL: [(&'static str, Kind); 4] = [
        ("branch-line", Kind::Branch),
        ("ring", Kind::Ring),
        ("wide-90", Kind::Wide90),
        ("wide-180", Kind::Wide180),
    ];

    /// Of strips over each other?
    pub fn wide(self) -> bool {
        matches!(self, Kind::Wide90 | Kind::Wide180)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Branch => "Branch-line hybrid, 90°",
            Kind::Ring => "Ring hybrid (rat race), 180°",
            Kind::Wide90 => "Wide-band hybrid, 90°",
            Kind::Wide180 => "Wide-band hybrid, 180°",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ask {
    pub kind: Kind,
    /// The band, GHz.
    pub lo: f64,
    pub hi: f64,
    pub z0: f64,
    /// Branches of a branch-line one: 2 to 4, the more the wider. Of
    /// strips over each other: 1 section or 3.
    pub branches: usize,
    /// Isolation wanted, dB: it counts as much as 20 dB of what the ports
    /// send back.
    pub iso: f64,
    /// Narrowest line, mm.
    pub least: f64,
    /// Between strips over each other, mm.
    pub mid: f64,
    /// Lines from the ports to the hybrid, mm.
    pub feed: f64,
    pub sub: Sub,
}

impl Ask {
    pub fn new(kind: Kind) -> Ask {
        if kind.wide() {
            return Ask {
                kind,
                lo: 2.0,
                hi: 4.0,
                z0: 50.0,
                branches: 1,
                least: 0.15,
                iso: 30.0,
                mid: 0.1,
                feed: 6.0,
                sub: Sub {
                    strip: true,
                    er: 3.0,
                    tand: 0.001,
                    h: 1.624,
                    t: 0.018,
                    rough: 0.0,
                    sigma: crate::filter_line::COPPER,
                },
            };
        }
        Ask {
            kind,
            lo: 2.2,
            hi: 2.8,
            z0: 50.0,
            branches: 3,
            least: 0.15,
            iso: 25.0,
            mid: 0.1,
            feed: 6.0,
            sub: Sub {
                strip: false,
                er: 3.66,
                tand: 0.0037,
                h: 0.508,
                t: 0.035,
                rough: 0.0,
                sigma: crate::filter_line::COPPER,
            },
        }
    }
}

/// S between the four ports.
pub type S = [[c64; 4]; 4];

#[derive(Clone, Debug)]
pub struct Made {
    pub ask: Ask,
    /// Width of the ports' lines, mm.
    pub w0: f64,
    /// Branch-line: the branches' widths, outer one first, up to the
    /// middle. Ring: the width from port 2 past 1 to 3, from 3 to 4, and
    /// of the long way round.
    pub across: Vec<f64>,
    /// Branch-line: the lines' widths between branches, up to the middle.
    pub along: Vec<f64>,
    /// Branch-line: between two branches, and a branch's own. Ring: from
    /// port 1 to 2 (and 3), and from 3 to 4. Middle to middle, mm.
    pub len: [f64; 2],
    /// Strips over each other: all of it is here.
    pub wide: Option<Box<crate::broadside::Wide>>,
    lines: Option<Widths>,
}

/// Copper, and the ports: where, and whether on a side (x) or not (y).
pub struct Plan {
    pub top: Vec<Rect>,
    pub frame: Rect,
    pub ports: [([f64; 2], bool); 4],
}

pub fn design(ask: &Ask) -> Result<Made, String> {
    if !(ask.lo > 0.0 && ask.hi > ask.lo && ask.hi < 100.0) {
        return Err("The band: from below to above, in GHz.".into());
    }
    if ask.kind.wide() {
        let mut m = Made {
            ask: *ask,
            w0: 0.0,
            across: Vec::new(),
            along: Vec::new(),
            len: [0.0; 2],
            wide: Some(Box::new(crate::broadside::Wide::new(ask)?)),
            lines: None,
        };
        // Its corners' places and losses are known once it has sizes.
        for _ in 0..2 {
            m.tune(0.4, false);
            m.settle()?;
        }
        return Ok(m);
    }
    if !(2..=4).contains(&ask.branches) {
        return Err("Branches: 2 to 4.".into());
    }
    let s = &ask.sub;
    if !(s.h > 0.0 && s.er >= 1.0 && ask.least > 0.01 && ask.z0 > 10.0) {
        return Err("The laminate or the ports are not possible.".into());
    }
    let bad = "The field solver finds no line on this laminate.";
    let most = (12.0 * s.h).max(4.0 * ask.least);
    let lines = Widths::new(s, ask.least, most, None).ok_or(bad)?;
    let mid = (ask.lo + ask.hi) / 2.0;
    let w0 = (lines.width(ask.z0) * 100.0).round() / 100.0;
    let long = |z: f64| {
        let e = lines.at(&lines.single, lines.width(z)).e;
        C0 / (mid * 1e9) / e.sqrt() / 4.0 / MM
    };
    let r = 2.0_f64.sqrt();
    let w = |z: f64| lines.width(z * ask.z0);
    let mut m = match ask.kind {
        Kind::Branch => {
            let across = match ask.branches {
                2 => vec![w(1.0)],
                3 => vec![w(2.4), w(0.71)],
                _ => vec![w(3.5), w(0.9)],
            };
            Made {
                ask: *ask,
                w0,
                across,
                along: vec![w(1.0 / r); ask.branches / 2],
                wide: None,
                len: [long(ask.z0 / r), long(ask.z0)],
                lines: Some(lines.clone()),
            }
        }
        _ => Made {
            ask: *ask,
            w0,
            across: vec![w(r); 3],
            along: Vec::new(),
            wide: None,
            len: [long(ask.z0 * r); 2],
            lines: Some(lines.clone()),
        },
    };
    m.tune(0.4, false);
    m.round();
    Ok(m)
}

/// `a x = b` by elimination; b's columns are the answers' after it.
fn eliminate(a: &mut [Vec<c64>], b: &mut [Vec<c64>]) {
    let n = a.len();
    for i in 0..n {
        let big = |k: &usize| size(a[*k][i]);
        let p = (i..n).max_by(|x, y| big(x).total_cmp(&big(y))).unwrap_or(i);
        a.swap(i, p);
        b.swap(i, p);
        let one = c(1.0, 0.0) / a[i][i];
        a[i].iter_mut().chain(&mut b[i]).for_each(|v| *v *= one);
        let (ai, bi) = (a[i].clone(), b[i].clone());
        for k in (0..n).filter(|k| *k != i) {
            let f = a[k][i];
            a[k].iter_mut().zip(&ai).for_each(|(v, w)| *v -= f * *w);
            b[k].iter_mut().zip(&bi).for_each(|(v, w)| *v -= f * *w);
        }
    }
}

/// S of a net of places whose first four are the ports.
pub(crate) fn scattered(mut y: Vec<Vec<c64>>, z0: f64) -> S {
    let (n, zero) = (y.len(), c(0.0, 0.0));
    let g = 1.0 / z0;
    let mut b = vec![vec![zero; 4]; n];
    for p in 0..4 {
        y[p][p] += c(g, 0.0);
        b[p][p] = c(2.0 * g, 0.0);
    }
    eliminate(&mut y, &mut b);
    let mut s = [[zero; 4]; 4];
    for i in 0..4 {
        for k in 0..4 {
            s[i][k] = b[i][k] - c(f64::from(u8::from(i == k)), 0.0);
        }
    }
    s
}

impl Made {
    /// Its lines: from node, to node, width, length. The ports are the
    /// first four nodes.
    fn net(&self) -> Vec<(usize, usize, f64, f64)> {
        let (a, [l, v]) = (&self.ask, self.len);
        let mut o = Vec::new();
        match a.kind {
            Kind::Branch => {
                let n = a.branches;
                let (up, low) = (|i: usize| 4 + 2 * i, |i: usize| 5 + 2 * i);
                for (p, q) in [up(0), up(n - 1), low(n - 1), low(0)].iter().enumerate() {
                    o.push((p, *q, self.w0, a.feed));
                }
                for i in 0..n {
                    o.push((up(i), low(i), self.across[i.min(n - 1 - i)], v));
                    if i + 1 < n {
                        let w = self.along[i.min(n - 2 - i)];
                        o.push((up(i), up(i + 1), w, l));
                        o.push((low(i), low(i + 1), w, l));
                    }
                }
            }
            Kind::Ring => {
                // Nodes 4.. are where ports 1.. meet the ring.
                o.extend((0..4).map(|p| (p, 4 + p, self.w0, a.feed)));
                o.push((4, 5, self.across[0], l));
                o.push((4, 6, self.across[0], l));
                o.push((6, 7, self.across[1], v));
                o.push((7, 5, self.across[2], 2.0 * l + v));
            }
            Kind::Wide90 | Kind::Wide180 => {}
        }
        o
    }

    /// S at `f` GHz, the ports' lines included.
    pub fn s(&self, f: f64) -> S {
        if let Some(w) = &self.wide {
            return w.s(f);
        }
        let net = self.net();
        let n = 1 + net.iter().map(|l| l.0.max(l.1)).max().unwrap_or(3);
        let zero = c(0.0, 0.0);
        let mut y = vec![vec![zero; n]; n];
        let Some(lines) = &self.lines else {
            return [[zero; 4]; 4];
        };
        for (a, b, w, len) in net {
            let way = lines.at(&lines.single, w);
            let m = way.line(len, f, self.ask.sub.rough);
            let one = c(1.0, 0.0) / m[1];
            y[a][a] += m[3] * one;
            y[b][b] += m[0] * one;
            y[a][b] -= one;
            y[b][a] -= one;
        }
        scattered(y, self.ask.z0)
    }

    fn free(&self) -> Vec<f64> {
        if let Some(w) = &self.wide {
            return w.free();
        }
        let all = self.across.iter().chain(&self.along).chain(&self.len);
        all.map(|v| v.ln()).collect()
    }

    fn put(&mut self, x: &[f64]) {
        if let Some(w) = &mut self.wide {
            return w.put(x);
        }
        let a = self.ask;
        let mut v = x.iter().map(|v| v.exp());
        let k = self.across.len() + self.along.len();
        self.len = [x[k].exp(), x[k + 1].exp()];
        // Not wider than leaves it a line.
        let most = 12.0 * a.sub.h;
        let to = [0.6 * self.len[0], 0.6 * self.len[1]].map(|v| v.min(most).max(a.least));
        let ring = a.kind == Kind::Ring;
        for w in &mut self.across {
            let t = if ring { to[0].min(to[1]) } else { to[0] };
            *w = v.next().unwrap_or(1.0).clamp(a.least, t);
        }
        for w in &mut self.along {
            *w = v.next().unwrap_or(1.0).clamp(a.least, to[1]);
        }
    }

    /// The poorest of what should be small at one frequency, dB: what the
    /// ports send back, what the isolated ones hear, and how unlike the
    /// halves are (1 dB of it counts as -18).
    fn poor(&self, s: &S) -> f64 {
        let mut v = (0..4).map(|p| db(s[p][p])).fold(f64::MIN, f64::max);
        // (Impedances no strips have.)
        let none = self.wide.as_ref().map_or(0.0, |w| w.beyond());
        let (iso, pairs) = self.roles();
        for (a, b) in iso {
            v = v.max(db(s[a][b]) + self.ask.iso - 20.0);
        }
        for (p, a, b) in pairs {
            let k = size(s[a][p]) / size(s[b][p]).max(1e-9);
            v = v.max(20.0 * (k.max(1.0 / k) - 1.0).max(1e-6).log10());
            if self.wide.is_some() {
                let d = self.astray(s, p, a, b);
                v = v.max(20.0 * d.max(1e-6).log10());
            }
        }
        v + 300.0 * none
    }

    /// How far apart in phase ports 2 and 3 are, beyond what they should
    /// be, degrees: with the wave into port 1, and into port 4.
    pub fn phases(&self, s: &S) -> [f64; 2] {
        [0, 3].map(|p| self.turned(s, p, 1, 2).to_degrees())
    }

    fn astray(&self, s: &S, p: usize, q: usize, r: usize) -> f64 {
        self.turned(s, p, q, r).abs()
    }

    /// How far the phases of port `p`'s halves are from where they should
    /// be, radians.
    fn turned(&self, s: &S, p: usize, q: usize, r: usize) -> f64 {
        let (u, v) = (s[q][p], s[r][p]);
        let turn = match (self.ask.kind, p) {
            (Kind::Branch | Kind::Wide90, 3) => -PI / 2.0,
            (Kind::Branch | Kind::Wide90, _) => PI / 2.0,
            (Kind::Ring | Kind::Wide180, 0) => 0.0,
            _ => PI,
        };
        let d = u.im.atan2(u.re) - v.im.atan2(v.re) - turn;
        (d + PI).rem_euclid(2.0 * PI) - PI
    }

    /// Ports that should not hear each other, and each port with its two
    /// halves (counted from 0).
    #[allow(clippy::type_complexity)]
    fn roles(&self) -> ([(usize, usize); 2], Vec<(usize, usize, usize)>) {
        match self.ask.kind {
            Kind::Branch | Kind::Wide90 => ([(0, 3), (1, 2)], vec![(0, 1, 2)]),
            Kind::Ring | Kind::Wide180 => ([(0, 3), (1, 2)], vec![(0, 1, 2), (3, 1, 2)]),
        }
    }

    fn band(&self, n: u32) -> Vec<f64> {
        let a = &self.ask;
        (0..=n)
            .map(|i| a.lo + (a.hi - a.lo) * f64::from(i) / f64::from(n))
            .collect()
    }

    fn search(&self, cost: &dyn Fn(&[f64]) -> f64, spread: f64) -> Vec<f64> {
        let from = self.free();
        let mut best = (cost(&from), from.clone());
        for start in 0..8 {
            let mut x = from.clone();
            for (i, v) in x.iter_mut().enumerate() {
                let u = (f64::from(start) * 0.618_034 * (i as f64 + 1.0)).fract();
                *v += if start == 0 { 0.0 } else { spread * (u - 0.5) };
            }
            for step in [0.4, -0.25, 0.1, -0.03] {
                x = simplex(cost, x, step * spread, 900);
            }
            let k = cost(&x);
            if k < best.0 {
                best = (k, x);
            }
        }
        best.1
    }

    fn at(&self, x: &[f64]) -> Made {
        let mut m = self.clone();
        m.put(x);
        m
    }

    /// Tuned; near where it was, if so asked: within `most` of itself.
    fn tune(&mut self, most: f64, near: bool) {
        let (f, from, by) = (self.band(14), self.free(), most);
        let cost = |x: &[f64]| {
            let m = self.at(x);
            let v: Vec<f64> = f.iter().map(|f| m.poor(&m.s(*f))).collect();
            let most = v.iter().copied().fold(f64::MIN, f64::max);
            let far = (x.iter().zip(&from)).map(|(a, b)| ((a - b).abs() - by).max(0.0));
            let far = if near { 300.0 * far.sum::<f64>() } else { 0.0 };
            most + v.iter().sum::<f64>() / 400.0 + far
        };
        let x = self.search(&cost, most);
        self.put(&x);
    }

    /// Strips over each other: the sizes that give what was tuned.
    pub fn settle(&mut self) -> Result<(), String> {
        if let Some(w) = &mut self.wide {
            w.settle()?;
            self.w0 = w.real.w0;
        }
        Ok(())
    }

    fn round(&mut self) {
        let all = self.across.iter_mut().chain(&mut self.along);
        for v in all.chain(&mut self.len) {
            *v = (*v * 100.0).round() / 100.0;
        }
    }

    /// Sizes put right by a 3D solve of them, or a measurement: which sizes
    /// the lines would need to act so is found, and what even those leave
    /// is kept; then both are made up for, no size by more than `most` (of
    /// itself).
    pub fn corrected(&self, found: &[(f64, S)], most: f64) -> Made {
        let a = &self.ask;
        let seen: Vec<&(f64, S)> = (found.iter())
            .filter(|(f, _)| (0.95 * a.lo..=1.05 * a.hi).contains(f))
            .collect();
        if seen.is_empty() {
            return self.clone();
        }
        if self.wide.is_some() {
            let seen: Vec<(f64, S)> = seen.into_iter().copied().collect();
            let mut m = self.clone();
            if let Some(w) = &mut m.wide {
                w.learn(&seen);
            }
            m.tune(most, true);
            if m.settle().is_err() {
                return self.clone();
            }
            return m;
        }
        let from = self.free();
        let miss = |m: &Made, f: f64, v: &S| {
            let mut d = m.s(f);
            for i in 0..4 {
                for k in 0..4 {
                    d[i][k] = v[i][k] - d[i][k];
                }
            }
            d
        };
        let fit = |x: &[f64]| {
            let m = self.at(x);
            let all = (seen.iter()).map(|(f, v)| {
                let d = miss(&m, *f, v);
                d.iter().flatten().map(|d| size(*d).powi(2)).sum::<f64>()
            });
            let far = x.iter().zip(&from).map(|(a, b)| (a - b).powi(2));
            all.sum::<f64>() / seen.len() as f64 + 0.02 * far.sum::<f64>()
        };
        let mut acts = from.clone();
        for step in [0.05, -0.03, 0.02, -0.01] {
            acts = simplex(&fit, acts, step, 1200);
        }
        let off: Vec<f64> = acts.iter().zip(&from).map(|(a, b)| a - b).collect();
        let m = self.at(&acts);
        let more: Vec<(f64, S)> = (seen.iter()).map(|(f, v)| (*f, miss(&m, *f, v))).collect();
        let cost = |x: &[f64]| {
            let y: Vec<f64> = x.iter().zip(&off).map(|(x, o)| x + o).collect();
            let m = self.at(&y);
            let (mut worst, mut sum) = (f64::MIN, 0.0);
            for (f, d) in (more.iter()).filter(|(f, _)| (a.lo - 1e-9..=a.hi + 1e-9).contains(f)) {
                let mut s = m.s(*f);
                for i in 0..4 {
                    for k in 0..4 {
                        s[i][k] += d[i][k];
                    }
                }
                let v = self.poor(&s);
                worst = worst.max(v);
                sum += v / 20.0 / more.len() as f64;
            }
            let far = (x.iter().zip(&from)).map(|(a, b)| ((a - b).abs() - most).max(0.0));
            worst + sum + 300.0 * far.sum::<f64>()
        };
        let mut m = self.at(&self.search(&cost, most));
        m.round();
        if m.settle().is_err() {
            return self.clone();
        }
        m
    }

    /// Of S over the band: the most a port sends back, the most an isolated
    /// one hears, the most the halves differ (dB), how far their phases are
    /// from where they should be (degrees), the most lost (dB).
    pub fn worst(&self, of: &[(f64, S)]) -> [f64; 5] {
        let a = &self.ask;
        let mut w = [f64::MIN, f64::MIN, 0.0, 0.0, 0.0];
        let (iso, pairs) = self.roles();
        for (_, s) in (of.iter()).filter(|(f, _)| (a.lo - 1e-9..=a.hi + 1e-9).contains(f)) {
            for (p, r) in s.iter().enumerate() {
                w[0] = f64::max(w[0], db(r[p]));
            }
            for (p, q) in iso {
                w[1] = f64::max(w[1], db(s[p][q]));
            }
            for (p, q, r) in &pairs {
                let (u, v) = (s[*q][*p], s[*r][*p]);
                w[2] = f64::max(w[2], (db(u) - db(v)).abs());
                w[3] = f64::max(w[3], self.astray(s, *p, *q, *r).to_degrees());
                let all = size(u).powi(2) + size(v).powi(2);
                w[4] = f64::max(w[4], -10.0 * all.max(1e-9).log10());
            }
        }
        w
    }

    /// The poorest over the band, dB: what a design is tuned for.
    pub fn poorest(&self, of: &[(f64, S)]) -> f64 {
        let a = &self.ask;
        (of.iter())
            .filter(|(f, _)| (a.lo - 1e-9..=a.hi + 1e-9).contains(f))
            .map(|(_, s)| self.poor(s))
            .fold(f64::MIN, f64::max)
    }

    pub fn own(&self) -> Vec<(f64, S)> {
        (self.sweep(80).into_iter())
            .map(|f| (f, self.s(f)))
            .collect()
    }

    fn sweep(&self, n: u32) -> Vec<f64> {
        let a = &self.ask;
        let d = a.hi - a.lo;
        let (from, to) = ((a.lo - 0.5 * d).max(0.2 * a.lo), a.hi + 0.5 * d);
        (0..=n)
            .map(|i| from + (to - from) * f64::from(i) / f64::from(n))
            .collect()
    }

    pub fn plan(&self) -> Plan {
        let (a, [l, v]) = (&self.ask, self.len);
        let h = self.w0 / 2.0;
        let mut top: Vec<Rect> = Vec::new();
        let edge = 4.0 + h;
        match a.kind {
            Kind::Branch => {
                let n = a.branches;
                let end = l * (n - 1) as f64;
                let y = v / 2.0;
                for s in [-y, y] {
                    top.push([-a.feed, s - h, 0.0, s + h]);
                    top.push([end, s - h, end + a.feed, s + h]);
                    for i in 0..n - 1 {
                        let w = self.along[i.min(n - 2 - i)] / 2.0;
                        let x = l * i as f64;
                        top.push([x, s - w, x + l, s + w]);
                    }
                }
                for i in 0..n {
                    let w = self.across[i.min(n - 1 - i)] / 2.0;
                    let x = l * i as f64;
                    top.push([x - w, -y, x + w, y]);
                }
                let (left, right) = (-a.feed, end + a.feed);
                Plan {
                    top,
                    frame: [left, -y - edge, right, y + edge],
                    ports: [
                        ([left, y], true),
                        ([right, y], true),
                        ([right, -y], true),
                        ([left, -y], true),
                    ],
                }
            }
            // (Those have a plan of their own: `wide`.)
            _ => {
                // Ports 2, 1, 3 along the lower side, 4 over 3; the long
                // way is the upper side and the left one.
                let w = [0, 1, 2].map(|i| self.across[i] / 2.0);
                let e = 2.0 * l;
                top.push([-w[2], -w[0], e + w[1], w[0]]);
                top.push([e - w[1], -w[0], e + w[1], v + w[2]]);
                top.push([-w[2], v - w[2], e + w[1], v + w[2]]);
                top.push([-w[2], -w[0], w[2], v + w[2]]);
                top.push([-a.feed, -h, 0.0, h]);
                top.push([e, -h, e + a.feed, h]);
                top.push([e, v - h, e + a.feed, v + h]);
                top.push([l - h, -a.feed, l + h, 0.0]);
                Plan {
                    top,
                    frame: [-a.feed, -a.feed, e + a.feed, v + edge],
                    ports: [
                        ([l, -a.feed], false),
                        ([-a.feed, 0.0], true),
                        ([e + a.feed, 0.0], true),
                        ([e + a.feed, v], true),
                    ],
                }
            }
        }
    }

    pub fn sizes(&self) -> Vec<(String, String)> {
        if let Some(w) = &self.wide {
            return w.sizes();
        }
        let f = self.plan().frame;
        let mut v: Vec<(String, String)> = Vec::new();
        let mut put = |k: &str, t: String| v.push((k.into(), t));
        put(
            "Board",
            format!("{:.1} x {:.1} mm", f[2] - f[0], f[3] - f[1]),
        );
        put("Ports' lines", format!("{:.2} mm wide", self.w0));
        let way = |w: f64, l: f64| format!("{w:.2} mm wide, {l:.2} mm long");
        let [l, h] = self.len;
        match self.ask.kind {
            Kind::Branch => {
                let n = self.ask.branches;
                for i in 0..n {
                    let t = way(self.across[i.min(n - 1 - i)], h);
                    put(&format!("Branch {}", i + 1), t);
                }
                for i in 0..n - 1 {
                    let t = way(self.along[i.min(n - 2 - i)], l);
                    put(&format!("Lines, branch {} to {}", i + 1, i + 2), t);
                }
            }
            _ => {
                put("Ring, port 1 to 2 and to 3", way(self.across[0], l));
                put("Ring, port 3 to 4", way(self.across[1], h));
                put(
                    "Ring, the long way, 4 to 2",
                    way(self.across[2], 2.0 * l + h),
                );
            }
        }
        v
    }

    /// The sizes as the command line takes them.
    pub fn keys(&self) -> String {
        if let Some(w) = &self.wide {
            let v: Vec<String> = w.values().iter().map(f64::to_string).collect();
            return format!("tuned={}", v.join(","));
        }
        let list = |v: &[f64]| {
            let v: Vec<String> = v.iter().map(|v| format!("{v:.2}")).collect();
            v.join(",")
        };
        let mut o = format!("across={} ", list(&self.across));
        if !self.along.is_empty() {
            o += &format!("along={} ", list(&self.along));
        }
        o + &format!("len={}", list(&self.len))
    }

    pub fn warnings(&self) -> Vec<String> {
        let a = &self.ask;
        let mut v = (self.wide.as_ref()).map_or_else(Vec::new, |w| w.warnings(a.least));
        let p = self.poorest(&self.own());
        if p > -17.0 {
            v.push(match a.kind {
                Kind::Branch if a.branches < 4 => {
                    format!("Only {p:.1} dB over this band: another branch, or a narrower band.")
                }
                _ if a.kind.wide() && a.branches == 1 => {
                    format!("Only {p:.1} dB over this band: three sections, or a narrower band.")
                }
                _ => format!("Only {p:.1} dB over this band: a narrower one."),
            });
        }
        if a.kind == Kind::Branch && self.across[0] <= a.least * 1.02 {
            v.push(format!(
                "The outer branches want lines narrower than {} mm: a thicker laminate.",
                a.least
            ));
        }
        v
    }

    pub fn model(&self) -> crate::fem3d::Model {
        if let Some(w) = &self.wide {
            return w.model(Block::All);
        }
        // Sheets, wider by what the copper's thickness does.
        let mut m = self.clone();
        let sub = self.ask.sub;
        (m.across.iter_mut().chain(&mut m.along))
            .chain([&mut m.w0])
            .for_each(|w| *w = sub.sheet_width(*w));
        // The board stays as big as it is.
        let mut p = m.plan();
        let real = self.plan();
        (p.frame, p.ports) = (real.frame, real.ports);
        m.build(&p)
    }

    /// Its copper as drawn, for HFSS to give its thickness.
    pub fn made(&self) -> crate::fem3d::Model {
        match &self.wide {
            Some(w) => w.made(),
            None => self.build(&self.plan()),
        }
    }

    fn build(&self, p: &Plan) -> crate::fem3d::Model {
        use crate::antenna::{dbox, sheet};
        use crate::fem3d::{Copper, Lumped, Model, Wall};
        let (s, f) = (&self.ask.sub, p.frame);
        let mut sheets = vec![sheet(0.0, &corners(&f), 0)];
        sheets.extend(pieces(&p.top).iter().map(|q| sheet(s.h, q, 1)));
        let h = self.w0 / 2.0;
        let lumped = (p.ports.iter().enumerate())
            .map(|(i, (at, side))| {
                let (z, mid) = if *side {
                    (at[0], at[1])
                } else {
                    (at[1], at[0])
                };
                Lumped {
                    film: false,
                    name: format!("P{}", i + 1),
                    axis: usize::from(!side),
                    z: z * MM,
                    lo: [(mid - h) * MM, 0.0],
                    hi: [(mid + h) * MM, s.h * MM],
                    dir: 1,
                    r: self.ask.z0,
                }
            })
            .collect();
        let air = 4.0 * s.h.max(1.0);
        let high = (10.0 * s.h).max(8.0);
        let side = Wall::Radiation;
        Model {
            spec_ghz: None,
            lo: [(f[0] - air) * MM, (f[1] - air) * MM, 0.0],
            hi: [(f[2] + air) * MM, (f[3] + air) * MM, (s.h + high) * MM],
            walls: [side, side, side, side, Wall::Pec, side],
            er: 1.0,
            solids: vec![dbox([f[0], f[1], 0.0], [f[2], f[3], s.h], s.er, s.tand)],
            sheets,
            ports: Vec::new(),
            copper: Some(Copper {
                rough_um: s.rough,
                sigma: crate::filter_line::COPPER,
                walls: [false, false, false, false, true, false],
            }),
            lumped,
        }
    }

    pub fn setup(&self, unknowns: usize) -> crate::fem3d::Setup {
        let a = &self.ask;
        crate::fem3d::Setup {
            start: (unknowns > 0).then(|| match &self.wide {
                Some(w) => {
                    // (6.2 unknowns a tetrahedron. The 180 degree one takes
                    // the fine grid whatever it needs, some 600 000: on the
                    // other its lines across the board read 45 ohm, and it
                    // sent back -13 dB where HFSS has -22.)
                    let m = w.mesh(a.hi, Block::All, 0.5);
                    if a.kind == Kind::Wide180 || m.tets.len() * 31 < unknowns * 5 {
                        m
                    } else {
                        w.mesh(a.hi, Block::All, 9.0)
                    }
                }
                None => self.model().every_edge(a.hi, unknowns),
            }),
            f_adapt: a.hi,
            sweep: self.sweep(40),
            max_unknowns: unknowns,
            max_passes: 12,
            z_ref: Some(a.z0),
            order: 2,
            // (What is 30 dB down is told to 2 dB by 0.006.)
            delta_s: if self.wide.is_some() { 0.006 } else { 0.01 },
            ..Default::default()
        }
    }

    /// The adding and subtracting one, tuned by its parts: the coupler, the
    /// folded pair and the long line, each solved alone. Small, they come
    /// out exact where the whole does not, and each tells what it adds.
    pub fn by_parts(
        &self,
        unknowns: usize,
        rounds: usize,
        say: &dyn Fn(&str) -> bool,
    ) -> Result<Made, String> {
        let mut m = self.clone();
        let a = &self.ask;
        for _ in 0..rounds {
            for of in [Block::All, Block::Fold, Block::Long] {
                let Some(w) = &mut m.wide else {
                    return Ok(m);
                };
                let whole = of == Block::All;
                let part = if whole { w.coupler() } else { (**w).clone() };
                let mut set = self.setup(unknowns);
                set.start =
                    (unknowns > 0).then(|| part.mesh(a.hi, of, if whole { 9.0 } else { 0.3 }));
                set.sweep = (0..=10)
                    .map(|i| a.lo * 0.95 + (a.hi * 1.05 - a.lo * 0.95) * f64::from(i) / 10.0)
                    .collect();
                let name = ["The coupler", "The folded pair", "The long line"][of as usize];
                if !say(&format!("{name} alone:")) {
                    return Err("Stopped.".into());
                }
                let sol = crate::fem3d::solve(&part.model(of), &set, |l| say(l))?;
                let n = if whole { 4 } else { 2 };
                let none = c(0.0, 0.0);
                let found: Vec<(f64, S)> = (sol.f.iter().zip(&sol.s))
                    .map(|(f, s)| {
                        let v = grid(|i, k| if i < n && k < n { s[n * i + k] } else { none });
                        (*f, v)
                    })
                    .collect();
                w.learn_block(of, &found);
                let left = (found.iter())
                    .map(|(f, v)| {
                        let s = if whole { w.coupler() } else { (**w).clone() }.lines(*f, of);
                        (0..n * n)
                            .map(|i| size(v[i / n][i % n] - s[i / n][i % n]))
                            .fold(0.0, f64::max)
                    })
                    .fold(0.0, f64::max);
                for (f, v) in &found {
                    let u = if whole { w.coupler() } else { (**w).clone() }.lines(*f, of);
                    let deg = |v: c64| v.im.atan2(v.re).to_degrees();
                    say(&format!(
                        "    {f:.2} GHz: S11 {:.1} dB (lines {:.1}), S21 {:.2} dB, {:.1} deg off",
                        db(v[0][0]),
                        db(u[0][0]),
                        db(v[1][0]),
                        deg(v[1][0] / u[1][0])
                    ));
                }
                say(&format!(
                    "  lines and strays leave {left:.3} of its S; strays {:.3?}",
                    w.stray
                ));
            }
            m.tune(0.2, true);
            m.settle()?;
        }
        Ok(m)
    }

    pub fn solved(&self, sol: &crate::fem3d::Solution) -> Vec<(f64, S)> {
        (sol.f.iter().zip(&sol.s))
            .map(|(f, s)| (*f, grid(|i, k| s[4 * i + k])))
            .collect()
    }

    pub fn script(&self, name: &str, unknowns: usize) -> crate::hfss::Export {
        let mut set = self.setup(unknowns);
        set.start = None;
        set.sweep = self.sweep(200);
        let opt = crate::hfss::Options {
            name: name.into(),
            copper: self.ask.sub.t,
            thick: true,
            ..Default::default()
        };
        let title = format!("Trace: {}", self.ask.kind.label());
        crate::hfss::script_with(&self.made(), &set, &title, &opt)
    }

    /// S as a .s4p file.
    pub fn touchstone(&self, of: &[(f64, S)]) -> String {
        use std::fmt::Write;
        let mut o = format!(
            "! {} designed in Trace\n# GHz S RI R {}\n",
            self.ask.kind.label(),
            self.ask.z0
        );
        for (f, s) in of {
            let _ = write!(o, "{f:.6}");
            for r in s {
                for v in r {
                    let _ = write!(o, " {:.7} {:.7}", v.re, v.im);
                }
                o.push('\n');
            }
        }
        o
    }

    /// A board of its own.
    pub fn to_board(&self) -> crate::Board {
        use crate::divider::{area, bare_board};
        if let Some(w) = &self.wide {
            return w.to_board(self.ask.hi);
        }
        let p = self.plan();
        let mut b = bare_board(&self.ask.sub, &p.frame);
        b.nets.push(crate::Net {
            name: "RF".into(),
            ..Default::default()
        });
        let net = b.nets.len() as u32 - 1;
        for q in pieces(&p.top) {
            area(&mut b, 0, net, vec![q]);
        }
        area(&mut b, 1, 0, vec![corners(&p.frame)]);
        b
    }
}

fn grid(of: impl Fn(usize, usize) -> c64) -> S {
    let mut s = [[c(0.0, 0.0); 4]; 4];
    for (i, r) in s.iter_mut().enumerate() {
        for (k, v) in r.iter_mut().enumerate() {
            *v = of(i, k);
        }
    }
    s
}

/// Copper with holes in it as outlines without: cut midway
/// between the rectangles that stand upright, so through every hole.
fn pieces(top: &[Rect]) -> Vec<Vec<[f64; 2]>> {
    let mut cut: Vec<f64> = (top.iter())
        .filter(|r| r[3] - r[1] > 3.0 * (r[2] - r[0]) && r[1] < r[3])
        .map(|r| (r[0] + r[2]) / 2.0)
        .collect();
    cut.sort_by(f64::total_cmp);
    cut.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let cut: Vec<f64> = cut.windows(2).map(|w| (w[0] + w[1]) / 2.0).collect();
    let far = 1e6;
    let ends: Vec<f64> = [-far].into_iter().chain(cut).chain([far]).collect();
    let mut o = Vec::new();
    for w in ends.windows(2) {
        let part: Vec<Rect> = (top.iter())
            .map(|r| [r[0].max(w[0]), r[1], r[2].min(w[1]), r[3]])
            .filter(|r| r[2] - r[0] > 1e-6)
            .collect();
        let nets = islands(&part);
        for k in 0..=nets.iter().copied().max().unwrap_or(0) {
            o.extend(outlines(&part, &nets, k));
        }
    }
    o
}

pub fn from_network(n: &crate::touchstone::Network) -> Result<Vec<(f64, S)>, String> {
    if n.ports != 4 {
        return Err("a file with four ports (.s4p) is needed".into());
    }
    Ok((n.f.iter().zip(&n.s))
        .map(|(f, s)| {
            let at = |i: usize, k: usize| c(s[4 * i + k].re, s[4 * i + k].im);
            (*f, grid(at))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_a_quarter_turn_apart() {
        let m = design(&Ask::new(Kind::Branch)).unwrap();
        let w = m.worst(&m.own());
        assert!(w[0] < -18.0 && w[1] < -18.0 && w[2] < 1.1, "{w:?}");
        assert!(w[3] < 5.0 && w[4] < 0.6, "{w:?}");
        // Nothing comes out of nowhere.
        for (_, s) in m.own() {
            let all: f64 = s.iter().map(|r| size(r[0]).powi(2)).sum();
            assert!(all < 1.0 && all > 0.8, "{all}");
        }
    }

    /// From either of the two inputs.
    #[test]
    fn phases_are_told() {
        for (_, k) in Kind::ALL {
            let a = Ask::new(k);
            let m = design(&a).unwrap();
            for p in m.phases(&m.s((a.lo + a.hi) / 2.0)) {
                assert!(p.abs() < 3.0, "{k:?} {p}");
            }
        }
    }

    #[test]
    fn a_ring_adds_and_subtracts() {
        let m = design(&Ask::new(Kind::Ring)).unwrap();
        let w = m.worst(&m.own());
        assert!(w[0] < -16.0 && w[1] < -18.0 && w[3] < 12.0, "{w:?}");
        // Its middle: nearly nothing amiss.
        let s = m.s(2.5);
        assert!(db(s[3][0]) < -28.0 && db(s[0][0]) < -20.0);
    }

    #[test]
    fn its_copper() {
        for k in [Kind::Branch, Kind::Ring] {
            let m = design(&Ask::new(k)).unwrap();
            let p = m.plan();
            // One piece, holes and all, and no more copper than drawn.
            assert!(islands(&p.top).iter().all(|n| *n == 0));
            let area = |q: &Vec<[f64; 2]>| {
                let n = q.len();
                let two: f64 = (0..n)
                    .map(|i| {
                        let (a, b) = (q[i], q[(i + 1) % n]);
                        a[0] * b[1] - b[0] * a[1]
                    })
                    .sum();
                two / 2.0
            };
            let cut: f64 = pieces(&p.top).iter().map(|q| area(q).abs()).sum();
            let sum: f64 = (p.top.iter()).map(|r| (r[2] - r[0]) * (r[3] - r[1])).sum();
            assert!(cut < sum + 1e-6 && cut > 0.8 * sum, "{cut} {sum}");
            assert_eq!(m.model().lumped.len(), 4);
            assert_eq!(m.to_board().nets.len(), 2);
            // HFSS is given real copper.
            assert!(m.script("h", 0).script.contains("COPPER = 0.035"));
        }
    }

    /// What the corners add is learned and made up for.
    #[test]
    fn corrected_by_a_solve() {
        let m = design(&Ask::new(Kind::Branch)).unwrap();
        // As if every length were a twentieth more.
        let real = |m: &Made| {
            let mut n = m.clone();
            n.len = n.len.map(|v| 1.05 * v);
            let f = m.sweep(40).into_iter();
            f.map(|f| (f, n.s(f))).collect::<Vec<_>>()
        };
        let next = m.corrected(&real(&m), 0.15);
        let (was, is) = (m.poorest(&real(&m)), next.poorest(&real(&next)));
        assert!(is < was - 3.0 && is < -17.0, "{was} {is}");
    }

    #[test]
    fn wide_ones() {
        for k in [Kind::Wide90, Kind::Wide180] {
            let m = design(&Ask::new(k)).unwrap();
            // Loss aside, over an octave.
            let w = m.worst(&m.own());
            assert!(w[0] < -20.0 && w[1] < -20.0, "{k:?} {w:?}");
            assert!(w[2] < 1.0 && w[3] < 7.0 && w[4] < 0.8, "{k:?} {w:?}");
            let p = m.wide.as_ref().unwrap().plan(false);
            // One piece on each layer for each line; with the folded pair
            // the first goes on below.
            let n = if k == Kind::Wide90 { 2 } else { 3 };
            assert_eq!(p.copper.len(), n, "{k:?}");
            assert_eq!(m.model().ports.len(), 4);
            let b = m.to_board();
            assert_eq!(b.nets.len(), 3);
            assert!(b.geometry.vias.len() > 20);
        }
    }

    /// What the coupler's ends add is found from S, and tuned round.
    #[test]
    fn wide_one_corrected() {
        let m = design(&Ask::new(Kind::Wide90)).unwrap();
        let real = |m: &Made| {
            let mut n = m.clone();
            let w = n.wide.as_mut().unwrap();
            w.stray = vec![-0.02, 0.03, 0.0, 0.04, 0.02, 0.06];
            (m.sweep(20).into_iter())
                .map(|f| (f, n.s(f)))
                .collect::<Vec<_>>()
        };
        let next = m.corrected(&real(&m), 0.2);
        let (was, is) = (m.worst(&real(&m)), next.worst(&real(&next)));
        assert!(is[1] < was[1] - 3.0 && is[1] < -26.0, "{was:?} {is:?}");
    }
}
