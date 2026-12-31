//! Printed filters: dimensions from the prototype, tuned on the line
//! network until the response is the ideal one, and their copper.

use crate::filter::{Band, Shape};
use crate::filter_line::{Modes, Net, Node, Strips, Sub};
use crate::filter_rods::Cavity;
use crate::{LayerRef, Length, Point};
use faer::c64;
use std::f64::consts::PI;
use std::sync::Arc;

const C0: f64 = 299_792_458.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Half-wave strips, each beside the next for a quarter wave.
    EdgeCoupled,
    /// The same strips folded into a U, side by side.
    Hairpin,
    /// Quarter-wave strips grounded at alternate ends.
    Interdigital,
    /// Short strips grounded at one end, a capacitor at the other.
    Combline,
    /// Low-pass of narrow and wide pieces in turn.
    Stepped,
    /// Low-pass of narrow lines and open stubs.
    OpenStub,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::EdgeCoupled,
        Kind::Hairpin,
        Kind::Interdigital,
        Kind::Combline,
        Kind::Stepped,
        Kind::OpenStub,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::EdgeCoupled => "Edge-coupled",
            Kind::Hairpin => "Hairpin",
            Kind::Interdigital => "Interdigital",
            Kind::Combline => "Combline",
            Kind::Stepped => "Stepped impedance",
            Kind::OpenStub => "Open stubs",
        }
    }

    pub fn low_pass(self) -> bool {
        matches!(self, Kind::Stepped | Kind::OpenStub)
    }
}

/// What to design. A low-pass has its edge at `band.hi`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    pub kind: Kind,
    pub sub: Sub,
    pub band: Band,
    /// The ports.
    pub z0: f64,
    /// Impedance of the resonators' strips.
    pub zr: f64,
    /// The high and the low impedance of a low-pass.
    pub z_hi: f64,
    pub z_lo: f64,
    /// A combline's strips, degrees long at mid-band.
    pub degrees: f64,
    /// Hole to ground, mm.
    pub via: f64,
    /// Round rods in a metal box in place of strips (interdigital and
    /// combline).
    pub cavity: Option<Cavity>,
}

impl Spec {
    pub fn new(kind: Kind, sub: Sub, band: Band) -> Spec {
        Spec {
            kind,
            sub,
            band,
            z0: 50.0,
            zr: if kind == Kind::Hairpin { 60.0 } else { 50.0 },
            z_hi: 100.0,
            z_lo: 22.0,
            degrees: 50.0,
            via: 0.4,
            cavity: None,
        }
    }

    /// The same filter of rods in a metal box, sized for its band.
    pub fn in_a_box(kind: Kind, band: Band) -> Spec {
        let air = Sub {
            strip: true,
            er: 1.0,
            tand: 0.0,
            h: 1.0,
            t: 0.0,
            rough: 0.0,
            sigma: crate::filter_line::COPPER,
        };
        let c = Cavity::new(band.f0());
        Spec {
            sub: Sub { h: c.b, ..air },
            cavity: Some(c),
            // (Shorter ones need an end gap too fine to hold.)
            degrees: 70.0,
            ..Spec::new(kind, air, band)
        }
    }

    /// The order used: a low-pass between equal ports needs an odd one
    /// where the ripple is equal.
    pub fn order(&self) -> usize {
        let n = self.band.order;
        match self.band.shape {
            Shape::Chebyshev(_) if self.kind.low_pass() => n | 1,
            _ if self.kind.low_pass() => n.max(1),
            _ => n.max(2),
        }
    }

    /// The prototype's S11 and S21 at `f`, as sizes.
    pub fn ideal(&self, f: f64) -> [f64; 2] {
        let w = if self.kind.low_pass() {
            f / self.band.hi
        } else {
            self.band.to_low_pass(f)
        };
        let t = 10f64.powf(-self.band.shape.loss_db(self.order(), w) / 10.0);
        [(1.0 - t).max(0.0).sqrt(), t.sqrt()]
    }
}

/// A rod in its box, mm: its axis along the row, and from where to where it
/// stands. It is grounded at the box's floor (`floor`) or lid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rod {
    pub x: f64,
    pub lo: f64,
    pub hi: f64,
    pub floor: bool,
}

/// A rectangle of copper, mm: low corner, high corner.
pub type Rect = [f64; 4];

/// A designed filter, all in mm.
#[derive(Clone, Debug)]
pub struct Printed {
    pub spec: Spec,
    /// Width of the ports' lines.
    pub wf: f64,
    /// The resonators' width; a low-pass's narrow lines.
    pub w: f64,
    /// A low-pass's wide pieces or stubs.
    pub w_lo: f64,
    /// Between neighbours: resonators, or an edge-coupled filter's
    /// sections (its ends to the ports' lines too).
    pub gaps: Vec<f64>,
    /// Edge-coupled: each section; hairpin and interdigital: each arm;
    /// combline: every strip; low-pass: each piece from port to port.
    pub len: Vec<f64>,
    /// The ports' lines join the end resonators this far from their root
    /// (the bend or the grounded end).
    pub tap: f64,
    /// Between a hairpin's own arms.
    pub fold: f64,
    /// A combline's capacitors, pF.
    pub pf: Vec<f64>,
    /// How far the response is from the ideal one, rms (S as sizes).
    pub miss: f64,
    /// The dials' places where the line network is ideal.
    aim: Vec<f64>,
    /// How far the dials of the network are to stand from the copper's own
    /// to answer as 3D solves showed; empty before the first.
    known: Vec<f64>,
    model: Lines,
    /// How much lower in frequency the copper answers as sheets than it
    /// does with its thickness: 1 where the network has the thickness.
    lift: f64,
    /// Of a network of sheets: the lines with the thickness.
    thick: Option<Lines>,
}

#[derive(Clone, Debug)]
enum Lines {
    Coupled(Arc<Strips>),
    /// Rods, one's impedance, and the wire from a connector to its rod.
    Rods(Cavity, f64, Arc<Modes>),
    /// Narrow and wide, and the wide one's open end.
    Pieces(Arc<Modes>, Arc<Modes>, f64),
}

/// What a 3D solve of some copper gave: S11 and S21 as sizes, at `f` GHz.
#[derive(Clone, Debug)]
pub struct Solve {
    pub of: Printed,
    pub f: Vec<f64>,
    pub s: Vec<[f64; 2]>,
}

/// How a fit judges the network.
#[derive(Clone, Copy)]
struct Fit {
    /// The lines' own loss in.
    loss: bool,
    /// A miss outside the band counts this many times.
    skirt: f64,
}

impl Fit {
    const EVEN: Fit = Fit {
        loss: false,
        skirt: 1.0,
    };
}

impl Lines {
    fn modes(&self, gaps: &[f64]) -> Arc<Modes> {
        match self {
            Lines::Coupled(st) => st.modes(gaps),
            Lines::Rods(c, ..) => c.modes(gaps),
            Lines::Pieces(narrow, ..) => narrow.clone(),
        }
    }

    /// An open end's extra length, mm.
    fn open_end(&self) -> f64 {
        match self {
            Lines::Coupled(st) => st.open_end(),
            Lines::Rods(c, z, _) => c.end_cap(c.gap) * z * C0 * 1e3,
            Lines::Pieces(_, _, end) => *end,
        }
    }

    /// A lone resonator's impedance and effective permittivity.
    fn alone(&self) -> (f64, f64) {
        match self {
            Lines::Coupled(st) => (st.line.z0, st.line.eeff),
            Lines::Rods(_, z, _) => (*z, 1.0),
            Lines::Pieces(..) => (50.0, 1.0),
        }
    }
}

fn db(v: c64) -> f64 {
    20.0 * v.re.hypot(v.im).max(1e-9).log10()
}

pub(crate) fn size(v: c64) -> f64 {
    v.re.hypot(v.im)
}

impl Printed {
    /// Designs a filter. Takes a few seconds: the field solver first works
    /// out how the strips couple.
    pub fn design(spec: Spec) -> Result<Printed, String> {
        let b = spec.band;
        if !(b.hi > 0.0 && spec.sub.h > 0.0 && spec.sub.er >= 1.0 && spec.sub.t >= 0.0) {
            return Err("The band and the board must be positive.".into());
        }
        if !spec.kind.low_pass() && !(b.lo > 0.0 && b.hi > b.lo) {
            return Err("The band's upper edge must lie over its lower one.".into());
        }
        if let Some(c) = &spec.cavity {
            c.check()?;
            if !matches!(spec.kind, Kind::Interdigital | Kind::Combline) {
                return Err("Rods in a box make interdigital and combline filters.".into());
            }
        }
        let wide = "No strip on this board has that impedance.";
        let wf = match &spec.cavity {
            Some(c) => c.wire,
            None => spec.sub.width(spec.z0).ok_or(wide)?,
        };
        let mut p = Printed {
            spec,
            wf,
            w: 0.0,
            w_lo: 0.0,
            gaps: Vec::new(),
            len: Vec::new(),
            tap: 0.0,
            fold: 0.0,
            pf: Vec::new(),
            miss: 0.0,
            aim: Vec::new(),
            known: Vec::new(),
            model: Lines::Pieces(Arc::new(Modes::none()), Arc::new(Modes::none()), 0.0),
            lift: 1.0,
            thick: None,
        };
        if spec.kind.low_pass() {
            p.low_pass()?;
        } else {
            if b.fbw() > 0.5 {
                return Err("Coupled strips cannot give over half an octave: a wider band needs another kind.".into());
            }
            if let Some(c) = spec.cavity {
                p.spec.sub.h = c.b;
                p.w = c.rod;
                p.model = Lines::Rods(c, c.impedance(), c.feed());
            } else {
                p.w = spec.sub.width(spec.zr).ok_or(wide)?;
                let st = Strips::new(spec.sub, p.w).ok_or("The field solver gave no answer.")?;
                p.model = Lines::Coupled(Arc::new(st));
            }
            p.band_pass()?;
        }
        p.tune(40);
        if !p.miss.is_finite() {
            return Err("No dimensions found for this filter.".into());
        }
        Ok(p)
    }

    /// The network of this very copper as sheets without thickness, as the
    /// 3D solver has it. 35 um on a thin laminate raise a filter by 1 %,
    /// which a correction must not take for a fault of the dimensions.
    pub fn as_sheets(&self) -> Printed {
        let mut p = self.clone();
        let mut sub = self.spec.sub;
        sub.t = sub.t.min(0.001);
        let model = match &self.model {
            Lines::Rods(..) => None,
            Lines::Coupled(_) => Strips::new(sub, self.w).map(|s| Lines::Coupled(Arc::new(s))),
            Lines::Pieces(..) => sub.single(self.w).and_then(|(_, narrow)| {
                let (lw, wide) = sub.single(self.w_lo)?;
                Some(Lines::Pieces(
                    narrow,
                    wide,
                    sub.open_end(self.w_lo, lw.eeff),
                ))
            }),
        };
        let Some(model) = model else {
            return p;
        };
        p.thick = Some(std::mem::replace(&mut p.model, model));
        p.lift = match (self.middle(), p.middle()) {
            (Some(a), Some(b)) => a / b,
            _ => 1.0,
        };
        p
    }

    /// The same with its copper's thickness back.
    pub fn as_board(&self) -> Printed {
        let mut p = self.clone();
        if let Some(m) = p.thick.take() {
            p.model = m;
            p.lift = 1.0;
        }
        p
    }

    /// How much higher in frequency the real copper answers than this
    /// network of sheets; 1 for a network with the thickness in it.
    pub fn lift(&self) -> f64 {
        self.lift
    }

    /// The middle of the band 3 dB under its top; a low-pass's edge.
    fn middle(&self) -> Option<f64> {
        let b = self.spec.band;
        let low = self.spec.kind.low_pass();
        let (lo, hi) = if low {
            (0.3 * b.hi, 1.7 * b.hi)
        } else {
            let w = b.hi - b.lo;
            ((b.lo - w).max(0.2 * b.lo), b.hi + w)
        };
        let f: Vec<f64> = (0..=800)
            .map(|i| lo + (hi - lo) * f64::from(i) / 800.0)
            .collect();
        let s: Vec<f64> = self.response(&f).iter().map(|r| r[1]).collect();
        let top = (0..s.len()).max_by(|a, b| s[*a].total_cmp(&s[*b]))?;
        let under = s[top] - 3.0;
        let cross = |a: usize, b: usize| f[a] + (f[b] - f[a]) * (s[a] - under) / (s[a] - s[b]);
        let up = (top + 1..s.len()).find(|i| s[*i] < under)?;
        let high = cross(up - 1, up);
        if low {
            return Some(high);
        }
        let down = (0..top).rev().find(|i| s[*i] < under)?;
        Some((cross(down + 1, down) * high).sqrt())
    }

    /// A quarter wave of the strips at mid-band.
    fn quarter(&self, st: &Lines) -> f64 {
        C0 / (4e9 * self.spec.band.f0() * st.alone().1.sqrt()) * 1e3
    }

    fn band_pass(&mut self) -> Result<(), String> {
        let st = self.model.clone();
        let (b, n) = (self.spec.band, self.spec.order());
        let q = self.quarter(&st);
        let end = st.open_end();
        if let (Kind::EdgeCoupled, Lines::Coupled(st)) = (self.spec.kind, &st) {
            // Matthaei's inverters; a pair of strips stands for each.
            let g = b.shape.g(n);
            let d = b.fbw();
            let j = |i: usize| {
                if i == 0 || i == n {
                    (PI * d / (2.0 * g[i] * g[i + 1])).sqrt()
                } else {
                    PI * d / (2.0 * (g[i] * g[i + 1]).sqrt())
                }
            };
            self.gaps = (0..=n)
                .map(|i| st.gap_for(j(i) / (1.0 + j(i).powi(2))))
                .collect();
            self.len = vec![q - end; n + 1];
            return Ok(());
        }
        // The folded kinds: a pair of resonators, the ports barely joined,
        // tells how gap makes coupling; one end alone how the tap loads it.
        self.fold = (2.0 * self.w).max(3.0 * self.spec.sub.h.min(self.w));
        let want = b.couplings();
        let qe = b.external_q()[0];
        let arm = match self.spec.kind {
            Kind::Hairpin => q - end - self.bend() / 2.0,
            Kind::Combline => q * self.spec.degrees / 90.0,
            _ => q - end,
        };
        if arm < 2.0 * self.w {
            return Err("The strips would be wider than long: choose a thinner board, or a higher strip impedance.".into());
        }
        let mut two = self.clone();
        two.spec.band.order = 2;
        two.len = vec![arm; 2];
        two.tap = arm / 2.0;
        if self.spec.kind == Kind::Combline {
            // Resonance: w C = cot / Z.
            let w0 = 2.0 * PI * b.f0() * 1e9;
            let c = 1.0 / (w0 * st.alone().0 * self.spec.degrees.to_radians().tan());
            two.pf = vec![c * 1e12; 2];
        }
        let h = self.spec.sub.h;
        let gap_for = |k: f64| -> Option<f64> {
            let (mut lo, mut hi) = ((0.02 * h).ln(), (12.0 * h).ln());
            for _ in 0..22 {
                let m = (lo + hi) / 2.0;
                let mut t = two.clone();
                t.gaps = vec![m.exp()];
                if t.split()? > k {
                    lo = m;
                } else {
                    hi = m;
                }
            }
            Some(((lo + hi) / 2.0).exp())
        };
        let mut gaps = vec![0.0; n - 1];
        for i in 0..n - 1 {
            gaps[i] = if i > (n - 2) / 2 {
                gaps[n - 2 - i]
            } else {
                gap_for(want[i]).ok_or("The strips do not resonate near the band.")?
            };
        }
        let mut far = two.clone();
        far.gaps = vec![40.0 * h];
        let (mut lo, mut hi) = (0.01 * arm, 0.99 * arm);
        for _ in 0..22 {
            let m = (lo + hi) / 2.0;
            far.tap = m;
            if far.loaded() > qe {
                lo = m;
            } else {
                hi = m;
            }
        }
        self.gaps = gaps;
        self.tap = (lo + hi) / 2.0;
        self.len = vec![arm; n];
        self.pf = two
            .pf
            .iter()
            .cycle()
            .take(n * two.pf.len().min(1))
            .copied()
            .collect();
        Ok(())
    }

    /// Two resonators' coupling, from the two peaks they ring at.
    fn split(&self) -> Option<f64> {
        let net = self.net()?;
        let f0 = self.spec.band.f0();
        let at = |f: f64| size(net.s(f, 3000.0, false)[1]);
        const N: usize = 1500;
        let f = |i: usize| f0 * (0.55 + 0.9 * i as f64 / N as f64);
        let v: Vec<f64> = (0..=N).map(|i| at(f(i))).collect();
        let mut peaks: Vec<usize> = (1..N)
            .filter(|&i| v[i] > v[i - 1] && v[i] >= v[i + 1])
            .collect();
        peaks.sort_by(|a, b| v[*b].total_cmp(&v[*a]));
        let first = f(*peaks.first()?);
        let Some(second) = peaks.get(1).map(|&i| f(i)) else {
            return Some(0.0);
        };
        let (a, b) = (first.min(second).powi(2), first.max(second).powi(2));
        Some((b - a) / (b + a))
    }

    /// The external Q of the first resonator, from its delay.
    fn loaded(&self) -> f64 {
        let Some(net) = self.net() else {
            return f64::INFINITY;
        };
        let f0 = self.spec.band.f0();
        let phase = |f: f64| {
            let s = net.s(f, self.spec.z0, false)[0];
            s.im.atan2(s.re)
        };
        const N: usize = 1200;
        let step = 0.5 * f0 / N as f64;
        let mut last = phase(0.75 * f0);
        let mut most: f64 = 0.0;
        for i in 1..=N {
            let f = 0.75 * f0 + step * i as f64;
            let now = phase(f);
            let d = (last - now).rem_euclid(2.0 * PI);
            if d < PI {
                // Qe = w0 tau / 4.
                most = most.max(f * d / step / 4.0);
            }
            last = now;
        }
        most
    }

    /// A bend's length along a hairpin's middle, mm (its corners cut it
    /// short).
    fn bend(&self) -> f64 {
        self.fold + 1.1 * self.w
    }

    fn low_pass(&mut self) -> Result<(), String> {
        let (s, n) = (self.spec, self.spec.order());
        let no = "No strip on this board has that impedance.";
        if s.z_lo >= s.z0 || s.z_hi <= s.z0 {
            return Err(
                "The low impedance must lie under the ports', the high one over it.".into(),
            );
        }
        self.w = s.sub.width(s.z_hi).ok_or(no)?;
        self.w_lo = s.sub.width(s.z_lo).ok_or(no)?;
        let (ln, narrow) = s.sub.single(self.w).ok_or(no)?;
        let (lw, wide) = s.sub.single(self.w_lo).ok_or(no)?;
        self.model = Lines::Pieces(narrow, wide, s.sub.open_end(self.w_lo, lw.eeff));
        let g = s.band.shape.g(n);
        let rad = |e: f64| C0 / (2.0 * PI * s.band.hi * 1e9 * e.sqrt()) * 1e3;
        self.len = (1..=n)
            .map(|i| {
                if i % 2 == 1 {
                    // Series inductance: narrow.
                    (g[i] * s.z0 / ln.z0).min(1.4).atan().max(0.05) * rad(ln.eeff)
                } else {
                    (g[i] * lw.z0 / s.z0).atan() * rad(lw.eeff)
                }
            })
            .collect();
        Ok(())
    }

    /// The network of lines this copper makes.
    pub fn net(&self) -> Option<Net> {
        let mut n = Net::default();
        let (p, q) = (n.node(), n.node());
        n.ports = [p, q];
        let st = match &self.model {
            Lines::Pieces(narrow, wide, end) => {
                let mut at = p;
                let last = self.len.len() - 1;
                for (i, &l) in self.len.iter().enumerate() {
                    if i % 2 == 1 && self.spec.kind == Kind::OpenStub {
                        n.stub(wide, l + end, at);
                        continue;
                    }
                    let to = if i == last { q } else { n.node() };
                    n.lines(
                        if i % 2 == 0 { narrow } else { wide },
                        l,
                        vec![at],
                        vec![to],
                    );
                    at = to;
                }
                if at != q {
                    // An even low-pass ends on a stub: joined by nothing.
                    n.ports[1] = at;
                    n.cap(q, 1e-15, 1e9);
                }
                return Some(n);
            }
            other => other,
        };
        let one = st.modes(&[]);
        let end = st.open_end();
        if self.spec.kind == Kind::EdgeCoupled {
            let mut at = p;
            for (i, (&l, &s)) in self.len.iter().zip(&self.gaps).enumerate() {
                let to = if i + 1 == self.len.len() { q } else { n.node() };
                let (oa, ob) = (n.node(), n.node());
                n.lines(&st.modes(&[s]), l, vec![at, ob], vec![oa, to]);
                n.stub(&one, end, oa);
                n.stub(&one, end, ob);
                at = to;
            }
            return Some(n);
        }
        // Side by side: every strip over the same height, the difference
        // of its own length past the top.
        let res = self.len.len();
        let hair = self.spec.kind == Kind::Hairpin;
        let arms = if hair { 2 } else { 1 };
        let up = |r: usize| self.spec.kind == Kind::Combline || r.is_multiple_of(2);
        let mut gaps = Vec::new();
        for r in 0..res {
            if hair {
                gaps.push(self.fold);
            }
            if r + 1 < res {
                gaps.push(self.gaps[r]);
            }
        }
        let modes = st.modes(&gaps);
        let count = res * arms;
        let high = self.len.iter().sum::<f64>() / res as f64;
        let longest = self.len.iter().copied().fold(0.0, f64::max);
        let place = |r: usize| if up(r) { self.tap } else { high - self.tap };
        let mut cuts = vec![0.0, place(0), place(res - 1), high];
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        let grid: Vec<Vec<Node>> = (cuts.iter())
            .map(|_| (0..count).map(|_| n.node()).collect())
            .collect();
        for (k, v) in cuts.windows(2).enumerate() {
            n.lines(&modes, v[1] - v[0], grid[k].clone(), grid[k + 1].clone());
        }
        let row = |y: f64| {
            (cuts.iter())
                .position(|c| (c - y).abs() < 1e-5)
                .unwrap_or(0)
        };
        let via = match self.spec.cavity {
            Some(_) => 1e-13,
            None => self.spec.sub.via(self.spec.via),
        };
        let top = cuts.len() - 1;
        let cap_q = if self.spec.cavity.is_some() {
            3000.0
        } else {
            300.0
        };
        for r in 0..res {
            let (root, tip) = if up(r) { (0, top) } else { (top, 0) };
            for a in 0..arms {
                let i = r * arms + a;
                match self.pf.get(r) {
                    Some(c) => n.cap(grid[tip][i], c * 1e-12, cap_q),
                    None => {
                        // A rod shorter than the longest stands further off
                        // the wall it faces.
                        let end = match &self.model {
                            Lines::Rods(c, z, _) => {
                                c.end_cap(c.gap + longest - self.len[r]) * z * C0 * 1e3
                            }
                            _ => end,
                        };
                        n.stub(&one, end + self.len[r] - high, grid[tip][i]);
                    }
                }
                if !hair {
                    n.ind(grid[root][i], via);
                }
            }
            if hair {
                let (a, b) = (grid[root][r * 2], grid[root][r * 2 + 1]);
                n.lines(&one, self.bend(), vec![a], vec![b]);
            }
        }
        let taps = [grid[row(place(0))][0], grid[row(place(res - 1))][count - 1]];
        if let Lines::Rods(c, _, wire) = &self.model {
            let l = c.wall - c.rod / 2.0;
            n.lines(wire, l, vec![p], vec![taps[0]]);
            n.lines(wire, l, vec![q], vec![taps[1]]);
            return Some(n);
        }
        // The ports' own two nodes give way to the taps.
        n.cap(p, 1e-15, 1e9);
        n.cap(q, 1e-15, 1e9);
        n.ports = taps;
        Some(n)
    }

    /// The copper, both ports' lines running to the board's edges, and the
    /// holes to ground (x, y, diameter).
    pub fn copper(&self) -> (Vec<Rect>, Vec<[f64; 3]>) {
        let (w, wf, h) = (self.w, self.wf, self.spec.sub.h);
        let feed = (2.0 * wf).max(4.0 * h);
        let mut out: Vec<Rect> = Vec::new();
        let mut holes = Vec::new();
        match self.spec.kind {
            Kind::Stepped | Kind::OpenStub => {
                let mut x = 0.0;
                let step = self.spec.kind == Kind::Stepped;
                for (i, &l) in self.len.iter().enumerate() {
                    let v = if i % 2 == 1 { self.w_lo } else { w } / 2.0;
                    if step || i % 2 == 0 {
                        out.push([x, -v, x + l, v]);
                        x += l;
                    } else {
                        // Its length is from the edge of the line.
                        out.push([x - v, -w / 2.0, x + v, w / 2.0 + l]);
                    }
                }
                out.push([-feed, -wf / 2.0, 0.0, wf / 2.0]);
                out.push([x, -wf / 2.0, x + feed, wf / 2.0]);
            }
            Kind::EdgeCoupled => {
                let mut x = 0.0;
                let mut y = 0.0;
                let n = self.gaps.len();
                let mut from = -feed;
                for i in 0..n {
                    x += self.len[i];
                    let v = w / 2.0;
                    out.push([from, y - v, x, y + v]);
                    from = x - self.len[i];
                    y += w + self.gaps[i];
                }
                out.push([from, y - w / 2.0, x + feed, y + w / 2.0]);
            }
            _ => {
                let hair = self.spec.kind == Kind::Hairpin;
                let res = self.len.len();
                let high = self.len.iter().sum::<f64>() / res as f64;
                let mut x = 0.0;
                let mut ends = [0.0; 2];
                for r in 0..res {
                    let up = self.spec.kind == Kind::Combline || r.is_multiple_of(2);
                    let l = self.len[r];
                    let y = if up { [0.0, l] } else { [high - l, high] };
                    let wide = if hair { 2.0 * w + self.fold } else { w };
                    out.push([x, y[0], x + w, y[1]]);
                    if hair {
                        out.push([x + w + self.fold, y[0], x + wide, y[1]]);
                        let b = if up { [-w, 0.0] } else { [high, high + w] };
                        out.push([x, b[0], x + wide, b[1]]);
                    } else {
                        let d = self.spec.via;
                        let pad = (d + 0.3).max(w) / 2.0;
                        let at = if up { 0.0 } else { high };
                        out.push([x + w / 2.0 - pad, at - pad, x + w / 2.0 + pad, at + pad]);
                        holes.push([x + w / 2.0, at, d]);
                    }
                    let tap = if up { self.tap } else { high - self.tap };
                    if r == 0 {
                        ends[0] = tap;
                    }
                    ends[1] = tap;
                    x += wide + self.gaps.get(r).copied().unwrap_or(0.0);
                }
                let v = wf / 2.0;
                out.push([-feed, ends[0] - v, 0.0, ends[0] + v]);
                out.push([x, ends[1] - v, x + feed, ends[1] + v]);
            }
        }
        (out, holes)
    }

    /// The board the copper needs: its ports' lines end at the left and
    /// the right edge.
    pub fn board(&self) -> Rect {
        let (c, _) = self.copper();
        let far = |k: usize, max: bool| {
            let v = c.iter().map(|r| r[k]);
            if max {
                v.fold(f64::MIN, f64::max)
            } else {
                v.fold(f64::MAX, f64::min)
            }
        };
        let m = 5.0 * self.spec.sub.h;
        [
            far(0, false),
            far(1, false) - m,
            far(2, true),
            far(3, true) + m,
        ]
    }

    /// The copper in the 3D field solver, a lumped port at either edge.
    pub fn model(&self) -> Result<crate::fem3d::Model, String> {
        if let Some(c) = &self.spec.cavity {
            return Ok(self.rods_model(c));
        }
        use crate::fem3d::{Copper, Fill, Lumped, Model, Sheet, Solid, Wall};
        const MM: f64 = 1e-3;
        if !self.pf.is_empty() {
            return Err("The 3D solve has no capacitors yet: a combline is checked on its line network only.".into());
        }
        let s = self.spec.sub;
        let (c, holes) = self.copper();
        let b = self.board();
        let z = if s.strip { s.h / 2.0 } else { s.h };
        let top = if s.strip { s.h } else { s.h * 9.0 };
        let sheet = |r: &Rect, z: f64, net: u32| -> Sheet {
            crate::antenna::sheet(
                z,
                &[[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]],
                net,
            )
        };
        let mut sheets = vec![sheet(&b, 0.0, 0)];
        // Each piece of copper that hangs together is a net of its own, a
        // grounded one with its holes too (as a PIFA with its pin): two of
        // one number would be joined where they come near.
        let net = Self::islands(&c);
        let mut solids: Vec<Solid> = vec![crate::antenna::dbox(
            [b[0], b[1], 0.0],
            [b[2], b[3], s.h],
            s.er,
            s.tand,
        )];
        for q in &holes {
            let on = (c.iter().zip(&net))
                .find(|(r, _)| touch(r, &[q[0], q[1], q[0], q[1]]))
                .map_or(0, |n| *n.1);
            // A square post of the round one's inductance: its flat faces
            // are the mesh's own, where a thin rod falls between the cells
            // (an interdigital filter's strips were then not grounded).
            let (a, up) = (0.425 * q[2], if s.strip { s.h } else { z });
            let mut r = crate::antenna::dbox(
                [q[0] - a, q[1] - a, 0.0],
                [q[0] + a, q[1] + a, up],
                1.0,
                0.0,
            );
            r.fill = Fill::Pec { net: on };
            solids.push(r);
        }
        sheets.extend(c.iter().zip(&net).map(|(r, n)| sheet(r, z, *n)));
        let v = self.wf / 2.0;
        let mid = |x: f64| {
            (c.iter())
                .find(|r| (r[0] - x).abs() < 1e-9 || (r[2] - x).abs() < 1e-9)
                .map_or(0.0, |r| (r[1] + r[3]) / 2.0)
        };
        let port = |name: &str, x: f64| Lumped {
            film: false,
            name: name.into(),
            axis: 0,
            z: x * MM,
            lo: [(mid(x) - v) * MM, 0.0],
            hi: [(mid(x) + v) * MM, z * MM],
            dir: 1,
            r: self.spec.z0,
        };
        let (side, lid) = if s.strip {
            (Wall::Magnetic, Wall::Pec)
        } else {
            (Wall::Radiation, Wall::Radiation)
        };
        let (end, air) = (side, 4.0 * s.h);
        Ok(Model {
            spec_ghz: None,
            // Air past the ports: one on the box's own face carries nothing.
            lo: [(b[0] - air) * MM, b[1] * MM, 0.0],
            hi: [(b[2] + air) * MM, b[3] * MM, top * MM],
            walls: [end, end, side, side, Wall::Pec, lid],
            er: 1.0,
            solids,
            sheets,
            ports: Vec::new(),
            copper: Some(Copper {
                rough_um: self.spec.sub.rough,
                sigma: s.sigma,
                walls: [false, false, false, false, true, s.strip],
            }),
            lumped: vec![port("P1", b[0]), port("P2", b[2])],
        })
    }

    /// The box's inside, mm (along the row, between the broad walls, along
    /// the rods), and the rods.
    pub fn rods(&self) -> Option<([f64; 3], Vec<Rod>)> {
        let c = self.spec.cavity?;
        let long = self.len.iter().copied().fold(0.0, f64::max);
        let gap = |i: usize| match self.pf.get(i) {
            Some(p) => c.end_gap(p * 1e-12),
            None => c.gap + long - self.len[i],
        };
        let comb = !self.pf.is_empty();
        let most = (0..self.len.len()).map(gap).fold(0.0, f64::max);
        let high = if comb { long + most } else { long + c.gap };
        let mut x = c.wall;
        let mut v = Vec::new();
        for i in 0..self.len.len() {
            let l = high - gap(i);
            let floor = comb || i % 2 == 0;
            let (lo, hi) = if floor { (0.0, l) } else { (high - l, high) };
            v.push(Rod { x, lo, hi, floor });
            x += c.rod + self.gaps.get(i).copied().unwrap_or(0.0);
        }
        let wide = v[v.len() - 1].x + c.wall;
        Some(([wide, c.b, high], v))
    }

    fn rods_model(&self, c: &Cavity) -> crate::fem3d::Model {
        use crate::fem3d::{Copper, Fill, Lumped, Model, Shape as Body, Solid, Wall};
        const MM: f64 = 1e-3;
        let (size, rods) = self.rods().unwrap_or_default();
        let mut solids: Vec<Solid> = (rods.iter().zip(1..))
            .map(|(&Rod { x, lo, hi, .. }, net)| Solid {
                shape: Body::Cyl {
                    axis: 2,
                    c: [x * MM, c.b / 2.0 * MM],
                    r: c.rod / 2.0 * MM,
                    lo: lo * MM,
                    hi: hi * MM,
                },
                fill: Fill::Pec { net },
            })
            .collect();
        // Each connector: a square wire from its rod to just short of the
        // side wall, the port across what is left.
        let last = rods.len() - 1;
        let a = 0.425 * c.wire;
        let short = (0.2 * (c.wall - c.rod / 2.0)).min(c.wire);
        let mut lumped = Vec::new();
        for (name, i) in [("P1", 0), ("P2", last)] {
            let Rod { x, floor, .. } = rods[i];
            let z = if floor { self.tap } else { size[2] - self.tap };
            let (wire, gap) = if i == 0 {
                ([short, x], [0.0, short])
            } else {
                ([x, size[0] - short], [size[0] - short, size[0]])
            };
            let y = c.b / 2.0;
            let mut w =
                crate::antenna::dbox([wire[0], y - a, z - a], [wire[1], y + a, z + a], 1.0, 0.0);
            w.fill = Fill::Pec { net: i as u32 + 1 };
            solids.push(w);
            lumped.push(Lumped {
                film: false,
                name: name.into(),
                axis: 1,
                z: y * MM,
                lo: [gap[0] * MM, (z - a) * MM],
                hi: [gap[1] * MM, (z + a) * MM],
                dir: 0,
                r: self.spec.z0,
            });
        }
        Model {
            spec_ghz: None,
            lo: [0.0; 3],
            hi: size.map(|v| v * MM),
            walls: [Wall::Pec; 6],
            er: 1.0,
            solids,
            sheets: Vec::new(),
            ports: Vec::new(),
            copper: Some(Copper {
                rough_um: c.rough,
                sigma: crate::filter_line::COPPER,
                walls: [true; 6],
            }),
            lumped,
        }
    }

    /// Pieces of copper that hang together, by number from 1.
    fn islands(c: &[Rect]) -> Vec<u32> {
        let mut net: Vec<u32> = (1..=c.len() as u32).collect();
        for _ in 0..c.len() {
            for i in 0..c.len() {
                for j in 0..i {
                    if touch(&c[i], &c[j]) {
                        let low = net[i].min(net[j]);
                        (net[i], net[j]) = (low, low);
                    }
                }
            }
        }
        net
    }

    /// The copper as pads and vias, for putting on a board's layer
    /// `layer` with its ground on `ground` (two stripline grounds: the
    /// first and the last layer).
    pub fn clip(&self, layer: u8, ground: [u8; 2]) -> crate::select::Clip {
        let mm = Length::from_mm;
        let at = |x: f64, y: f64| Point { x: mm(x), y: mm(y) };
        let (c, holes) = self.copper();
        let b = self.board();
        crate::select::Clip {
            pads: (c.iter())
                .map(|r| crate::Pad {
                    layer: LayerRef::Copper(layer),
                    net: None,
                    component: None,
                    name: String::new(),
                    at: at((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0),
                    size_x: mm(r[2] - r[0]),
                    size_y: mm(r[3] - r[1]),
                    hole: Length(0),
                    shape: crate::PadShape::Rect,
                    rotation_deg: 0.0,
                    outline: vec![],
                    stack: vec![],
                    fab: Default::default(),
                })
                .collect(),
            vias: self.vias(&holes, ground, None),
            origin: [(b[0] + b[2]) / 2.0 / 0.0254, (b[1] + b[3]) / 2.0 / 0.0254],
            ..Default::default()
        }
    }

    fn vias(&self, holes: &[[f64; 3]], [from, to]: [u8; 2], net: Option<u32>) -> Vec<crate::Via> {
        let mm = Length::from_mm;
        (holes.iter())
            .map(|q| crate::Via {
                net,
                from_layer: from,
                to_layer: to,
                at: Point {
                    x: mm(q[0]),
                    y: mm(q[1]),
                },
                diameter: mm((2.0 * q[2]).min(self.w.max(q[2] + 0.25))),
                hole: mm(q[2]),
                rings: vec![],
                fab: Default::default(),
            })
            .collect()
    }

    /// A board of its own: the filter over its ground, or between two.
    pub fn to_board(&self) -> Result<crate::Board, String> {
        use crate::{Board, LayerKind, Net as BoardNet, Polygon, StackLayer};
        use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
        use i_overlay::float::single::SingleFloatOverlay;
        if self.spec.cavity.is_some() {
            return Err("Rods in a box are no board.".into());
        }
        let mm = Length::from_mm;
        let pt = |x: f64, y: f64| Point { x: mm(x), y: mm(y) };
        let quad = |r: Rect| {
            vec![
                pt(r[0], r[1]),
                pt(r[2], r[1]),
                pt(r[2], r[3]),
                pt(r[0], r[3]),
            ]
        };
        let s = self.spec.sub;
        let layer = |name: &str, kind, t: f64| StackLayer {
            name: name.into(),
            altium_id: None,
            kind,
            thickness: mm(t),
            dielectric_constant: (kind == LayerKind::Dielectric).then_some(s.er),
            loss_tangent: (kind == LayerKind::Dielectric).then_some(s.tand),
            roughness_um: (kind == LayerKind::Copper && s.rough > 0.0).then_some(s.rough),
            material: None,
            spec_ghz: None,
            etch_factor: None,
        };
        let cu = |name: &str| layer(name, LayerKind::Copper, s.t.max(0.009));
        let (stack, on, grounds, last): (Vec<_>, u8, Vec<u8>, u8) = if s.strip {
            let core = |n: &str| layer(n, LayerKind::Dielectric, (s.h - s.t) / 2.0);
            (
                vec![
                    cu("Ground top"),
                    core("Core 1"),
                    cu("Filter"),
                    core("Core 2"),
                    cu("Ground bottom"),
                ],
                1,
                vec![0, 2],
                2,
            )
        } else {
            let core = layer("Core", LayerKind::Dielectric, s.h);
            (vec![cu("Filter"), core, cu("Ground")], 0, vec![1], 1)
        };
        let (c, holes) = self.copper();
        let frame = self.board();
        let island = Self::islands(&c);
        let hung = |k: u32| {
            (c.iter().zip(&island)).any(|(r, n)| {
                *n == k && (holes.iter()).any(|q| touch(r, &[q[0], q[1], q[0], q[1]]))
            })
        };
        let mut b = Board::default();
        b.stackup.layers = stack;
        b.geometry.outline = quad(frame);
        b.nets.push(BoardNet {
            name: "GND".into(),
            ..Default::default()
        });
        let copper = |layer: u8, net: u32, outline, holes| Polygon {
            layer: LayerRef::Copper(layer),
            net: Some(net),
            outline,
            holes,
            pour: None,
            component: None,
            teardrop: false,
        };
        let mut seen: Vec<u32> = island.clone();
        seen.sort_unstable();
        seen.dedup();
        for k in seen {
            let own: Vec<&Rect> = (c.iter().zip(&island))
                .filter(|(_, n)| **n == k)
                .map(|(r, _)| r)
                .collect();
            let net = if hung(k) {
                0
            } else {
                let name = if own.iter().any(|r| r[0] <= frame[0] + 1e-6) {
                    "IN".to_string()
                } else if own.iter().any(|r| r[2] >= frame[2] - 1e-6) {
                    "OUT".to_string()
                } else {
                    format!("RES{}", b.nets.len())
                };
                b.nets.push(BoardNet {
                    name,
                    ..Default::default()
                });
                b.nets.len() as u32 - 1
            };
            let parts: Vec<Vec<[f64; 2]>> = (own.iter())
                .map(|r| vec![[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]])
                .collect();
            let none: Vec<Vec<[f64; 2]>> = Vec::new();
            for shape in parts.overlay(&none, OverlayRule::Union, FillRule::NonZero) {
                let mut rings = shape
                    .iter()
                    .map(|r| r.iter().map(|p| pt(p[0], p[1])).collect::<Vec<_>>());
                let outline = rings.next().unwrap_or_default();
                let inner = rings.collect();
                (b.geometry.polygons).push(copper(on, net, outline, inner));
            }
        }
        for g in grounds {
            (b.geometry.polygons).push(copper(g, 0, quad(frame), vec![]));
        }
        b.geometry.vias = self.vias(&holes, [0, last], Some(0));
        crate::connectivity::analyse(&mut b);
        b.rules = crate::rules::filled(&b);
        Ok(b)
    }

    /// S11 and S21 in dB at each frequency (GHz), losses in.
    pub fn response(&self, f: &[f64]) -> Vec<[f64; 2]> {
        let Some(net) = self.net_known() else {
            return Vec::new();
        };
        (f.iter())
            .map(|&f| net.s(f, self.spec.z0, true).map(db))
            .collect()
    }

    /// The network with what 3D solves taught of it.
    pub fn net_known(&self) -> Option<Net> {
        if self.known.is_empty() {
            return self.net();
        }
        let x: Vec<f64> = (self.dials().iter().zip(&self.known))
            .map(|(a, b)| a + b)
            .collect();
        self.turned(&x).net()
    }

    /// The dimensions the tuner turns, the filter being the same from
    /// either end: gaps, lengths (or capacitors) and the tap, by their log.
    fn dials(&self) -> Vec<f64> {
        let half = |v: &[f64]| -> Vec<f64> { v[..v.len().div_ceil(2)].to_vec() };
        let mut x = half(&self.gaps);
        x.extend(half(if self.pf.is_empty() {
            &self.len
        } else {
            &self.pf
        }));
        if self.tap > 0.0 {
            x.push(self.tap);
        }
        x.iter().map(|v| v.max(1e-6).ln()).collect()
    }

    /// This filter with other sizes, as an earlier round's copper has them:
    /// every gap, length (or capacitor) and the tap, as listed.
    pub fn built(&self, sizes: &[f64]) -> Option<Printed> {
        let mut p = self.clone();
        let mut left = sizes.iter();
        let len = if p.pf.is_empty() {
            &mut p.len
        } else {
            &mut p.pf
        };
        let tap = (p.tap > 0.0).then_some(&mut p.tap);
        for l in p.gaps.iter_mut().chain(len).chain(tap) {
            *l = *left.next().filter(|l| **l > 0.0)?;
        }
        left.next().is_none().then_some(p)
    }

    fn turned(&self, x: &[f64]) -> Printed {
        let mut p = self.clone();
        let mut it = x.iter().map(|v| v.exp());
        let mut fill = |v: &mut Vec<f64>| {
            let n = v.len();
            for i in 0..n.div_ceil(2) {
                let d = it.next().unwrap_or(v[i]);
                v[i] = d;
                v[n - 1 - i] = d;
            }
        };
        fill(&mut p.gaps);
        if p.pf.is_empty() {
            fill(&mut p.len);
        } else {
            fill(&mut p.pf);
        }
        if p.tap > 0.0 {
            let low = p.len.iter().copied().fold(f64::MAX, f64::min);
            p.tap = it.next().unwrap_or(p.tap).min(0.98 * low);
        }
        p
    }

    /// What a board house may refuse: gaps and strips under `min` mm.
    pub fn warnings(&self, min: f64) -> Vec<String> {
        let mut v = Vec::new();
        let g = self.gaps.iter().copied().fold(f64::MAX, f64::min);
        if g < min {
            let other = if self.spec.kind == Kind::EdgeCoupled {
                " A hairpin or an interdigital filter, fed by taps, has no such gap at its ends."
            } else {
                " A narrower band, a higher order or a thicker board opens it."
            };
            v.push(format!("A gap of {g:.3} mm is under {min} mm.{other}"));
        }
        let w = if self.spec.kind.low_pass() {
            self.w.min(self.w_lo)
        } else {
            self.w
        };
        if w < min {
            v.push(format!("A strip of {w:.3} mm is under {min} mm."));
        }
        if self.miss > 0.05 {
            v.push(format!(
                "The best dimensions still miss the ideal response (by {:.2} on average).",
                self.miss
            ));
        }
        v
    }

    /// Frequencies to judge the filter at: over the band and its skirts.
    fn grid(&self) -> Vec<f64> {
        let b = self.spec.band;
        if self.spec.kind.low_pass() {
            return (1..=48)
                .map(|i| b.hi * 1.35 * f64::from(i) / 48.0)
                .collect();
        }
        // Evenly on the prototype's scale, to 1.8 times the band.
        let (f0, w) = (b.f0(), b.fbw());
        (-30..=30)
            .map(|i| {
                let u = 1.8 * f64::from(i) / 30.0 * w / 2.0;
                f0 * (u + (u * u + 1.0).sqrt())
            })
            .collect()
    }

    /// Places to start a fit from, the best first. The couplings are nearly
    /// right, but each resonator may be off tune by what stands beside it:
    /// too far for a tuner that follows slopes. So look round, the end ones
    /// and the inner ones each by itself.
    fn around(&self, f: &[f64], want: &[[f64; 2]], how: Fit) -> Vec<(f64, Vec<f64>)> {
        let b = self.spec.band;
        let here = self.dials();
        let own = self.tuning();
        let mut starts = Vec::new();
        for (p, q) in (-6..=6).flat_map(|p| (-6..=6).map(move |q| (p, q))) {
            let mut x = here.clone();
            for k in own.clone() {
                let steps = if k == own.start { p } else { q };
                x[k] += 0.5 * f64::from(steps) * b.fbw();
            }
            let c = cost(&self.turned(&x).off(f, want, how));
            starts.push((c, x));
            if own.is_empty() {
                break;
            }
        }
        starts.sort_by(|a, b| a.0.total_cmp(&b.0));
        starts
    }

    fn tune(&mut self, rounds: usize) {
        let f = self.grid();
        let want: Vec<[f64; 2]> = f.iter().map(|&f| self.spec.ideal(f)).collect();
        let starts = self.around(&f, &want, Fit::EVEN);
        let mut best: Option<Printed> = None;
        for (_, x) in starts.iter().take(6) {
            // Even over all, then the passband first: a zero of a hairpin's
            // own beside the band must not be paid for in the band, but
            // straight to that stops at a match with one dip too few.
            let mut p = self.turned(x);
            p.fit(&f, &want, Fit::EVEN, rounds);
            p.fit(
                &f,
                &want,
                Fit {
                    skirt: 0.2,
                    ..Fit::EVEN
                },
                rounds,
            );
            if best.as_ref().is_none_or(|b| p.miss < b.miss) {
                best = Some(p);
            }
            if best.as_ref().is_some_and(|b| b.miss < 0.01) {
                break;
            }
        }
        *self = best.unwrap_or_else(|| self.clone());
        self.aim = self.dials();
    }

    /// The next copper to try after 3D solves of earlier ones (this one's
    /// own the last). The line network is fitted to the solves; how far its
    /// dimensions had to move for that is what the copper is off by (space
    /// mapping). One solve is often explained as well by one resonator
    /// being high as by the others being low, so all of them must agree on
    /// one offset, and the smallest that does is taken.
    pub fn corrected(&self, runs: &[Solve]) -> Printed {
        let how = Fit {
            loss: true,
            ..Fit::EVEN
        };
        let all = |d: &[f64]| -> Vec<f64> {
            (runs.iter())
                .flat_map(|r| {
                    let x: Vec<f64> = r.of.dials().iter().zip(d).map(|(a, b)| a + b).collect();
                    r.of.turned(&x).off(&r.f, &r.s, how)
                })
                .collect()
        };
        let m = self.dials().len();
        let own = self.tuning();
        let w = self.spec.band.fbw();
        let mut starts = Vec::new();
        for (p, q) in (-6..=6).flat_map(|p| (-6..=6).map(move |q| (p, q))) {
            let mut d = vec![0.0; m];
            for k in own.clone() {
                let steps = if k == own.start { p } else { q };
                d[k] = 0.25 * f64::from(steps) * w;
            }
            starts.push((cost(&all(&d)), d));
            if own.is_empty() {
                break;
            }
        }
        starts.sort_by(|a, b| a.0.total_cmp(&b.0));
        starts.truncate(8);
        starts.push((0.0, vec![0.0; m]));
        let ends: Vec<(f64, Vec<f64>)> = (starts.iter())
            .map(|(_, d)| {
                let (d, r) = descend(d.clone(), all, |k| self.stride(k), 40);
                ((cost(&r) / r.len() as f64).sqrt(), d)
            })
            .collect();
        let low = ends.iter().map(|e| e.0).fold(f64::MAX, f64::min);
        let far = |d: &[f64]| own.clone().map(|k| d[k] * d[k]).sum::<f64>();
        let Some((miss, d)) = (ends.iter())
            .filter(|e| e.0 < 1.5 * low + 0.002)
            .min_by(|a, b| far(&a.1).total_cmp(&far(&b.1)))
        else {
            return self.clone();
        };
        let x: Vec<f64> = (self.aim.iter().zip(d))
            .map(|(aim, d)| aim - d.clamp(-0.4, 0.4))
            .collect();
        let mut p = self.turned(&x);
        p.miss = *miss;
        p.known = d.clone();
        p
    }

    /// The most a dial turns in one step. What tunes a resonator moves by
    /// no more than a bandwidth at once: one that leaves the band is lost,
    /// and the rest settle as a filter of a lower order.
    fn stride(&self, k: usize) -> f64 {
        if self.tuning().contains(&k) {
            self.spec.band.fbw().min(0.3)
        } else {
            0.3
        }
    }

    /// Which dials tune resonators.
    fn tuning(&self) -> std::ops::Range<usize> {
        if self.spec.kind.low_pass() {
            return 0..0;
        }
        let g = self.gaps.len().div_ceil(2);
        g..g + self.len.len().div_ceil(2)
    }

    /// How far the network's S11 and S21 are from `want` at each `f`.
    fn off(&self, f: &[f64], want: &[[f64; 2]], how: Fit) -> Vec<f64> {
        let Some(net) = self.net() else {
            return vec![1e3; 2 * f.len()];
        };
        let b = self.spec.band;
        let low = self.spec.kind.low_pass();
        (f.iter().zip(want))
            .flat_map(|(&f, w)| {
                let s = net.s(f, self.spec.z0, how.loss);
                let inside = f <= b.hi && (low || f >= b.lo);
                let k = if inside { 1.0 } else { how.skirt };
                [k * (size(s[0]) - w[0]), k * (size(s[1]) - w[1])]
            })
            .collect()
    }

    /// Turns the dials until the network's S11 and S21 are `want` at `f`.
    fn fit(&mut self, f: &[f64], want: &[[f64; 2]], how: Fit, rounds: usize) {
        let off = |x: &[f64]| self.turned(x).off(f, want, how);
        let (x, r) = descend(self.dials(), off, |k| self.stride(k), rounds);
        *self = self.turned(&x);
        self.miss = (cost(&r) / r.len() as f64).sqrt();
    }
}

/// Levenberg and Marquardt: from `x`, towards the least square sum of what
/// `off` gives, no dial moving more than its `stride` at once.
pub(crate) fn descend(
    mut x: Vec<f64>,
    off: impl Fn(&[f64]) -> Vec<f64>,
    stride: impl Fn(usize) -> f64,
    rounds: usize,
) -> (Vec<f64>, Vec<f64>) {
    let m = x.len();
    let mut r = off(&x);
    let mut lam = 1e-2;
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    for _ in 0..rounds {
        let cols: Vec<Vec<f64>> = (0..m)
            .map(|k| {
                let mut y = x.clone();
                y[k] += 1e-5;
                (off(&y).iter().zip(&r))
                    .map(|(a, b)| (a - b) / 1e-5)
                    .collect()
            })
            .collect();
        let before = cost(&r);
        let mut moved = false;
        for _ in 0..12 {
            let mut a: Vec<f64> = (0..m * m)
                .map(|q| dot(&cols[q / m], &cols[q % m]))
                .collect();
            for k in 0..m {
                a[k * m + k] *= 1.0 + lam;
                a[k * m + k] += 1e-12;
            }
            let mut d: Vec<f64> = cols.iter().map(|c| -dot(c, &r)).collect();
            small_solve(m, &mut a, &mut d);
            let y: Vec<f64> = (x.iter().zip(&d).enumerate())
                .map(|(k, (x, d))| x + d.clamp(-stride(k), stride(k)))
                .collect();
            let new = off(&y);
            if cost(&new) < before {
                (x, r) = (y, new);
                lam = (lam / 5.0).max(1e-9);
                moved = true;
                break;
            }
            lam *= 4.0;
        }
        if !moved || before - cost(&r) < 1e-9 * before {
            break;
        }
    }
    (x, r)
}

/// Do two rectangles meet?
fn touch(a: &Rect, b: &Rect) -> bool {
    let e = 1e-7;
    a[0] <= b[2] + e && b[0] <= a[2] + e && a[1] <= b[3] + e && b[1] <= a[3] + e
}

pub(crate) fn cost(r: &[f64]) -> f64 {
    r.iter().map(|v| v * v).sum()
}

fn small_solve(n: usize, a: &mut [f64], b: &mut [f64]) {
    for k in 0..n {
        for i in k + 1..n {
            let m = a[i * n + k] / a[k * n + k];
            for j in k..n {
                a[i * n + j] -= m * a[k * n + j];
            }
            b[i] -= m * b[k];
        }
    }
    for k in (0..n).rev() {
        let s: f64 = (k + 1..n).map(|j| a[k * n + j] * b[j]).sum();
        b[k] = (b[k] - s) / a[k * n + k];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter_line::tests::RO;

    /// A solve that differs from the network by an offset: the corrected
    /// filter answers as designed, by the network with that offset known.
    #[test]
    fn a_corrected_filter_knows_its_response() {
        let band = Band {
            shape: Shape::Chebyshev(0.1),
            order: 3,
            lo: 3.8,
            hi: 4.2,
        };
        let p = Printed::design(Spec::new(Kind::Interdigital, RO, band)).unwrap();
        let f: Vec<f64> = (0..41).map(|i| 3.5 + 0.025 * f64::from(i)).collect();
        // The "field solver" is the network with every strip longer.
        let real = |q: &Printed| {
            let mut x = q.dials();
            for k in q.tuning() {
                x[k] += 0.02;
            }
            q.turned(&x).response(&f)
        };
        let s = (real(&p).iter())
            .map(|r| r.map(|d| 10f64.powf(d / 20.0)))
            .collect();
        let next = p.corrected(&[Solve {
            of: p.clone(),
            f: f.clone(),
            s,
        }]);
        assert!((next.len[0] / p.len[0] - (-0.02f64).exp()).abs() < 2e-3);
        for (a, b) in next.response(&f).iter().zip(p.response(&f)) {
            assert!((a[1] - b[1]).abs() < 0.3, "{a:?} {b:?}");
        }
    }

    /// The board it is saved as is whole: every resonator grounded by its
    /// holes, nothing shorted, nothing open; and the clip has the same copper.
    #[test]
    fn the_board_is_whole() {
        let band = Band {
            shape: Shape::Chebyshev(0.1),
            order: 3,
            lo: 3.8,
            hi: 4.2,
        };
        for strip in [false, true] {
            let mut sub = RO;
            if strip {
                (sub.strip, sub.h) = (true, 1.016);
            }
            for kind in [Kind::Hairpin, Kind::Interdigital] {
                let p = Printed::design(Spec::new(kind, sub, band)).unwrap();
                let b = p.to_board().unwrap();
                let v = crate::drc::check(&b, 100);
                let bad: Vec<_> = (v.iter())
                    .filter(|v| !format!("{:?}", v.kind).contains("Edge"))
                    .collect();
                assert!(bad.is_empty(), "{kind:?} {strip}: {bad:?}");
                let (on, last) = if strip { (1, 2) } else { (0, 1) };
                let c = p.clip(on, [0, last]);
                assert_eq!(c.pads.len(), p.copper().0.len());
                assert_eq!(c.vias.len(), p.copper().1.len());
                assert_eq!(c.vias.is_empty(), kind == Kind::Hairpin);
            }
        }
    }

    #[test]
    fn every_kind_reaches_the_ideal_response() {
        let band = Band {
            shape: Shape::Chebyshev(0.1),
            order: 3,
            lo: 3.8,
            hi: 4.2,
        };
        std::thread::scope(|sc| {
            for kind in Kind::ALL {
                sc.spawn(move || {
                    let t = std::time::Instant::now();
                    let p = Printed::design(Spec::new(kind, RO, band)).unwrap();
                    println!(
                        "{kind:?} miss {:.4} w {:.3} gaps {:.3?} len {:.3?} tap {:.3} pf {:.3?} {:.1?}",
                        p.miss, p.w, p.gaps, p.len, p.tap, p.pf, t.elapsed()
                    );
                    let f = [3.0, 3.8, 3.9, 4.0, 4.1, 4.2, 5.0];
                    println!("   {:.1?}", p.response(&f));
                    assert!(p.miss < 0.03, "{kind:?} {}", p.miss);
                });
            }
        });
    }

    #[test]
    fn rods_in_a_box_reach_the_ideal_response() {
        let band = Band {
            shape: Shape::Chebyshev(0.05),
            order: 5,
            lo: 1.71,
            hi: 1.79,
        };
        std::thread::scope(|sc| {
            for kind in [Kind::Interdigital, Kind::Combline] {
                sc.spawn(move || {
                    let t = std::time::Instant::now();
                    let p = Printed::design(Spec::in_a_box(kind, band)).unwrap();
                    println!(
                        "{kind:?} miss {:.4} {:?} gaps {:.3?} len {:.3?} tap {:.3} pf {:.3?} {:.1?}",
                        p.miss, p.spec.cavity, p.gaps, p.len, p.tap, p.pf, t.elapsed()
                    );
                    println!("   {:.1?} {:.2?}", p.response(&[1.6, 1.71, 1.75, 1.79, 1.9]), p.rods());
                    assert!(p.miss < 0.03, "{kind:?} {}", p.miss);
                });
            }
        });
    }

    /// The line network against the 3D field solver (minutes):
    /// `TRACE_FILTER=Hairpin,200000 cargo test ... filter_against -- --ignored`.
    #[test]
    #[ignore]
    fn filter_against_the_field_solver() {
        let v = std::env::var("TRACE_FILTER").unwrap_or("Hairpin,150000".into());
        let (k, n) = v.split_once(',').unwrap();
        let (boxed, k) = k.strip_prefix("Box").map_or((false, k), |k| (true, k));
        let kind = (Kind::ALL.into_iter())
            .find(|x| format!("{x:?}") == k)
            .unwrap();
        let band = Band {
            shape: Shape::Chebyshev(0.1),
            order: 3,
            lo: if boxed { 1.65 } else { 3.7 },
            hi: if boxed { 1.85 } else { 4.3 },
        };
        let mut p = Printed::design(if boxed {
            Spec::in_a_box(kind, band)
        } else {
            Spec::new(kind, RO, band)
        })
        .unwrap();
        let (f0, wide) = (band.f0(), band.hi - band.lo);
        let f: Vec<f64> = if kind.low_pass() {
            (1..=30).map(|i| band.hi * 0.06 * f64::from(i)).collect()
        } else {
            (-24..=24)
                .map(|i| f0 + f64::from(i) * wide / 16.0)
                .collect()
        };
        let mut runs = Vec::new();
        for round in 0..std::env::var("TRACE_ROUNDS").map_or(3, |v| v.parse().unwrap()) {
            println!(
                "{:.3?} {:.3?} tap {:.3} pf {:.3?} {:.2?}",
                p.gaps,
                p.len,
                p.tap,
                p.pf,
                p.rods().map(|r| r.0)
            );
            let setup = crate::fem3d::Setup {
                f_adapt: if kind.low_pass() { band.hi } else { f0 },
                sweep: f.clone(),
                max_unknowns: n.parse().unwrap(),
                max_passes: 12,
                z_ref: Some(50.0),
                order: 2,
                ..Default::default()
            };
            let r = crate::fem3d::solve(&p.model().unwrap(), &setup, |l| {
                if l.starts_with("pass") {
                    println!("{l}");
                }
                true
            })
            .unwrap();
            let s: Vec<[f64; 2]> = r.s.iter().map(|s| [size(s[0]), size(s[2])]).collect();
            let inband = (r.f.iter().zip(&s))
                .filter(|(f, _)| **f >= band.lo && **f <= band.hi)
                .fold(-99.0, |m: f64, (_, s)| m.max(20.0 * s[0].log10()));
            println!("round {round}: worst S11 in the band {inband:.1} dB");
            for (i, f) in r.f.iter().enumerate().step_by(3) {
                let net = p.response(&[*f])[0];
                println!(
                    "{f:.3}  net {:6.1} {:6.1}  fem {:6.1} {:6.1} {:6.1}",
                    net[0],
                    net[1],
                    20.0 * s[i][0].log10(),
                    20.0 * s[i][1].log10(),
                    db(r.s[i][3])
                );
            }
            runs.push(Solve {
                of: p.clone(),
                f: r.f.clone(),
                s,
            });
            p = p.corrected(&runs);
            println!(
                "fit {:.3} -> {:.3?} {:.3?} {:.3}",
                p.miss, p.gaps, p.len, p.tap
            );
        }
    }
}
