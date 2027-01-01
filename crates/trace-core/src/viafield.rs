//! Vias between planes, worked out in a blink: what one sends back and
//! passes on, what a neighbour picks up, and what a pair turns into common
//! mode, for any pattern of signal and ground vias.
//!
//! Between two planes a via's current is a source of the wave that spreads
//! there (a Hankel function), which gives every via's effect on every other
//! exactly while the planes are large. Ground vias hold both planes to each
//! other and so take part as unknowns of their own. Through the planes the
//! vias meet the capacitance of barrel and pads to each plane, from the
//! static field about one via. The 3D solver (`fem3d::via_near`) is the
//! check: see the tests.

use crate::fdtd::{self, ViaSetup};
use crate::filter_siw::hankel;
use crate::Stackup;
pub use faer::c64;
use std::f64::consts::PI;

const MIL: f64 = 25.4e-6;
const EPS0: f64 = 8.854_187_812_8e-12;
const MU0: f64 = 4e-7 * PI;
const Z0: f64 = 50.0;
type P = [f64; 2];

fn c(re: f64, im: f64) -> c64 {
    c64::new(re, im)
}

/// A second via, or pair, beside the first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Near {
    /// From centre to centre across the traces, mil.
    pub away: f64,
    /// And along them, mil.
    pub along: f64,
    /// Ground vias in a row halfway between.
    pub fence: usize,
    /// How far the traces of the two run side by side, away from the vias
    /// at either end, mil.
    pub beside: f64,
}

/// Where the vias stand, mil.
#[derive(Clone, Debug)]
pub struct Site {
    /// Signal vias: the first channel's one or two, then its neighbour's.
    pub signal: Vec<P>,
    pub ground: Vec<P>,
    /// Vias in a channel: 1, or 2 for a pair.
    pub each: usize,
    /// Ground vias of the row between that found room.
    pub fence: usize,
}

/// The vias of a channel and its neighbour. Ground vias of the neighbour
/// that would touch something, or stand by one there is, are left out.
pub fn site(stackup: &Stackup, setup: &ViaSetup, near: Option<&Near>) -> Result<Site, String> {
    let m = fdtd::model(stackup, setup)?;
    sited(&m, near)
}

pub(crate) fn sited(m: &fdtd::Model, near: Option<&Near>) -> Result<Site, String> {
    let each = m.sig.len();
    let mut s = Site {
        signal: m.sig.clone(),
        ground: m.ret.clone(),
        each,
        fence: 0,
    };
    let Some(n) = near else {
        return Ok(s);
    };
    let far = |a: P, b: P| (a[0] - b[0]).hypot(a[1] - b[1]);
    let to = |p: &P| [p[0] + n.along, p[1] + n.away];
    s.signal.extend(m.sig.iter().map(to));
    for a in &s.signal[..each] {
        for b in &s.signal[each..] {
            if far(*a, *b) < 2.0 * m.ra + 3.0 {
                return Err(format!(
                    "Vias {:.1} mil apart: their antipads run into each other",
                    far(*a, *b)
                ));
            }
        }
    }
    // Clear of the traces, which leave every signal via along x.
    let w = m.w[0].max(m.w[1]) / 2.0 + m.rp + 1.0;
    let clear = |s: &Site, g: P| {
        s.signal.iter().all(|v| {
            far(g, *v) > m.ra + m.rd + 1.0
                && ((g[1] - v[1]).abs() > w || (g[0] - v[0]).abs() < 1e-6 && far(g, *v) > w)
        }) && s.ground.iter().all(|v| far(g, *v) > 2.0 * m.rd + 8.0)
    };
    // (The first channel's own can stand on the neighbour's trace.)
    let own = std::mem::take(&mut s.ground);
    let step = (2.0 * m.rd + 12.0).max(1.5 * m.ra);
    let row = (0..n.fence).map(|i| {
        let x = (i as f64 - (n.fence as f64 - 1.0) / 2.0) * step;
        [n.along / 2.0 + x, n.away / 2.0]
    });
    // Their own first: a row must not cost a via the ground it was made for.
    let all: Vec<P> = own.iter().copied().chain(own.iter().map(to)).collect();
    for g in all {
        if clear(&s, g) {
            s.ground.push(g);
        }
    }
    for g in row {
        if clear(&s, g) {
            s.ground.push(g);
            s.fence += 1;
        }
    }
    Ok(s)
}

/// S at one frequency: ports 1 and 2 the first channel's ends, 3 and 4 its
/// neighbour's (a pair's differential mode, on 100 ohm).
#[derive(Clone, Copy, Debug)]
pub struct At {
    pub f: f64,
    pub s: [[c64; 4]; 4],
    /// A pair's: what differential into port 1 gives out as common mode, at
    /// port 1 and at port 2.
    pub common: [c64; 2],
}

/// A piece of barrel between two nodes (0: ground).
struct Piece {
    via: usize,
    a: usize,
    b: usize,
    part: f64,
}

struct Cavity {
    h: f64,
    er: f64,
    tand: f64,
    pieces: Vec<Piece>,
}

/// Everything about a site that does not change with frequency.
pub struct Field {
    site: Site,
    rd: f64,
    /// A ground via's radius.
    rg: f64,
    cavities: Vec<Cavity>,
    /// Outer pieces: inductance between two nodes, H.
    outer: Vec<(usize, usize, f64)>,
    /// Capacitance to ground, F.
    caps: Vec<(usize, f64)>,
    ports: Vec<usize>,
    nodes: usize,
    rough: f64,
    /// Traces side by side: a first channel's via, a neighbour's, the end,
    /// Kb, Kf, and the angle along them per GHz.
    along: Vec<(usize, usize, usize, f64, f64, f64)>,
}

/// Capacitance (F) of a via at 1 V to each plane, and what of it leaves
/// from its ends beyond the outermost planes, above and below; sheets of no
/// thickness, rings about its middle.
fn statics(m: &fdtd::Model, share: f64) -> (Vec<f64>, [f64; 2]) {
    let z = &m.st.sheet;
    let (top, bot) = (z[0], z[m.nl - 1]);
    let thick = m.st.slabs.iter().map(|s| s.1 - s.0).fold(0.0, f64::max);
    let mut zs = vec![top - 3.0 * m.ra, bot + 3.0 * m.ra];
    zs.extend(z);
    zs.extend(m.st.slabs.iter().flat_map(|s| [s.0, s.1]));
    let fill = |mut v: Vec<f64>, d: f64| {
        v.sort_by(f64::total_cmp);
        v.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
        let mut o = vec![v[0]];
        for g in v.windows(2) {
            let n = ((g[1] - g[0]) / d).ceil().max(3.0);
            o.extend((1..=n as usize).map(|i| g[0] + (g[1] - g[0]) * i as f64 / n));
        }
        o
    };
    let small = (m.ra - m.rd) / 9.0;
    let zs = fill(zs, small.max(thick / 40.0));
    let rs = fill(
        vec![m.rd, m.rp, m.ra, m.ra + 1.5 * thick.min(3.0 * m.ra)],
        small,
    );
    let (nr, nz) = (rs.len(), zs.len());
    let er = |z: f64| {
        (m.st.slabs.iter())
            .find(|s| z > s.0 && z < s.1)
            .map_or(1.0, |s| s.2)
    };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-3;
    let mut pads = vec![m.via_top, m.from, m.to];
    // (A back-drilled barrel's stub ends in no pad.)
    if m.via_bot + 1 == m.nl {
        pads.push(m.via_bot);
    }
    // What holds a node: the via (nr of planes), a plane, or nothing.
    let held: Vec<Option<usize>> = (0..nr * nz)
        .map(|k| {
            let (r, y) = (rs[k % nr], zs[k / nr]);
            let barrel = k % nr == 0 && y > z[m.via_top] - 1e-3 && y < z[m.via_bot] + 1e-3;
            let pad = r < m.rp + 1e-3 && pads.iter().any(|l| near(z[*l], y));
            if barrel || pad {
                return Some(m.nl);
            }
            (0..m.nl).find(|l| m.planes[*l] && near(z[*l], y) && r > m.ra - 1e-3)
        })
        .collect();
    // Conductances of the faces to the right of and below each node.
    let mut g = vec![[0.0; 2]; nr * nz];
    for j in 0..nz {
        for i in 0..nr {
            if j + 1 < nz {
                let e = er((zs[j] + zs[j + 1]) / 2.0);
                let dz = zs[j + 1] - zs[j];
                if i + 1 < nr {
                    let r = (rs[i] + rs[i + 1]) / 2.0;
                    let q = 2.0 * PI * r * dz / 2.0 * e / (rs[i + 1] - rs[i]);
                    g[j * nr + i][0] += q;
                    g[(j + 1) * nr + i][0] += q;
                }
                let a = if i > 0 {
                    (rs[i - 1] + rs[i]) / 2.0
                } else {
                    rs[0]
                };
                let b = if i + 1 < nr {
                    (rs[i] + rs[i + 1]) / 2.0
                } else {
                    rs[i]
                };
                g[j * nr + i][1] = PI * (b * b - a * a) * e / dz;
            }
        }
    }
    let out = |v: &[f64]| {
        let mut o = vec![0.0; v.len()];
        for k in 0..v.len() {
            for (q, n) in [(g[k][0], k + 1), (g[k][1], k + nr)] {
                if q > 0.0 {
                    let d = q * (v[k] - v[n]);
                    o[k] += d;
                    o[n] -= d;
                }
            }
        }
        o
    };
    let mut diag = vec![0.0; nr * nz];
    for k in 0..nr * nz {
        for (q, n) in [(g[k][0], k + 1), (g[k][1], k + nr)] {
            if q > 0.0 {
                diag[k] += q;
                diag[n] += q;
            }
        }
    }
    // Conjugate gradients on the free nodes.
    let mut v: Vec<f64> = (held.iter())
        .map(|h| f64::from(u8::from(*h == Some(m.nl))))
        .collect();
    let free = |mut r: Vec<f64>| {
        (r.iter_mut().zip(&held)).for_each(|(r, h)| {
            if h.is_some() {
                *r = 0.0;
            }
        });
        r
    };
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let eased = |r: &[f64]| {
        r.iter()
            .zip(&diag)
            .map(|(r, d)| r / d)
            .collect::<Vec<f64>>()
    };
    let mut r: Vec<f64> = free(out(&v)).iter().map(|v| -v).collect();
    let mut y = eased(&r);
    let mut p = y.clone();
    let mut rz = dot(&r, &y);
    let first = rz;
    for _ in 0..4000 {
        if rz <= 1e-14 * first {
            break;
        }
        let q = free(out(&p));
        let a = rz / dot(&p, &q);
        (v.iter_mut().zip(&p)).for_each(|(v, p)| *v += a * p);
        (r.iter_mut().zip(&q)).for_each(|(r, q)| *r -= a * q);
        y = eased(&r);
        let next = dot(&r, &y);
        let b = next / rz;
        rz = next;
        (p.iter_mut().zip(&y)).for_each(|(p, y)| *p = y + b * *p);
    }
    let q = out(&v);
    let unit = EPS0 * MIL * share;
    let mut planes = vec![0.0; m.nl];
    let mut ends = [0.0; 2];
    let first = (0..m.nl).find(|l| m.planes[*l]).unwrap_or(0);
    let last = (0..m.nl).rev().find(|l| m.planes[*l]).unwrap_or(0);
    for (k, h) in held.iter().enumerate() {
        let y = zs[k / nr];
        match h {
            Some(l) if *l < m.nl => planes[*l] -= q[k] * unit,
            Some(_) if y < (top + z[first]) / 2.0 && first > 0 => ends[0] += q[k] * unit,
            Some(_) if y > (bot + z[last]) / 2.0 && last + 1 < m.nl => ends[1] += q[k] * unit,
            _ => {}
        }
    }
    (planes, ends)
}

/// How the traces of two channels couple, end by end.
fn beside(
    st: &Stackup,
    m: &fdtd::Model,
    site: &Site,
    near: Option<&Near>,
) -> Vec<(usize, usize, usize, f64, f64, f64)> {
    let geo = crate::impedance::layer_geometry(st);
    let mut o = Vec::new();
    let Some(n) = near.filter(|n| n.beside > 0.0) else {
        return o;
    };
    for (end, l) in [m.from, m.to].into_iter().enumerate() {
        let Some(g) = geo.get(l) else {
            continue;
        };
        let h = [g.above, g.below].into_iter().flatten().fold(1e9, f64::min);
        for a in 0..site.each {
            for b in site.each..site.signal.len() {
                let gap = (site.signal[a][1] - site.signal[b][1]).abs() - m.w[end];
                let gap = gap.max(1.0);
                let Some((kb, kf)) = crate::sim::xtalk::field_coupling(g, m.w[end], gap) else {
                    continue;
                };
                // (Solved to six heights; from there as the square, or in
                // stripline still faster.)
                let k = (6.0 * h / gap).min(1.0).powi(2);
                let turn = 2.0 * PI * 1e9 * m.eeff[end].sqrt() / 299_792_458.0;
                o.push((a, b, end, kb * k, kf * k, turn * n.beside * MIL));
            }
        }
    }
    o
}

impl Field {
    pub fn new(stackup: &Stackup, setup: &ViaSetup, near: Option<&Near>) -> Result<Field, String> {
        let st = fdtd::materials(stackup, setup.er, setup.df);
        let m = fdtd::model(&st, setup)?;
        let mut site = sited(&m, near)?;
        if near.is_none() && !setup.grounds.is_empty() {
            site.ground = setup.grounds.clone();
        }
        // An oval antipad has no edge towards the other via.
        let share = match (setup.antipad_oval, setup.pair) {
            // (Also where two round ones would not meet: the slot between them
            // is open. 3D: 5 to 25 % more ohms at 30 to 50 mil apart.)
            (true, Some(p)) => (1.0 - (p / 2.0 / m.ra).clamp(-1.0, 1.0).acos() / PI).min(0.86),
            _ => 1.0,
        };
        let along = beside(&st, &m, &site, near);
        let shares = vec![share; site.signal.len()];
        let mut f = Field::of(&m, site, &shares, m.rd, false, setup)?;
        f.along = along;
        Ok(f)
    }

    /// The vias of a connector in its board: any pattern of signals and
    /// grounds, each kind with its own hole. They are entered from the top,
    /// where a contact's tail ends, and left on layer `setup.to`: a signal's
    /// first port is there between barrel and top plane, its second on the
    /// trace. `planes`: which layers are; `last`: the layer the barrels reach
    /// down to; `lone`: signals without a partner in their antipad.
    pub(crate) fn connector(
        stackup: &Stackup,
        setup: &ViaSetup,
        planes: &[bool],
        last: usize,
        signal: &[(P, bool)],
        ground: &[P],
        rg: f64,
    ) -> Result<Field, String> {
        let st = fdtd::materials(stackup, setup.er, setup.df);
        let mut m = fdtd::model(&st, setup)?;
        m.planes = planes.to_vec();
        (m.via_top, m.via_bot) = (0, last);
        let oval = match (setup.antipad_oval, setup.pair) {
            (true, Some(p)) => 1.0 - (p / 2.0 / m.ra).clamp(-1.0, 1.0).acos() / PI,
            _ => 1.0,
        };
        let shares: Vec<f64> = (signal.iter())
            .map(|s| if s.1 { 1.0 } else { oval })
            .collect();
        let site = Site {
            signal: signal.iter().map(|s| s.0).collect(),
            ground: ground.to_vec(),
            each: 1,
            fence: 0,
        };
        Field::of(&m, site, &shares, rg, true, setup)
    }

    /// `rg`: a ground via's radius; `tail`: entered at the top without a
    /// trace.
    fn of(
        m: &fdtd::Model,
        site: Site,
        shares: &[f64],
        rg: f64,
        tail: bool,
        setup: &ViaSetup,
    ) -> Result<Field, String> {
        let z = &m.st.sheet;
        let planes: Vec<usize> = (0..m.nl).filter(|l| m.planes[*l]).collect();
        let (Some(&first), Some(&last)) = (planes.first(), planes.last()) else {
            return Err("the stack-up has no plane".into());
        };
        let one = statics(m, 1.0);
        let mut f = Field {
            rd: m.rd,
            rg,
            cavities: (planes.windows(2))
                .map(|w| {
                    let (a, b) = (z[w[0]], z[w[1]]);
                    let (mut inv, mut loss) = (0.0, 0.0);
                    for s in &m.st.slabs {
                        let h = s.1.min(b) - s.0.max(a);
                        if h > 0.0 {
                            inv += h / s.2;
                            loss += h * s.3;
                        }
                    }
                    Cavity {
                        h: (b - a) * MIL,
                        er: (b - a) / inv,
                        tand: loss / (b - a),
                        pieces: Vec::new(),
                    }
                })
                .collect(),
            outer: Vec::new(),
            caps: Vec::new(),
            ports: Vec::new(),
            nodes: 1,
            rough: setup.rough_um * 1e-6,
            along: Vec::new(),
            site,
        };
        if !(setup.lossy || setup.metal_loss) {
            f.cavities.iter_mut().for_each(|c| c.tand = 0.0);
            f.rough = -1.0;
        }
        for (via, share) in shares.iter().enumerate() {
            let cap: Vec<f64> = one.0.iter().map(|c| c * share).collect();
            let ends = one.1.map(|c| c * share);
            // Its nodes from the top down: where it passes a plane or
            // meets a trace.
            let mut at: Vec<(usize, usize)> = Vec::new();
            for l in m.via_top..=m.via_bot {
                let end = l == 0 && first > 0 || l + 1 == m.nl && last < l;
                if m.planes[l] || l == m.from || l == m.to || end {
                    at.push((l, f.nodes));
                    f.nodes += 1;
                }
            }
            for &(l, n) in &at {
                if m.planes[l] {
                    let mut own = cap[l];
                    own -= if l == first { ends[0] } else { 0.0 };
                    own -= if l == last { ends[1] } else { 0.0 };
                    f.caps.push((n, own.max(0.0)));
                } else if l < first {
                    f.caps.push((n, ends[0]));
                } else if l > last {
                    f.caps.push((n, ends[1]));
                }
            }
            for w in at.windows(2) {
                let ((a, na), (b, nb)) = (w[0], w[1]);
                let len = (z[b] - z[a]) * MIL;
                if a < first || b > last {
                    // A stud over one plane (Goldfarb and Pucel).
                    let r = m.rd * MIL;
                    let d = r.hypot(len);
                    let l = len * ((len + d) / r).ln() + 1.5 * (r - d);
                    f.outer.push((na, nb, MU0 / (2.0 * PI) * l));
                    continue;
                }
                let k = planes.windows(2).position(|p| p[0] <= a && b <= p[1]);
                let v = &mut f.cavities[k.ok_or("a via between no planes")?];
                v.pieces.push(Piece {
                    via,
                    a: na,
                    b: nb,
                    part: len / v.h,
                });
            }
            // The last of the trace: over the pad it is pad, and over the
            // hole it has no plane under it, so less capacitance than a line
            // and more inductance. (Numbers from eight vias in 3D: holes of
            // 22 to 44 mil, pads of 18 and 24, 4 to 8 layers.)
            for (t, l) in [m.from, m.to].into_iter().enumerate() {
                let node = at.iter().find(|p| p.0 == l).map_or(0, |p| p.1);
                if tail && t == 0 {
                    f.ports.push(node);
                    continue;
                }
                let (pad, over) = (m.rp * MIL, (m.ra - m.rp) * MIL);
                let line = m.eeff[t].sqrt() / 299_792_458.0 / m.z0[t];
                f.caps.push((node, -line * (1.25 * pad + 0.29 * over)));
                let deep = 2.0 * (z[m.nl - 1] - z[0]) / m.w[t].max(1.0);
                let more = 6.5e-8 * pad + 2e-7 * over * deep.max(1.5).ln();
                f.outer.push((f.nodes, node, more));
                f.ports.push(f.nodes);
                f.nodes += 1;
            }
        }
        for g in 0..f.site.ground.len() {
            for v in &mut f.cavities {
                v.pieces.push(Piece {
                    via: f.site.signal.len() + g,
                    a: 0,
                    b: 0,
                    part: 1.0,
                });
            }
        }
        Ok(f)
    }

    pub fn site(&self) -> &Site {
        &self.site
    }

    /// S between the vias' ends, single-ended on 50 ohm: of each signal via
    /// its first trace, then its second.
    pub(crate) fn single(&self, ghz: f64) -> Vec<Vec<c64>> {
        let w = 2.0 * PI * ghz * 1e9;
        let np = self.ports.len();
        let zero = c(0.0, 0.0);
        let pieces: usize = self.cavities.iter().map(|v| v.pieces.len()).sum();
        let nv = self.nodes - 1;
        let n = nv + pieces + self.outer.len();
        let mut a = vec![vec![zero; n + np]; n];
        for (node, cap) in &self.caps {
            a[node - 1][node - 1] += c(0.0, w * cap);
        }
        for (k, p) in self.ports.iter().enumerate() {
            a[p - 1][p - 1] += c(1.0 / Z0, 0.0);
            a[p - 1][n + k] = c(2.0 / Z0, 0.0);
        }
        let one = c(1.0, 0.0);
        let mut row = nv;
        let join = |a: &mut Vec<Vec<c64>>, row: usize, p: usize, q: usize| {
            for (node, s) in [(p, one), (q, zero - one)] {
                if node > 0 {
                    a[node - 1][row] += s;
                    a[row][node - 1] += s;
                }
            }
        };
        let spots: Vec<P> = (self.site.signal.iter())
            .chain(&self.site.ground)
            .copied()
            .collect();
        for v in &self.cavities {
            // Loss of the laminate and of both planes' copper.
            let skin = (2.0 / (w * MU0 * 5.8e7)).sqrt();
            let metal = if self.rough < 0.0 {
                0.0
            } else {
                let r = self.rough / skin;
                skin / v.h * (1.0 + 2.0 / PI * (1.4 * r * r).atan())
            };
            let k = w * (v.er * EPS0 * MU0).sqrt();
            let k = c(k, -k * (v.tand + metal) / 2.0);
            // Signals and grounds: what a via's own wave is at its barrel, and
            // how strong one it sends out.
            let signals = self.site.signal.len();
            let [(own, lead), (own_g, lead_g)] = [self.rd, self.rg].map(|r| {
                let ka = k * c(r * MIL, 0.0);
                let at = hankel(ka);
                let lead = c(0.0, w * MU0 * v.h / (2.0 * PI)) / (ka * at[1]);
                (at[0], lead)
            });
            // (Both ways the same: the mean of the two.)
            let mixed = (lead + lead_g) * c(0.5, 0.0);
            let mut seen: Vec<(f64, usize, c64)> = Vec::new();
            for (i, p) in v.pieces.iter().enumerate() {
                join(&mut a, row + i, p.a, p.b);
                for (j, q) in v.pieces.iter().enumerate() {
                    let (s, t) = (spots[p.via], spots[q.via]);
                    let d = (s[0] - t[0]).hypot(s[1] - t[1]);
                    let grounds = [p, q].iter().filter(|p| p.via >= signals).count();
                    let known = |e: &&(f64, usize, c64)| (e.0 - d).abs() < 1e-6 && e.1 == grounds;
                    let z = match seen.iter().find(known) {
                        Some(e) => e.2,
                        None => {
                            let (own, lead) = match grounds {
                                0 => (own, lead),
                                1 => (own, mixed),
                                _ => (own_g, lead_g),
                            };
                            let z = lead
                                * if p.via == q.via {
                                    own
                                } else {
                                    hankel(k * c(d * MIL, 0.0))[0]
                                };
                            seen.push((d, grounds, z));
                            z
                        }
                    };
                    a[row + i][row + j] -= z * c(p.part * q.part, 0.0);
                }
            }
            row += v.pieces.len();
        }
        for (p, q, l) in &self.outer {
            join(&mut a, row, *p, *q);
            a[row][row] -= c(0.0, w * l);
            row += 1;
        }
        use faer::linalg::solvers::Solve;
        let left = faer::Mat::from_fn(n, n, |i, j| a[i][j]);
        let right = faer::Mat::from_fn(n, np, |i, j| a[i][n + j]);
        let x = left.partial_piv_lu().solve(&right);
        (0..np)
            .map(|i| {
                (0..np)
                    .map(|k| x[(self.ports[i] - 1, k)] - if i == k { one } else { zero })
                    .collect()
            })
            .collect()
    }

    /// Adds what goes from trace to trace. (So little that each stretch
    /// counts by itself.)
    fn traces(&self, ghz: f64, s: &mut [Vec<c64>]) {
        let was = s.to_vec();
        let turn = |a: f64| c(a.cos(), a.sin());
        for &(a, b, end, kb, kf, t) in &self.along {
            let t = t * ghz;
            // Out of the vias, where S is told: what came back before them,
            // what ran along with it, and what the far stretch returns.
            let back = (turn(2.0 * t) - turn(0.0)) * c(kb, 0.0);
            let round = (turn(0.0) - turn(-2.0 * t)) * c(kb, 0.0);
            for (p, q) in [(a, b), (b, a)] {
                let (p0, p1) = (2 * p + end, 2 * p + 1 - end);
                let (q0, q1) = (2 * q + end, 2 * q + 1 - end);
                s[q0][p0] += back;
                s[q1][p1] += was[p0][p1] * was[q1][q0] * round;
                s[q1][p0] += was[q1][q0] * c(0.0, kf * t);
                s[q0][p1] += was[p0][p1] * c(0.0, kf * t);
            }
        }
    }

    pub fn at(&self, ghz: f64) -> At {
        let mut s = self.single(ghz);
        self.traces(ghz, &mut s);
        let zero = c(0.0, 0.0);
        let h = 0.5f64.sqrt();
        // A port's share of each via's end: differential or common.
        let mode = |p: usize, common: bool| -> Vec<(usize, f64)> {
            let (ch, end) = (p / 2, p % 2);
            if self.site.each == 1 {
                return vec![(2 * ch + end, 1.0)];
            }
            let v = 2 * ch;
            let other = if common { h } else { -h };
            vec![(2 * v + end, h), (2 * (v + 1) + end, other)]
        };
        let between = |a: &[(usize, f64)], b: &[(usize, f64)]| {
            let mut o = zero;
            for (i, u) in a {
                for (k, v) in b {
                    o += s[*i][*k] * c(u * v, 0.0);
                }
            }
            o
        };
        let n = 2 * self.site.signal.len() / self.site.each;
        let mut o = [[zero; 4]; 4];
        for (i, r) in o.iter_mut().enumerate().take(n) {
            for (k, v) in r.iter_mut().enumerate().take(n) {
                *v = between(&mode(i, false), &mode(k, false));
            }
        }
        let common = if self.site.each == 2 {
            [0, 1].map(|p| between(&mode(p, true), &mode(0, false)))
        } else {
            [zero; 2]
        };
        At {
            f: ghz,
            s: o,
            common,
        }
    }
}

/// The via's own impedance, ohm (differential for a pair): that of the line
/// that gives the same S where it is short. As `fdtd` tells it from its
/// solve, in milliseconds.
pub fn impedance(stackup: &Stackup, setup: &ViaSetup) -> Result<f64, String> {
    Field::new(stackup, setup, None)?.impedance(stackup, setup)
}

/// How much slower the wave is through the via than along its barrel alone,
/// for its pads and planes; 1 where that cannot be told.
pub(crate) fn slowing(stackup: &Stackup, setup: &ViaSetup) -> f64 {
    Field::new(stackup, setup, None)
        .and_then(|f| f.line(stackup, setup))
        .map_or(1.0, |l| l.1.clamp(1.0, 4.0))
}

impl Field {
    pub(crate) fn impedance(&self, stackup: &Stackup, setup: &ViaSetup) -> Result<f64, String> {
        Ok(self.line(stackup, setup)?.0)
    }

    /// The line with this via's S where it is short: its impedance, ohm, and
    /// its delay against the barrel's own.
    fn line(&self, stackup: &Stackup, setup: &ViaSetup) -> Result<(f64, f64), String> {
        let f1 = short_to(stackup, setup)?;
        let at = [0.05, 0.1, 0.15, 0.2].map(|t| (t, self.at(t * f1).s));
        let of = at
            .iter()
            .map(|(t, s)| (*t, [s[0][0], s[1][0], s[0][1], s[1][1]]));
        let (z, slow) = line_of(of)?;
        Ok((z * Z0 * self.site.each as f64, slow))
    }
}

/// Where the barrel alone is a radian long, GHz.
fn short_to(stackup: &Stackup, setup: &ViaSetup) -> Result<f64, String> {
    let long = fdtd::barrel_mil(stackup, setup.from, setup.to).ok_or("no such layers")?;
    let er = setup
        .er
        .or_else(|| fdtd::materials_between(stackup, setup.from, setup.to).map(|m| m.0))
        .unwrap_or(4.0);
    if long < 1.0 {
        return Err("Too short a barrel to have an impedance.".into());
    }
    Ok(299_792_458.0 / (2.0 * PI * er.sqrt() * long * MIL) / 1e9)
}

/// The line with these S (11, 21, 12, 22, each at its own length of the
/// barrel in radians): its impedance over the ports' and how much longer
/// it is than the barrel.
fn line_of(at: impl ExactSizeIterator<Item = (f64, [c64; 4])>) -> Result<(f64, f64), String> {
    // B over C of its chain, and their product: as of that line.
    let n = at.len() as f64;
    let (mut up, mut down, mut slow) = (0.0, 0.0, 0.0);
    for (t, s) in at {
        let (a, d, one) = (s[0], s[3], c(1.0, 0.0));
        let on = s[1] * s[2];
        let b = (one + a) * (one + d) - on;
        let g = (one - a) * (one - d) - on;
        up += b.re * g.re + b.im * g.im;
        down += g.norm_sqr();
        // (B C over A D: the tangent's square.)
        let (p, q) = ((one + a) * (one - d) + on, (one - a) * (one + d) + on);
        slow += (b * g / (p * q)).norm().sqrt().atan() / t / n;
    }
    if up <= 0.0 || down <= 0.0 {
        return Err("No line has this via's S.".into());
    }
    Ok(((up / down).sqrt(), slow))
}

/// The same as `impedance` out of a 3D solve: seconds for a via through 24
/// layers, where `fdtd` takes minutes and its cells are too coarse for it.
pub fn impedance_in_3d(
    stackup: &Stackup,
    setup: &ViaSetup,
    order: usize,
    progress: impl FnMut(&str) -> bool,
) -> Result<f64, String> {
    let model = crate::fem3d::via_near(stackup, setup, None)?;
    let f1 = short_to(stackup, setup)?;
    let each = if setup.pair.is_some() { 2.0 } else { 1.0 };
    let t = [0.1, 0.15, 0.2];
    let sweep: Vec<f64> = t.iter().map(|t| t * f1).collect();
    let start = mesh(&model, 1.5 * f1);
    let set = crate::fem3d::Setup {
        f_adapt: sweep[2],
        sweep,
        max_unknowns: if order > 1 { 10 } else { 4 } * start.tets.len(),
        start: Some(start),
        max_passes: 1,
        z_ref: Some(Z0 * each),
        order,
        ..Default::default()
    };
    let r = crate::fem3d::solve(&model, &set, progress)?;
    if r.ports.len() != 2 {
        return Err("The model has not its two ports.".into());
    }
    let of = t
        .iter()
        .zip(&r.s)
        .map(|(t, s)| (*t, [s[0], s[2], s[1], s[3]]));
    Ok(line_of(of)?.0 * Z0 * each)
}

/// The antipad that gives the via `ohms`, mil, between the pad with `gap`
/// around it and `most`; none where neither end of that reaches it.
pub fn antipad_for(
    stackup: &Stackup,
    setup: &ViaSetup,
    ohms: f64,
    gap: f64,
    most: f64,
) -> Option<f64> {
    let z = |a: f64| {
        let mut s = setup.clone();
        s.antipad = a;
        impedance(stackup, &s).ok()
    };
    let (mut lo, mut hi) = (setup.pad + 2.0 * gap, most);
    if lo >= hi || z(lo)? > ohms || z(hi)? < ohms {
        return None;
    }
    for _ in 0..12 {
        let m = 0.5 * (lo + hi);
        if z(m)? < ohms {
            lo = m;
        } else {
            hi = m;
        }
    }
    Some(0.5 * (lo + hi))
}

/// What a via is to do.
#[derive(Clone, Debug)]
pub struct Want {
    /// Layers, drill, pad, pair, stub; what is tuned is replaced.
    pub base: ViaSetup,
    /// Up to there, GHz.
    pub ghz: f64,
    /// Isolation from the via or pair beside it, dB.
    pub iso: f64,
    /// How far the traces run on beside its traces at either end, mil.
    pub beside: f64,
    /// Least gap of copper to copper, mil.
    pub gap: f64,
    /// Largest antipad, mil.
    pub antipad: f64,
    /// Most ground vias for each via or pair (the setup allows up to 6).
    pub returns: usize,
    /// Pitch of a pair, from and to, mil; alike: kept.
    pub pitch: [f64; 2],
}

impl Want {
    pub fn new(base: ViaSetup) -> Want {
        let p = base.pair.unwrap_or(0.0);
        Want {
            ghz: 10.0,
            iso: 40.0,
            beside: 100.0,
            gap: 5.0,
            antipad: 3.0 * base.pad,
            returns: 4,
            pitch: [p, p],
            base,
        }
    }

    /// Frequencies it is judged at.
    pub fn sweep(&self, n: usize) -> Vec<f64> {
        (1..=n).map(|i| self.ghz * i as f64 / n as f64).collect()
    }
}

/// Worst over a band, dB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Worst {
    /// Sent back at either end.
    pub back: f64,
    /// Lost on the way (positive).
    pub loss: f64,
    /// Heard by the neighbour, at the near and the far end.
    pub heard: f64,
    /// A pair's, turned into common mode.
    pub common: f64,
}

pub fn worst(of: &[At]) -> Worst {
    let db = |v: c64| 20.0 * v.norm().max(1e-9).log10();
    let mut w = Worst {
        back: -180.0,
        loss: 0.0,
        heard: -180.0,
        common: -180.0,
    };
    for a in of {
        w.back = w.back.max(db(a.s[0][0])).max(db(a.s[1][1]));
        w.loss = w.loss.max(-db(a.s[1][0]));
        for (i, k) in [(2, 0), (3, 0), (2, 1), (3, 1)] {
            w.heard = w.heard.max(db(a.s[i][k]));
        }
        w.common = a.common.iter().fold(w.common, |m, v| m.max(db(*v)));
    }
    w
}

/// How near the next one may stand.
#[derive(Clone, Debug)]
pub struct Spacing {
    pub away: f64,
    /// Heard, dB, with so many ground vias in between.
    pub heard: Vec<(usize, f64)>,
}

#[derive(Clone, Debug)]
pub struct Design {
    pub want: Want,
    pub setup: ViaSetup,
    pub worst: Worst,
    /// The best few, this one first: setup and what each sends back.
    pub tried: Vec<(ViaSetup, Worst)>,
    /// Its stub gone (when it has one).
    pub drilled: Option<Worst>,
    pub near: Vec<Spacing>,
}

impl Design {
    /// The least spacing (mil) that isolates as wanted, and its fence.
    pub fn least(&self) -> Option<(f64, usize)> {
        self.near.iter().find_map(|s| {
            let h = s.heard.iter().find(|h| -h.1 >= self.want.iso)?;
            Some((s.away, h.0))
        })
    }

    /// Over the band and half as far again.
    pub fn response(&self, st: &Stackup, near: Option<&Near>) -> Result<Vec<At>, String> {
        let f = Field::new(st, &self.setup, near)?;
        Ok((1..=90)
            .map(|i| f.at(self.want.ghz * f64::from(i) / 60.0))
            .collect())
    }

    /// Its neighbour as `least` found it, else the furthest tried.
    pub fn beside(&self) -> Option<Near> {
        let last = self.near.last()?;
        let (away, fence) = self
            .least()
            .unwrap_or((last.away, last.heard.last().map_or(0, |h| h.0)));
        Some(Near {
            away,
            along: 0.0,
            fence,
            beside: self.want.beside,
        })
    }

    /// The same in 3D, its starting grid, and how it is solved. (The
    /// model above is a fit to this solver: worth its minutes at the end.)
    pub fn in_3d(
        &self,
        st: &Stackup,
        near: Option<&Near>,
        unknowns: usize,
    ) -> Result<(crate::fem3d::Model, crate::fem3d::Setup), String> {
        let m = crate::fem3d::via_near(st, &self.setup, near)?;
        let top = 1.5 * self.want.ghz;
        let start = mesh(&m, top);
        // (Twenty-odd layers are past the unknowns in order 2 from the start.)
        let order = if start.tets.len() as f64 * 5.5 > unknowns as f64 {
            1
        } else {
            2
        };
        let set = crate::fem3d::Setup {
            start: Some(start),
            f_adapt: top,
            sweep: (1..=30).map(|i| top * f64::from(i) / 30.0).collect(),
            max_unknowns: unknowns,
            z_ref: Some(if self.setup.pair.is_some() {
                100.0
            } else {
                50.0
            }),
            order,
            ..Default::default()
        };
        Ok((m, set))
    }

    /// For HFSS.
    pub fn script(
        &self,
        st: &Stackup,
        near: Option<&Near>,
        name: &str,
    ) -> Result<crate::hfss::Export, String> {
        let (m, set) = self.in_3d(st, near, 600_000)?;
        let opt = crate::hfss::Options {
            name: name.into(),
            ..Default::default()
        };
        Ok(crate::hfss::script_with(&m, &set, "Trace: vias", &opt))
    }

    pub fn told(&self) -> Vec<(String, String)> {
        let v = &self.setup;
        let mm = |m: f64| format!("{m:.1} mil ({:.3} mm)", m * 0.0254);
        let mut o = vec![
            ("Drill".into(), mm(v.drill)),
            ("Pad".into(), mm(v.pad)),
            (
                if v.antipad_oval {
                    "Antipad, one oval"
                } else {
                    "Antipad"
                }
                .into(),
                mm(v.antipad),
            ),
        ];
        if let Some(p) = v.pair {
            o.push(("Pitch of the pair".into(), mm(p)));
        }
        o.push((
            "Ground vias".into(),
            format!("{}, {} from the via's middle", v.returns, mm(v.return_dist)),
        ));
        o
    }
}

/// The antipad, ground vias and pitch that send back least up to the wanted
/// frequency, and how near a neighbour may then stand.
pub fn design(st: &Stackup, want: &Want, go_on: &dyn Fn() -> bool) -> Result<Design, String> {
    let b = &want.base;
    let sweep = want.sweep(12);
    let (least, most) = (b.pad + 2.0 * want.gap, want.antipad);
    if most < least {
        return Err(format!(
            "An antipad of {most:.1} mil leaves less than {:.1} mil about the pad",
            want.gap
        ));
    }
    let steps = |a: f64, b: f64, n: usize| -> Vec<f64> {
        if b - a < 0.5 {
            return vec![a];
        }
        (0..=n).map(|i| a + (b - a) * i as f64 / n as f64).collect()
    };
    let one =
        |anti: f64, pitch: f64, oval: bool, n: usize, out: f64| -> Option<(ViaSetup, Worst)> {
            let mut v = b.clone();
            (v.antipad, v.antipad_oval, v.returns) = (anti, oval, n);
            v.pair = b.pair.map(|_| pitch);
            v.return_dist = (anti / 2.0 + b.drill / 2.0 + want.gap) * out;
            // Round holes of a pair must not run into each other.
            if b.pair.is_some() && !oval && pitch < anti + want.gap {
                return None;
            }
            let f = Field::new(st, &v, None).ok()?;
            let all: Vec<At> = sweep.iter().map(|f_| f.at(*f_)).collect();
            Some((v, worst(&all)))
        };
    let ovals: &[bool] = if b.pair.is_some() {
        &[false, true]
    } else {
        &[false]
    };
    let mut all: Vec<(ViaSetup, Worst)> = Vec::new();
    // (Even numbers: around the via or pair alike.)
    let grounds: Vec<usize> = [2, 4, 6]
        .into_iter()
        .filter(|n| *n <= want.returns)
        .collect();
    for pitch in steps(want.pitch[0], want.pitch[1], 4) {
        for &oval in ovals {
            for anti in steps(least, most, 8) {
                if !go_on() {
                    return Err("Stopped.".into());
                }
                for &n in &grounds {
                    for out in [1.0, 1.4, 2.0] {
                        all.extend(one(anti, pitch, oval, n, out));
                    }
                }
            }
        }
    }
    // Less than a tenth of a dB, or below -35 dB: the fewer ground vias.
    let score = |w: &(ViaSetup, Worst)| w.1.back.max(-35.0) + 0.15 * w.0.returns as f64;
    all.sort_by(|a, b| score(a).total_cmp(&score(b)));
    all.dedup_by(|a, b| {
        (a.0.antipad - b.0.antipad).abs() < 0.1
            && a.0.pair == b.0.pair
            && a.0.antipad_oval == b.0.antipad_oval
    });
    let Some((setup, w)) = all.first().cloned() else {
        return Err("No via fits: a smaller pad or gap, or a wider pitch.".into());
    };
    let geo = fdtd::model(st, &setup)?;
    let drilled = if geo.stub > 1.0 {
        let mut v = setup.clone();
        v.backdrill = true;
        let f = Field::new(st, &v, None)?;
        let all: Vec<At> = sweep.iter().map(|f_| f.at(*f_)).collect();
        Some(worst(&all))
    } else {
        None
    };
    let mut near = Vec::new();
    let first = setup.pair.unwrap_or(0.0) + setup.antipad + want.gap;
    for k in 0..8 {
        if !go_on() {
            return Err("Stopped.".into());
        }
        let away = (first * 1.25f64.powi(k)).ceil();
        let mut heard = Vec::new();
        for fence in [0, 1, 3] {
            let n = Near {
                away,
                along: 0.0,
                fence,
                beside: want.beside,
            };
            if site(st, &setup, Some(&n)).map_or(0, |s| s.fence) < fence {
                continue;
            }
            let Ok(f) = Field::new(st, &setup, Some(&n)) else {
                continue;
            };
            let all: Vec<At> = sweep.iter().map(|f_| f.at(*f_)).collect();
            heard.push((fence, worst(&all).heard));
        }
        if !heard.is_empty() {
            near.push(Spacing { away, heard });
        }
    }
    all.truncate(8);
    Ok(Design {
        want: want.clone(),
        setup,
        worst: w,
        tried: all,
        drilled,
        near,
    })
}

/// S of a site as a .s2p or .s4p file.
pub fn touchstone(of: &[At], ports: usize, z0: f64) -> String {
    use std::fmt::Write;
    let mut o =
        format!("! Vias, from Trace's model of the field between the planes\n# GHz S RI R {z0}\n");
    for a in of {
        let _ = write!(o, "{:.6}", a.f);
        for i in 0..ports {
            for k in 0..ports {
                // (Two ports go S11 S21 S12 S22.)
                let v = if ports == 2 { a.s[k][i] } else { a.s[i][k] };
                let _ = write!(o, " {:.7} {:.7}", v.re, v.im);
            }
            if ports > 2 {
                o.push('\n');
            }
        }
        if ports == 2 {
            o.push('\n');
        }
    }
    o
}

/// How far the traces run in the 3D model, pad to port, mil: for `Near`
/// where the two are compared.
pub fn run_in_3d(stackup: &Stackup, setup: &ViaSetup) -> Result<f64, String> {
    let m = crate::fem3d::via_near(stackup, setup, None)?;
    Ok(m.hi[0] / MIL - setup.pad / 2.0)
}

/// A starting grid for `fem3d::via_near`: rings of nodes on every barrel,
/// pad and antipad, so round copper is round from the first pass. (Cells
/// that only fall within a barrel by chance made it thicker: its
/// inductance came out a third low.)
pub fn mesh(model: &crate::fem3d::Model, ghz: f64) -> crate::fem3d::Mesh {
    use crate::fem3d::{Fill, Shape};
    // Of each via its middle and its radii: barrel, pad, antipad.
    let mut vias: Vec<(P, [f64; 3])> = (model.solids.iter())
        .filter_map(|s| match (&s.fill, &s.shape) {
            (Fill::Pec { .. }, Shape::Cyl { c, r, .. }) => Some((*c, [*r, 0.0, 0.0])),
            _ => None,
        })
        .collect();
    let at = |a: &P, b: &P| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9;
    for (c, r) in &mut vias {
        for s in &model.sheets {
            if let Some((_, d)) = s.disc.filter(|d| at(&d.0, c)) {
                r[1] = d;
            }
            for (a, b, d) in &s.holes {
                if at(a, c) || at(b, c) {
                    r[2] = *d;
                }
            }
        }
    }
    let planes: Vec<f64> = (model.sheets.iter())
        .filter(|s| s.axis == 2 && s.net == 0)
        .map(|s| s.at)
        .collect();
    let mut v: [Vec<f64>; 3] = [0, 1, 2].map(|a| vec![model.lo[a], model.hi[a]]);
    for (c, r) in &vias {
        for a in 0..2 {
            v[a].push(c[a]);
            for r in r.iter().filter(|r| **r > 0.0) {
                v[a].extend([c[a] - r, c[a] + r]);
            }
        }
    }
    for s in &model.sheets {
        v[2].push(s.at);
        // (A trace's sides; its end is under the pad.)
        v[1].extend(s.poly.iter().map(|p| p[1]));
    }
    // (Ports flat on a layer: cut out whole, or they do not touch.)
    for l in model.lumped.iter().filter(|l| l.axis == 2) {
        for (v, (lo, hi)) in v.iter_mut().zip(l.lo.iter().zip(&l.hi)) {
            v.extend([*lo, *hi]);
        }
    }
    // (And those that stand at a trace's end.)
    for l in model.lumped.iter().filter(|l| l.axis == 0) {
        v[0].push(l.z);
        v[1].extend([l.lo[0], l.hi[0]]);
        v[2].extend([l.lo[1], l.hi[1]]);
    }
    for s in &model.solids {
        match &s.shape {
            Shape::Box { lo, hi } => {
                if lo[2] > model.lo[2] && hi[2] < model.hi[2] || matches!(s.fill, Fill::Pec { .. })
                {
                    v[2].extend([lo[2], hi[2]]);
                } else {
                    v[2].extend([lo[2].max(model.lo[2]), hi[2].min(model.hi[2])]);
                }
            }
            Shape::Cyl { lo, hi, .. } | Shape::Prism { lo, hi, .. } => v[2].extend([*lo, *hi]),
            Shape::Loft { .. } => {}
        }
    }
    let er = (model.solids.iter())
        .map(|s| match s.fill {
            Fill::Dielectric { er, .. } => er,
            _ => 1.0,
        })
        .fold(1.0, f64::max);
    let step = 299_792_458.0 / (ghz * 1e9) / er.sqrt() / 6.0;
    let lines = |mut v: Vec<f64>, near: f64, hold: &[f64]| {
        // (Of two that nearly meet the trace's side or the box's stays.)
        let held = |x: f64| hold.iter().any(|h| (h - x).abs() < 1e-9);
        v.sort_by(f64::total_cmp);
        v.dedup_by(|b, a| {
            let one = *b - *a < near && (!held(*a) || !held(*b) || *b - *a < 1e-9);
            if one && held(*b) {
                *a = *b;
            }
            one
        });
        // Halved until no gap is over 3.5 times one beside it.
        loop {
            let gap = |i: usize| v[i + 1] - v[i];
            let wide = (0..v.len() - 1).find(|&i| {
                let mut most = step;
                if i > 0 {
                    most = most.min(3.5 * gap(i - 1));
                }
                if i + 2 < v.len() {
                    most = most.min(3.5 * gap(i + 1));
                }
                gap(i) > most * 1.001
            });
            let Some(i) = wide else {
                return v;
            };
            v.insert(i + 1, (v[i] + v[i + 1]) / 2.0);
        }
    };
    let small = vias.iter().map(|v| v.1[0]).fold(1.0, f64::min);
    let [x, y, z] = v;
    let sides: Vec<f64> = (model.sheets.iter())
        .flat_map(|s| s.poly.iter().map(|p| p[1]))
        .chain([model.lo[1], model.hi[1]])
        .collect();
    let levels: Vec<f64> = (model.sheets.iter().filter(|s| s.axis == 2))
        .map(|s| s.at)
        // (Both faces: as a sheet, 0.6 mil copper read 57 ohm for 52.)
        .chain(
            (model.solids.iter()).flat_map(|s| match (&s.fill, &s.shape) {
                (Fill::Pec { .. }, Shape::Box { lo, hi }) => vec![lo[2], hi[2]],
                _ => Vec::new(),
            }),
        )
        .chain([model.lo[2], model.hi[2]])
        .collect();
    let (x, y, z) = (
        lines(x, 0.2 * small, &[model.lo[0], model.hi[0]]),
        lines(y, 0.2 * small, &sides),
        // (By the layers, not the hole: a wide one's fifth is more than the
        // copper is thick, and a trace met the plane beside it.)
        // (And the copper's own levels stay: of 0.6 mil copper the underside
        // was kept, and the trace at its top had no mesh to be on.)
        lines(z, 0.2 * small.min(4.0 * MIL), &levels),
    );
    crate::fem3d::grid_warped(&x, &y, &z, |p| {
        // A port keeps its straight sides.
        if (model.lumped.iter()).any(|l| l.axis == 2 && l.holds(p, 1e-9)) {
            return p;
        }
        let on_plane = planes.iter().any(|z| (z - p[2]).abs() < 1e-9);
        for (c, [barrel, pad, anti]) in &vias {
            let d = [p[0] - c[0], p[1] - c[1]];
            let s = d[0].abs().max(d[1].abs());
            let r = d[0].hypot(d[1]);
            // Round out to there, square again a little further out.
            let (round, end) = if *anti > 0.0 && on_plane {
                (*anti, 1.2 * anti)
            } else if *anti > 0.0 {
                (pad.max(*barrel), *anti)
            } else {
                (*barrel, 2.0 * barrel)
            };
            if r < 1e-12 || s >= end {
                continue;
            }
            let k = if s <= round + 1e-9 {
                1.0
            } else {
                (end - s) / (end - round)
            };
            let to = k * s / r + 1.0 - k;
            return [c[0] + d[0] * to, c[1] + d[1] * to, p[2]];
        }
        p
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Thin copper's own level is in the start mesh, whatever lies beside it.
    #[test]
    fn a_mesh_keeps_every_copper_level() {
        let st = crate::newdoc::stackup(8, 62.0);
        let mut st = st;
        for l in &mut st.layers {
            if l.kind == crate::LayerKind::Copper {
                l.thickness = crate::Length::from_mil(0.6);
            }
        }
        let mut v = ViaSetup::new(2, 7);
        (v.drill, v.pad, v.antipad) = (8.0, 18.0, 33.0);
        let m = crate::fem3d::via_near(&st, &v, None).unwrap();
        let g = mesh(&m, 10.0);
        for s in m.sheets.iter().filter(|s| s.axis == 2) {
            assert!(
                g.nodes.iter().any(|n| (n[2] - s.at).abs() < 1e-9),
                "no nodes at {:.3} mil",
                s.at / MIL
            );
        }
    }

    /// The grid's solve of a via on a stack-up (STACK=file.txt) beside this.
    #[test]
    #[ignore = "minutes of 3D"]
    fn against_the_grid() {
        let g = |k: &str, d: f64| std::env::var(k).map_or(d, |v| v.parse().unwrap());
        let st = match std::env::var("STACK") {
            Ok(p) => crate::stackfile::parse(&std::fs::read_to_string(p).unwrap()).unwrap(),
            Err(_) => crate::newdoc::stackup(8, 62.0),
        };
        let mut v = ViaSetup::new(g("FROM", 0.0) as u8, g("TO", 7.0) as u8);
        (v.drill, v.pad, v.antipad) = (g("DRILL", 10.0), g("PAD", 20.0), g("ANTIPAD", 30.0));
        v.pair = Some(g("PAIR", 40.0)).filter(|p| *p > 0.0);
        v.antipad_oval = g("OVAL", 0.0) > 0.0;
        v.cell = g("CELL", 0.0);
        v.conformal = g("CONF", 1.0) > 0.0;
        (v.fmax_ghz, v.points) = (20.0, 40);
        v.returns = g("RETURNS", 2.0) as usize;
        let f = Field::new(&st, &v, None).unwrap();
        println!("quickly {:.1} ohm", impedance(&st, &v).unwrap());
        let clock = std::time::Instant::now();
        let z = impedance_in_3d(&st, &v, g("ORDER", 1.0) as usize, |l| {
            println!("  {l}");
            true
        });
        println!("3D {z:?} ohm, {:.0} s", clock.elapsed().as_secs_f64());
        if g("GRID", 1.0) == 0.0 {
            return;
        }
        let r = fdtd::solve(&st, &v).unwrap();
        println!("grid {:?} ohm, {} cells, {:?}", r.z_via, r.cells, r.notes);
        for (i, g) in r.f.iter().enumerate().step_by(4) {
            let a = f.at(*g).s;
            println!(
                "{g:5.1} GHz  S11 {:7.3} {:6.1} grid {:7.3} {:6.1}  S21 {:6.1} grid {:6.1} deg",
                a[0][0].norm(),
                a[0][0].arg().to_degrees(),
                r.s11[i].abs(),
                r.s11[i].deg(),
                a[1][0].arg().to_degrees(),
                r.s21[i].deg()
            );
        }
    }

    /// The impedance told goes the way it should, and the antipad found for
    /// one gives it.
    #[test]
    fn an_antipad_for_an_impedance() {
        let st = crate::newdoc::stackup(8, 62.0);
        for pair in [None, Some(40.0)] {
            let mut v = ViaSetup::new(0, 7);
            v.pair = pair;
            let z = |a: f64| {
                let mut v = v.clone();
                v.antipad = a;
                impedance(&st, &v).unwrap()
            };
            assert!(z(26.0) < z(34.0), "{} {}", z(26.0), z(34.0));
            let want = z(30.0);
            let a = antipad_for(&st, &v, want, 3.0, 36.0).unwrap();
            assert!((a - 30.0).abs() < 0.1, "{a}");
            // A shorter barrel has no stub to hold it down.
            v.to = 2;
            let whole = impedance(&st, &v).unwrap();
            v.barrel = Some((0, 2));
            assert!(impedance(&st, &v).unwrap() > whole);
        }
    }

    fn db(v: c64) -> f64 {
        20.0 * v.norm().max(1e-9).log10()
    }

    /// Prints the model beside the 3D solver: N= TO= PAIR= AWAY= ANTI=...
    #[test]
    #[ignore]
    fn against_3d() {
        let g = |k: &str, d: f64| std::env::var(k).map_or(d, |v| v.parse().unwrap());
        let st = match std::env::var("STACK") {
            Ok(p) => crate::stackfile::parse(&std::fs::read_to_string(p).unwrap()).unwrap(),
            Err(_) => crate::newdoc::stackup(g("N", 6.0) as u8, 62.0),
        };
        let mut v = ViaSetup::new(g("FROM", 0.0) as u8, g("TO", 5.0) as u8);
        let p = g("PAIR", 0.0);
        v.pair = (p > 0.0).then_some(p);
        v.returns = g("RET", 2.0) as usize;
        v.antipad = g("ANTI", 30.0);
        v.drill = g("DRILL", 8.0);
        v.pad = g("PAD", 18.0);
        v.return_dist = g("RD", 30.0);
        if g("LL", 0.0) > 0.0 {
            v.metal_loss = false;
        }
        let away = g("AWAY", 0.0);
        let near = (away > 0.0).then(|| Near {
            away,
            along: 0.0,
            fence: g("FENCE", 0.0) as usize,
            beside: run_in_3d(&st, &v).unwrap(),
        });
        let f = Field::new(&st, &v, near.as_ref()).unwrap();
        println!("{:?}", f.site());
        println!(
            "caps pF {:?} outer nH {:?} h mm {:?}",
            f.caps.iter().map(|c| c.1 * 1e12).collect::<Vec<_>>(),
            f.outer.iter().map(|c| c.2 * 1e9).collect::<Vec<_>>(),
            f.cavities.iter().map(|c| c.h * 1e3).collect::<Vec<_>>()
        );
        let m = crate::fem3d::via_near(&st, &v, near.as_ref()).unwrap();
        let start = mesh(&m, 20.0);
        println!("start {} tetrahedra", start.tets.len());
        let set = crate::fem3d::Setup {
            start: Some(start),
            f_adapt: 10.0,
            sweep: (1..=2).map(|i| 5.0 * i as f64).collect(),
            max_unknowns: g("UN", 250e3) as usize,
            max_passes: g("PASSES", 12.0) as usize,
            z_ref: Some(if p > 0.0 { 100.0 } else { 50.0 }),
            order: g("ORDER", 2.0) as usize,
            delta_s: 0.01,
            ..Default::default()
        };
        let s = crate::fem3d::solve(&m, &set, |l| {
            if l.contains("pass") || l.contains("metal") {
                println!("{l}");
            }
            true
        })
        .unwrap();
        let np = m.ports.len();
        for (f_, s) in s.f.iter().zip(&s.s) {
            let q = f.at(*f_);
            print!("{f_:5.1}");
            for (n, i) in [("S11", 0), ("S21", 1), ("S31", 2), ("S41", 3)]
                .iter()
                .take(np)
            {
                print!("  {n} {:7.2} {:7.2}", db(q.s[*i][0]), db(s[i * np]));
            }
            let a = |v: c64| v.im.atan2(v.re).to_degrees();
            println!("  phase {:6.1} {:6.1}", a(q.s[1][0]), a(s[np]));
            // Series and shunt of the pi between its ends.
            for (s11, s21) in [(q.s[0][0], q.s[1][0]), (s[0], s[np])] {
                let one = c(1.0, 0.0);
                let (e, o) = (s11 + s21, s11 - s21);
                let (ye, yo) = ((one - e) / (one + e), (one - o) / (one + o));
                let w = 2.0 * PI * f_ * 1e9;
                let zs = c(2.0, 0.0) / (yo - ye) * c(Z0, 0.0);
                let y = ye * c(2.0 / Z0, 0.0);
                println!(
                    "      L {:.3} nH R {:.2}  C {:.3} pF G {:.5}",
                    zs.im / w * 1e9,
                    zs.re,
                    y.im / w * 1e12,
                    y.re
                );
            }
        }
    }

    /// A design, and what the 3D solver said of three vias (10 GHz).
    #[test]
    fn as_in_3d() {
        let st = crate::newdoc::stackup(6, 62.0);
        for (to, pair, away, s) in [
            (5, None, 80.0, [-15.9, -35.9, -32.6]),
            (5, Some(36.0), 0.0, [-22.2, 0.0, 0.0]),
            (2, None, 0.0, [-18.7, 0.0, 0.0]),
        ] {
            let mut v = ViaSetup::new(0, to);
            v.pair = pair;
            let near = (away > 0.0).then_some(Near {
                away,
                along: 0.0,
                fence: 0,
                beside: run_in_3d(&st, &v).unwrap(),
            });
            let a = Field::new(&st, &v, near.as_ref()).unwrap().at(10.0);
            assert!((db(a.s[0][0]) - s[0]).abs() < 2.5, "{to} {pair:?}");
            if away > 0.0 {
                assert!((db(a.s[2][0]) - s[1]).abs() < 4.0);
                assert!((db(a.s[3][0]) - s[2]).abs() < 4.0);
            }
        }
    }

    /// Two vias 42 mil apart with ground between: what is heard goes from
    /// trace to trace. Without the traces it read -56 dB, in 3D -34. (The
    /// 3D model's traces are sheets at the copper's top, 5.9 mil up instead
    /// of 4.5, which alone couples some 3.5 dB more.)
    #[test]
    fn traces_are_heard_too() {
        let st = crate::newdoc::stackup(6, 62.0);
        let mut v = ViaSetup::new(0, 5);
        (v.antipad, v.returns, v.return_dist) = (28.0, 4, 23.0);
        let mut near = Near {
            away: 42.0,
            along: 0.0,
            fence: 3,
            beside: run_in_3d(&st, &v).unwrap(),
        };
        let f = Field::new(&st, &v, Some(&near)).unwrap();
        for (g, far) in [(5.0, -39.0), (10.0, -34.2), (15.0, -31.1)] {
            let is = db(f.at(g).s[3][0]);
            assert!((is - far).abs() < 7.0, "{g} GHz: {is}");
        }
        near.beside = 0.0;
        let f = Field::new(&st, &v, Some(&near)).unwrap();
        assert!(db(f.at(10.0).s[3][0]) < -50.0);
    }

    #[test]
    fn a_design_isolates() {
        let st = crate::newdoc::stackup(6, 62.0);
        let mut b = ViaSetup::new(0, 5);
        b.pair = Some(40.0);
        let mut w = Want::new(b);
        w.ghz = 8.0;
        let d = design(&st, &w, &|| true).unwrap();
        assert!(d.worst.back < -20.0, "{:?}", d.worst);
        assert!(d.worst.common < -100.0, "balanced: {:?}", d.worst);
        // Further away is quieter, and so are ground vias in between.
        let h = |s: &Spacing| s.heard[0].1;
        assert!(h(d.near.last().unwrap()) < h(&d.near[0]) - 6.0);
        let far = &d.near[d.near.len() - 3];
        assert!(far.heard.last().unwrap().1 < h(far) - 1.0);
    }

    /// Energy: no more comes out than goes in; without loss and nowhere to
    /// spread to (ground vias close by), nearly all of it.
    #[test]
    fn nothing_from_nothing() {
        let st = crate::newdoc::stackup(4, 62.0);
        let near = Near {
            away: 90.0,
            along: 10.0,
            fence: 1,
            beside: 50.0,
        };
        let f = Field::new(&st, &ViaSetup::new(0, 3), Some(&near)).unwrap();
        for g in [1.0, 5.0, 12.0, 25.0] {
            let a = f.at(g);
            let p: f64 = (0..4).map(|i| a.s[i][0].norm_sqr()).sum();
            assert!(p < 1.0 && (g > 2.0 || p > 0.98), "{g} {p}");
            assert!((a.s[2][1] - a.s[1][2]).norm() < 1e-9);
        }
    }
}
