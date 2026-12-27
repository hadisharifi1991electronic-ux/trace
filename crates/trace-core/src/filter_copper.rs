//! Printed filters: dimensions from the prototype, tuned on the line
//! network until the response is the ideal one, and their copper.

use crate::filter::{Band, Shape};
use crate::filter_line::{Modes, Net, Node, Strips, Sub};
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
    model: Lines,
}

#[derive(Clone, Debug)]
enum Lines {
    Coupled(Arc<Strips>),
    /// Narrow and wide, and the wide one's open end.
    Pieces(Arc<Modes>, Arc<Modes>, f64),
}

fn db(v: c64) -> f64 {
    20.0 * v.re.hypot(v.im).max(1e-9).log10()
}

fn size(v: c64) -> f64 {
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
        let wide = "No strip on this board has that impedance.";
        let wf = spec.sub.width(spec.z0).ok_or(wide)?;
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
            model: Lines::Pieces(Arc::new(Modes::none()), Arc::new(Modes::none()), 0.0),
        };
        if spec.kind.low_pass() {
            p.low_pass()?;
        } else {
            if b.fbw() > 0.5 {
                return Err("Coupled strips cannot give over half an octave: a wider band needs another kind.".into());
            }
            p.w = spec.sub.width(spec.zr).ok_or(wide)?;
            let st = Strips::new(spec.sub, p.w).ok_or("The field solver gave no answer.")?;
            p.model = Lines::Coupled(Arc::new(st));
            p.band_pass()?;
        }
        p.tune(40);
        if !p.miss.is_finite() {
            return Err("No dimensions found for this filter.".into());
        }
        Ok(p)
    }

    /// A quarter wave of the strips at mid-band.
    fn quarter(&self, st: &Strips) -> f64 {
        C0 / (4e9 * self.spec.band.f0() * st.line.eeff.sqrt()) * 1e3
    }

    fn band_pass(&mut self) -> Result<(), String> {
        let Lines::Coupled(st) = self.model.clone() else {
            return Err("no strips".into());
        };
        let (b, n) = (self.spec.band, self.spec.order());
        let q = self.quarter(&st);
        let end = st.open_end();
        if self.spec.kind == Kind::EdgeCoupled {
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
            let c = 1.0 / (w0 * st.line.z0 * self.spec.degrees.to_radians().tan());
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
            Lines::Coupled(st) => st,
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
        let via = self.spec.sub.via(self.spec.via);
        let top = cuts.len() - 1;
        for r in 0..res {
            let (root, tip) = if up(r) { (0, top) } else { (top, 0) };
            for a in 0..arms {
                let i = r * arms + a;
                match self.pf.get(r) {
                    Some(c) => n.cap(grid[tip][i], c * 1e-12, 300.0),
                    None => n.stub(&one, end + self.len[r] - high, grid[tip][i]),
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
        // The ports' own two nodes give way to the taps.
        n.cap(p, 1e-15, 1e9);
        n.cap(q, 1e-15, 1e9);
        n.ports = [grid[row(place(0))][0], grid[row(place(res - 1))][count - 1]];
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
        let touch = |a: &Rect, b: &Rect| {
            let e = 1e-7;
            a[0] <= b[2] + e && b[0] <= a[2] + e && a[1] <= b[3] + e && b[1] <= a[3] + e
        };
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
                rough_um: 0.0,
                walls: [false, false, false, false, true, s.strip],
            }),
            lumped: vec![port("P1", b[0]), port("P2", b[2])],
        })
    }

    /// S11 and S21 in dB at each frequency (GHz), losses in.
    pub fn response(&self, f: &[f64]) -> Vec<[f64; 2]> {
        let Some(net) = self.net() else {
            return Vec::new();
        };
        (f.iter())
            .map(|&f| net.s(f, self.spec.z0, true).map(db))
            .collect()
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

    fn tune(&mut self, rounds: usize) {
        let f = self.grid();
        let want: Vec<[f64; 2]> = f.iter().map(|&f| self.spec.ideal(f)).collect();
        // Even over all, then the passband first: straight to the second
        // stops at a match with one dip too few. A few starts, as the
        // couplings read off two resonators are only near the right ones.
        let mut best: Option<Printed> = None;
        for start in [0.0, 0.1, -0.1, 0.25] {
            let x: Vec<f64> = (self.dials().iter().enumerate())
                .map(|(k, v)| if k == 0 { v + start } else { *v })
                .collect();
            let mut p = self.turned(&x);
            p.fit(&f, &want, false, 1.0, rounds);
            // A zero of its own beside the band (a hairpin's) must not be
            // paid for in the band.
            p.fit(&f, &want, false, 0.2, rounds);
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

    /// The next copper to try after a 3D solve of this one gave `s` (S11 and
    /// S21 as sizes) at `f` GHz. The line network is fitted to the solve;
    /// how far its dimensions had to move for that is what the copper is off
    /// by (space mapping).
    pub fn corrected(&self, f: &[f64], s: &[[f64; 2]]) -> Printed {
        let mut seen = self.clone();
        seen.fit(f, s, true, 1.0, 40);
        let x: Vec<f64> = (self.dials().iter().zip(&self.aim).zip(seen.dials()))
            .map(|((now, aim), seen)| now + (aim - seen).clamp(-0.4, 0.4))
            .collect();
        let mut p = self.turned(&x);
        p.miss = seen.miss;
        p
    }

    /// Turns the dials until the network's S11 and S21 are `want` at `f`;
    /// outside the band a miss counts `skirt` times.
    fn fit(&mut self, f: &[f64], want: &[[f64; 2]], loss: bool, skirt: f64, rounds: usize) {
        let b = self.spec.band;
        let low = self.spec.kind.low_pass();
        let inside = |f: f64| f <= b.hi && (low || f >= b.lo);
        let z0 = self.spec.z0;
        let off = |p: &Printed| -> Vec<f64> {
            let Some(net) = p.net() else {
                return vec![1e3; 2 * f.len()];
            };
            (f.iter().zip(want))
                .flat_map(|(&f, w)| {
                    let s = net.s(f, z0, loss);
                    let k = if inside(f) { 1.0 } else { skirt };
                    [k * (size(s[0]) - w[0]), k * (size(s[1]) - w[1])]
                })
                .collect()
        };
        let cost = |r: &[f64]| r.iter().map(|v| v * v).sum::<f64>();
        // Levenberg and Marquardt.
        let mut x = self.dials();
        let mut r = off(self);
        let mut lam = 1e-2;
        for _ in 0..rounds {
            let here = self.turned(&x);
            let cols: Vec<Vec<f64>> = (0..x.len())
                .map(|k| {
                    let mut y = x.clone();
                    y[k] += 1e-5;
                    (off(&here.turned(&y)).iter().zip(&r))
                        .map(|(a, b)| (a - b) / 1e-5)
                        .collect()
                })
                .collect();
            let m = x.len();
            let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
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
                let y: Vec<f64> = (x.iter().zip(&d))
                    .map(|(x, d)| x + d.clamp(-0.3, 0.3))
                    .collect();
                let new = off(&here.turned(&y));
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
        *self = self.turned(&x);
        self.miss = (cost(&r) / r.len() as f64).sqrt();
    }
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

    /// The line network against the 3D field solver (minutes):
    /// `TRACE_FILTER=Hairpin,200000 cargo test ... filter_against -- --ignored`.
    #[test]
    #[ignore]
    fn filter_against_the_field_solver() {
        let v = std::env::var("TRACE_FILTER").unwrap_or("Hairpin,150000".into());
        let (k, n) = v.split_once(',').unwrap();
        let kind = Kind::ALL
            .into_iter()
            .find(|x| format!("{x:?}") == k)
            .unwrap();
        let band = Band {
            shape: Shape::Chebyshev(0.1),
            order: 3,
            lo: 3.7,
            hi: 4.3,
        };
        let p = Printed::design(Spec::new(kind, RO, band)).unwrap();
        println!("{:?} {:?} tap {} miss {}", p.gaps, p.len, p.tap, p.miss);
        let mut p = p;
        let f: Vec<f64> = if kind.low_pass() {
            (1..=30).map(|i| 0.25 * f64::from(i)).collect()
        } else {
            (0..=40).map(|i| 3.0 + 0.05 * f64::from(i)).collect()
        };
        for round in 0..3 {
            let setup = crate::fem3d::Setup {
                f_adapt: if kind.low_pass() { 4.3 } else { 4.0 },
                sweep: f.clone(),
                max_unknowns: n.parse().unwrap(),
                max_passes: 12,
                z_ref: Some(50.0),
                order: 2,
                ..Default::default()
            };
            let r = crate::fem3d::solve(&p.model().unwrap(), &setup, |_| true).unwrap();
            let s: Vec<[f64; 2]> = r.s.iter().map(|s| [size(s[0]), size(s[2])]).collect();
            let inband = (r.f.iter().zip(&s))
                .filter(|(f, _)| (3.75..=4.25).contains(*f))
                .fold(-99.0, |m: f64, (_, s)| m.max(20.0 * s[0].log10()));
            println!("round {round}: worst S11 3.75-4.25 {inband:.1} dB");
            for (i, f) in r.f.iter().enumerate().step_by(2) {
                let net = p.response(&[*f])[0];
                println!(
                    "{f:.2}  net {:6.1} {:6.1}  fem {:6.1} {:6.1}",
                    net[0],
                    net[1],
                    20.0 * s[i][0].log10(),
                    20.0 * s[i][1].log10()
                );
            }
            p = p.corrected(&r.f, &s);
            println!(
                "fit {:.3}: {:.3?} {:.3?} tap {:.3}",
                p.miss, p.gaps, p.len, p.tap
            );
        }
    }
}
