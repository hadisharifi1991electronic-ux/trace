//! Quad-ridged horns: a square horn with a tapered ridge on each wall, fed
//! by a pin across the gap between two of them (the other two serve the
//! other polarisation), a short cavity behind.
//!
//! The quick answer: each cross-section's lowest mode (its cutoff, and its
//! impedance by the voltage across the gap) by finite elements; the flare
//! as a line whose two change along it; the cavity by all the modes of its
//! empty square guide. The full-wave solver gets a mesh with every side of
//! wall and ridge on its nodes, a quarter of the horn for S11, half of it
//! for the gain.

use crate::fem3d::{Fill, Mesh, Model, Shape, Solid};
use faer::prelude::*;
use faer::{c64, Mat};
use std::f64::consts::PI;

const MM: f64 = 1e-3;
/// Light, mm GHz.
const C: f64 = 299.792_458;
const Z_AIR: f64 = 376.730_313;

fn c(re: f64, im: f64) -> c64 {
    c64::new(re, im)
}

fn size(z: c64) -> f64 {
    z.re.hypot(z.im)
}

/// What is wanted, mm and GHz.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ask {
    pub lo: f64,
    pub hi: f64,
    pub z0: f64,
    /// The mouth inside, side to side, and the horn from the cavity's end to
    /// it. 0: half a wave at the band's low end, both.
    pub side: f64,
    pub long: f64,
    /// A ridge's thickness, and its flat tip's (the rest cut at 45°).
    pub ridge: f64,
    pub tip: f64,
    /// The walls' thickness.
    pub wall: f64,
    /// Absorber on the cavity's back wall, mm of it (0: none): what stays in
    /// the cavity above its cutoff then dies there. Its permittivity and loss
    /// tangent.
    pub foam: f64,
    pub foam_er: f64,
    pub foam_tand: f64,
    /// Fed as it is built: a 0.085 inch semi-rigid coax through one ridge,
    /// its wire across the gap into the other. Without: an ideal port there.
    pub coax: bool,
}

/// 0.085 inch semi-rigid coax, mm: its wire's, its PTFE's and its copper's
/// radius.
pub const COAX: [f64; 3] = [0.255, 0.84, 1.105];
/// Its PTFE.
const COAX_ER: f64 = 2.04;
/// As squares with the same field (half a side over the radius, the wire
/// from outside and the bore from inside): the solver's start has them on
/// its nodes.
const SQUARE: [f64; 2] = [1.0 / 1.180, 1.0 / 1.079];
/// Metal round it, mm: to the ridge's end, and to where the ridges open.
const ROUND_IT: [f64; 2] = [0.5, 0.2];

impl Default for Ask {
    fn default() -> Ask {
        Ask {
            lo: 0.3,
            hi: 6.0,
            z0: 50.0,
            side: 0.0,
            long: 0.0,
            ridge: 8.0,
            tip: 1.2,
            wall: 2.0,
            foam: 0.0,
            foam_er: 2.0,
            foam_tand: 1.0,
            coax: false,
        }
    }
}

/// What the search sets, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dials {
    /// Between two ridges' tips at the feed.
    pub gap: f64,
    /// The cavity: its side (the horn's at the feed too) and depth.
    pub throat: f64,
    pub depth: f64,
    /// The pin from the ridges' ends.
    pub feed: f64,
    /// How the ridges open: exp(`rate`) times as steep at the mouth, less a
    /// share `line` of a straight line.
    pub rate: f64,
    pub line: f64,
}

#[derive(Clone, Debug)]
pub struct Made {
    /// With `side` and `long` filled in.
    pub ask: Ask,
    pub dials: Dials,
}

/// One frequency, from the quick calculation.
#[derive(Clone, Copy, Debug)]
pub struct At {
    pub f: f64,
    pub s11: c64,
}

impl At {
    pub fn vswr(&self) -> f64 {
        let g = size(self.s11).min(0.999_999);
        (1.0 + g) / (1.0 - g)
    }
    pub fn s11_db(&self) -> f64 {
        20.0 * size(self.s11).max(1e-9).log10()
    }
}

/// What lies where in the cross-section.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Air,
    Ridge,
    /// The wall, or the open behind it.
    Out,
}

/// Cells along the parts of a quarter of the cross-section.
#[derive(Clone, Copy)]
struct Fine {
    /// Lines across the tips and ridges at a square coax's wire and bore
    /// (three cells there, whatever `tip` says).
    coax: bool,
    /// Half the tip, the gap's corner (even), the 45° cut, on to the wall.
    tip: usize,
    gap: usize,
    cut: usize,
    out: usize,
    /// From the wall to the box.
    far: usize,
}

/// A quarter of the cross-section in triangles, alike whatever the gap and
/// the horn's side are there.
struct Plan {
    fine: Fine,
    /// The block of each node and its place in it.
    nodes: Vec<(usize, usize, usize)>,
    tris: Vec<([usize; 3], Part)>,
}

/// One place along the horn, half sizes: horn, gap, tip, ridge, outside of
/// the wall, box.
#[derive(Clone, Copy, Debug)]
struct Cut {
    h: f64,
    g: f64,
    s: f64,
    t: f64,
    w: f64,
    b: f64,
}

/// Shares of the way, each step `q` times the last.
fn share(i: usize, n: usize, q: f64) -> f64 {
    if (q - 1.0).abs() < 1e-6 {
        return i as f64 / n as f64;
    }
    (q.powi(i as i32) - 1.0) / (q.powi(n as i32) - 1.0)
}

/// The cells between the ridges' 45 degree cuts are as thin as the cuts
/// where they start: half way across the air they widen by this share of
/// their distance from the axis, either way. (As thin all the way, and
/// moving 40 mm with each 10 mm along the mouth, they were slivers that
/// held a resonance of their own: VSWR 9 at 0.86 GHz on a 1.6 mm cut.)
const BOW: f64 = 0.15;
/// So with the strips from tip to tip: out in the horn the middle is this
/// share of the gap. (With a coax's lines drawn on to the mouth, cells 0.2 mm
/// wide and 20 mm long stood in the open air there with 600 times the field
/// of their neighbours: narrow spikes from 2 GHz on.)
const CORE: f64 = 0.3;

impl Plan {
    fn new(fine: Fine) -> Plan {
        let mut p = Plan {
            fine,
            nodes: Vec::new(),
            tris: Vec::new(),
        };
        // Any cut in general position tells which nodes are one.
        let cut = Cut {
            h: 100.0,
            g: 7.3,
            s: 2.1,
            t: 11.7,
            w: 103.0,
            b: 170.0,
        };
        let mut seen: std::collections::HashMap<(i64, i64), usize> = Default::default();
        let n = fine;
        let blocks = [
            (n.tip, n.tip, Part::Air),
            (n.gap, n.tip, Part::Air),
            (n.gap, n.tip, Part::Air),
            (n.gap, n.gap, Part::Air),
            (n.gap, n.cut, Part::Air),
            (n.gap, n.out, Part::Air),
            (n.cut + n.out, n.tip, Part::Ridge),
            (n.cut + n.out, n.tip, Part::Ridge),
            (2 * n.tip + n.gap, 1 + n.far, Part::Out),
        ];
        for (b, &(nu, nv, part)) in blocks.iter().enumerate() {
            // Block 3 is a triangle: u + v up to its side.
            let there = |i: usize, j: usize| b != 3 || i + j <= n.gap;
            let mut id = vec![usize::MAX; (nu + 1) * (nv + 1)];
            for j in 0..=nv {
                for i in 0..=nu {
                    if !there(i, j) {
                        continue;
                    }
                    let q = p.place((b, i, j), &cut);
                    let key = q.map(|v| (v * 1e6).round() as i64);
                    id[j * (nu + 1) + i] = *seen.entry((key[0], key[1])).or_insert_with(|| {
                        p.nodes.push((b, i, j));
                        p.nodes.len() - 1
                    });
                }
            }
            for j in 0..nv {
                for i in 0..nu {
                    let at = |i: usize, j: usize| id[j * (nu + 1) + i];
                    let of = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                    if of[0] == usize::MAX || of[1] == usize::MAX || of[3] == usize::MAX {
                        continue;
                    }
                    if of[2] == usize::MAX {
                        p.tris.push(([of[0], of[1], of[3]], part));
                        continue;
                    }
                    p.tris.push(([of[0], of[1], of[2]], part));
                    p.tris.push(([of[0], of[2], of[3]], part));
                }
            }
        }
        p
    }

    /// Where a node is at this cut.
    fn place(&self, (b, i, j): (usize, usize, usize), k: &Cut) -> [f64; 2] {
        let n = &self.fine;
        let Cut { h, g, s, t, .. } = *k;
        let cc = t - s;
        let mix = |a: [f64; 2], b: [f64; 2], t: f64| [0, 1].map(|k| a[k] + (b[k] - a[k]) * t);
        let of = |i: usize, n: usize| i as f64 / n as f64;
        // The middle's half width: the tip's between the ridges, a share of
        // the gap in the open horn.
        let m = s.max(CORE * g);
        // The wire's lines are wanted at the feed alone: even further on.
        let even = (2.0 * (m / s - 1.0)).min(1.0);
        let tip = |i: usize, half: f64| {
            let wire = match i {
                1 if n.coax => COAX[0] * SQUARE[0],
                2 if n.coax => COAX[1] * SQUARE[1],
                _ => return half * of(i, n.tip),
            };
            wire + (half * of(i, n.tip) - wire) * even
        };
        // Finer by the tip.
        let q = ((h - g) / (g + cc)).max(1.0).powf(1.0 / n.out as f64);
        // Along a ridge's side, from its tip to the wall.
        let side = |i: usize| {
            if i <= n.cut {
                mix([g, s], [g + cc, t], of(i, n.cut))
            } else {
                mix([g + cc, t], [h, t], share(i - n.cut, n.out, q))
            }
        };
        let turn = |p: [f64; 2]| [p[1], p[0]];
        // Round the horn's inside, a share of the corner's way.
        let round = |i: usize| {
            let m = n.gap / 2;
            if i <= m {
                mix([h, t], [h, h], of(i, m))
            } else {
                mix([h, h], [t, h], of(i - m, m))
            }
        };
        // (Inwards never as far as the middle.)
        let inner = BOW.min(0.5 * (1.0 - 2.0 * m / (g + s)).max(0.0));
        match b {
            0 => [tip(i, m), tip(j, m)],
            1 | 2 => {
                let u = of(i, n.gap);
                let p = [m + (g - m) * u, tip(j, m + (s - m) * u)];
                if b == 1 {
                    p
                } else {
                    turn(p)
                }
            }
            3 => {
                let out = 1.0 - inner * 4.0 * of(i, n.gap) * of(j, n.gap);
                let (u, v) = (of(i, n.gap), of(j, n.gap));
                [[u, v], [v, u]].map(|[u, v]| (m + (g - m) * u + (s - m) * v) * out)
            }
            4 => {
                let (a, z) = (side(j), turn(side(j)));
                let t = of(i, n.gap);
                let side = 2.0 * of(j, n.cut) - 1.0;
                let out = if side < 0.0 { inner } else { BOW } * 4.0 * t * (1.0 - t) * side;
                mix(a, z, t).map(|v| v * (1.0 + out))
            }
            5 => {
                let u = of(i, n.gap);
                let from = mix([g + cc, t], [t, g + cc], u);
                let from = from.map(|v| v * (1.0 + BOW * 4.0 * u * (1.0 - u)));
                mix(from, round(i), share(j, n.out, q))
            }
            6 | 7 => {
                let p = side(i);
                let p = [p[0], tip(j, p[1])];
                if b == 6 {
                    p
                } else {
                    turn(p)
                }
            }
            _ => {
                let p = if i <= n.tip {
                    [h, tip(i, t)]
                } else if i <= n.tip + n.gap {
                    round(i - n.tip)
                } else {
                    [tip(2 * n.tip + n.gap - i, t), h]
                };
                let far = match j {
                    0 => h,
                    1 => k.w,
                    _ => {
                        let q = ((k.b - k.w) / (0.2 * h + k.w - h))
                            .max(1.0)
                            .powf(1.0 / n.far as f64);
                        k.w + (k.b - k.w) * share(j - 1, n.far, q)
                    }
                };
                p.map(|v| v * far / h)
            }
        }
    }
}

/// The lowest mode at one cut.
struct Wave {
    /// Cutoff's wave number, 1/mm.
    kc: f64,
    /// Its impedance far over cutoff, by the voltage across the gap, ohm.
    z: f64,
    /// Across the whole gap; and the field of a quarter: where (mm), E, area,
    /// and H along the horn.
    volts: f64,
    field: Vec<([f64; 2], [f64; 2], f64, f64)>,
}

/// The one with its field from ridge to ridge, up. H along the horn is odd
/// about the middle plane the field runs in, even about the other.
fn wave(plan: &Plan, k: &Cut) -> Option<Wave> {
    let at: Vec<[f64; 2]> = plan.nodes.iter().map(|n| plan.place(*n, k)).collect();
    let tris: Vec<[usize; 3]> = (plan.tris.iter())
        .filter(|t| t.1 == Part::Air)
        .map(|t| t.0)
        .collect();
    let mut id = vec![usize::MAX; at.len()];
    let mut free = Vec::new();
    for n in tris.iter().flatten() {
        if id[*n] == usize::MAX && at[*n][0] > 1e-9 {
            id[*n] = free.len();
            free.push(*n);
        }
    }
    let n = free.len();
    let (mut kk, mut mm) = (Mat::<f64>::zeros(n, n), Mat::<f64>::zeros(n, n));
    let shape = |t: &[usize; 3]| {
        let p = t.map(|i| at[i]);
        let two =
            (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
        let g = [0, 1, 2].map(|i| {
            let (a, b) = (p[(i + 1) % 3], p[(i + 2) % 3]);
            [(a[1] - b[1]) / two, (b[0] - a[0]) / two]
        });
        (g, two.abs() / 2.0)
    };
    for t in &tris {
        let (g, a) = shape(t);
        for i in 0..3 {
            for j in 0..3 {
                let (r, q) = (id[t[i]], id[t[j]]);
                if r != usize::MAX && q != usize::MAX {
                    kk[(r, q)] += (g[i][0] * g[j][0] + g[i][1] * g[j][1]) * a;
                    mm[(r, q)] += a / if i == j { 6.0 } else { 12.0 };
                }
            }
        }
    }
    let lu = kk.partial_piv_lu();
    let mut x = Mat::<f64>::from_fn(n, 1, |i, _| at[free[i]][0]);
    let mut kc2 = 0.0;
    for _ in 0..60 {
        let b = &mm * &x;
        let y = lu.solve(&b);
        let (mut up, mut down) = (0.0, 0.0);
        let my = &mm * &y;
        for i in 0..n {
            up += y[(i, 0)] * b[(i, 0)];
            down += y[(i, 0)] * my[(i, 0)];
        }
        let new = up / down;
        let scale = 1.0 / down.sqrt();
        x = Mat::from_fn(n, 1, |i, _| y[(i, 0)] * scale);
        let done = (new - kc2).abs() < 1e-9 * new;
        kc2 = new;
        if done {
            break;
        }
    }
    if !(kc2 > 0.0 && kc2.is_finite()) {
        return None;
    }
    let psi = |n: usize| {
        if id[n] == usize::MAX {
            0.0
        } else {
            x[(id[n], 0)]
        }
    };
    // The voltage from what the nodes on the middle plane are held with:
    // far better than the field beside them.
    let (mut volts, mut power) = (0.0, 0.0);
    let mut field = Vec::new();
    for t in &tris {
        let (g, a) = shape(t);
        let d = [0, 1].map(|k| (0..3).map(|i| g[i][k] * psi(t[i])).sum::<f64>());
        power += (d[0] * d[0] + d[1] * d[1]) * a;
        for i in 0..3 {
            if at[t[i]][0] <= 1e-9 {
                volts += (g[i][0] * d[0] + g[i][1] * d[1]) * a;
                let m: f64 = (0..3)
                    .map(|j| psi(t[j]) * a / if i == j { 6.0 } else { 12.0 })
                    .sum();
                volts -= kc2 * m;
            }
        }
        let mid = [0, 1].map(|k| t.iter().map(|n| at[*n][k]).sum::<f64>() / 3.0);
        let h = t.iter().map(|n| psi(*n)).sum::<f64>() / 3.0;
        field.push((mid, [-d[1], d[0]], a, h));
    }
    // (The nodes' share is -dpsi/dx: the field, turned.)
    Some(Wave {
        kc: kc2.sqrt(),
        z: Z_AIR * volts * volts / power,
        volts: 2.0 * volts.abs(),
        field,
    })
}

/// The cavity seen from the ridges' ends, by the empty guide's modes: each
/// one's cutoff, whether its E lies across, and how much of it is driven.
struct Back {
    modes: Vec<(f64, bool, f64)>,
    depth: f64,
    /// Loss tangent of what fills it.
    lost: f64,
}

impl Back {
    fn new(w: &Wave, throat: f64, depth: f64, gap: f64) -> Back {
        let most = ((3.0 * throat / gap) as usize).clamp(8, 60);
        let wave = |m: usize| m as f64 * PI / throat;
        let trig = |f: fn(f64) -> f64, k: usize, step: usize, first: usize| -> Vec<Vec<f64>> {
            (0..most)
                .map(|m| {
                    (w.field.iter())
                        .map(|q| f(wave(first + step * m) * q.0[k]))
                        .collect()
                })
                .collect()
        };
        let (sx, cx) = (trig(f64::sin, 0, 2, 1), trig(f64::cos, 0, 2, 1));
        let (sy, cy) = (trig(f64::sin, 1, 2, 0), trig(f64::cos, 1, 2, 0));
        let mut modes = Vec::new();
        for m in 0..most {
            for n in 0..most {
                let (kx, ky) = (wave(2 * m + 1), wave(2 * n));
                let (mut ss, mut cc, mut te) = (0.0, 0.0, 0.0);
                for (i, (_, e, a, h)) in w.field.iter().enumerate() {
                    ss += 4.0 * a * e[0] * sx[m][i] * sy[n][i];
                    cc += 4.0 * a * e[1] * cx[m][i] * cy[n][i];
                    // (Its own equation turns the overlap of two E into one
                    // of two H. By E itself, what the cells do to a field
                    // without curl shorts the ridges.)
                    te += 4.0 * a * h * w.kc * w.kc * sx[m][i] * cy[n][i];
                }
                let kc = kx.hypot(ky);
                let norm = kc * kc * throat * throat / if n == 0 { 2.0 } else { 4.0 };
                let v = w.volts * w.volts;
                modes.push((kc, true, te * te / norm / v));
                if n > 0 {
                    let tm = ky * cc - kx * ss;
                    modes.push((kc, false, tm * tm / norm / v));
                }
            }
        }
        Back {
            modes,
            depth,
            lost: LOST,
        }
    }

    fn y(&self, f: f64) -> c64 {
        let k = 2.0 * PI * f / C;
        let mut y = c(0.0, 0.0);
        for &(kc, te, by) in &self.modes {
            // (Lossy over cutoff: what these waves lose to the horn's own.)
            let over = (k * k - kc * kc).max(0.0);
            let d = c(kc * kc - k * k, self.lost * over + 0.03 * k * k);
            // gamma coth(gamma l), and the same over gamma squared.
            let g = d.sqrt();
            let (e, n) = ((g * self.depth).exp(), (g * -self.depth).exp());
            let gc = if g.re * self.depth > 30.0 {
                g
            } else {
                g * (e + n) / (e - n)
            };
            y += if te {
                gc * c(0.0, -by / (k * Z_AIR))
            } else {
                gc / d * c(0.0, by * k / Z_AIR)
            };
        }
        y
    }
}

/// The horn as a line: where, cutoff, impedance.
pub struct Line {
    at: Vec<(f64, f64, f64)>,
    back: Back,
    feed: f64,
    z0: f64,
    /// The pin's inductance, nH.
    pin: f64,
    /// The mouth: the open air's conductance times this, its susceptance (at
    /// the mouth's cutoff, less above), and how much further on it is, mm.
    mouth: [f64; 3],
}

/// Fitted to the 3D solver on a horn for 0.3 to 6 GHz (`fit`).
const LOST: f64 = 1.4;
const PIN: f64 = 0.16;
const MOUTH: [f64; 3] = [0.76, 0.14, 0.02];

impl Line {
    fn look(&self, z: f64) -> (f64, f64) {
        let v = &self.at;
        let i = v.partition_point(|p| p.0 < z).clamp(1, v.len() - 1);
        let (a, b) = (v[i - 1], v[i]);
        let t = ((z - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
        (a.1 * (b.1 / a.1).powf(t), a.2 * (b.2 / a.2).powf(t))
    }

    /// Admittance `y` seen through a piece `l` long.
    fn through(&self, y: c64, z: f64, l: f64, f: f64) -> c64 {
        let (kc, zi) = self.look(z);
        let k = 2.0 * PI * f / C;
        // The root that dies out below cutoff.
        let r = c(1.0 - (kc / k).powi(2), -1e-6).sqrt();
        let r = if r.im > 0.0 { -r } else { r };
        let y0 = r / zi;
        let a = r * (k * l);
        // tan of a complex angle.
        let (e, g) = (c(0.0, 1.0) * a, c(0.0, -1.0) * a);
        let (e, g) = (e.exp(), g.exp());
        let tan = (e - g) / (c(0.0, 1.0) * (e + g));
        let j = c(0.0, 1.0);
        y0 * (y + j * y0 * tan) / (y0 + j * y * tan)
    }

    pub fn at(&self, f: f64) -> At {
        let long = self.at[self.at.len() - 1].0;
        // At the mouth the wave meets the open air's 377 ohm.
        let (_, kc, zi) = self.at[self.at.len() - 1];
        let [g, b, past] = self.mouth;
        let mut y = c(g, b * kc * C / (2.0 * PI * f)) / zi;
        y = self.through(y, long, past, f);
        let mut z = long;
        while z > self.feed + 1e-9 {
            // Pieces short beside the wave, and beside how the gap grows.
            let step = (C / f / 40.0)
                .min(0.02 * long + 0.05 * z)
                .min(z - self.feed);
            y = self.through(y, z - step / 2.0, step, f);
            z -= step;
        }
        let back = self.through(self.back.y(f), self.feed / 2.0, self.feed, f);
        let z = c(1.0, 0.0) / (y + back) + c(0.0, 2.0 * PI * f * self.pin);
        let z0 = c(self.z0, 0.0);
        At {
            f,
            s11: (z - z0) / (z + z0),
        }
    }
}

const COARSE: Fine = Fine {
    coax: false,
    tip: 2,
    gap: 6,
    cut: 5,
    out: 10,
    far: 0,
};

impl Made {
    /// Half the gap between two ridges, `z` from the cavity's end.
    pub fn half_gap(&self, z: f64) -> f64 {
        let (a, d) = (&self.ask, &self.dials);
        let from = d.gap / 2.0;
        // At the mouth a hair of ridge is left on the wall.
        let to = a.side / 2.0 - (a.ridge - a.tip) / 2.0 - 1.0;
        let flat = self.landing();
        let x = ((z - flat) / (a.long - flat)).clamp(0.0, 1.0);
        let e = ((d.rate * x).exp() - 1.0) / (d.rate.exp() - 1.0);
        from + (to - from) * ((1.0 - d.line) * e + d.line * x)
    }

    /// So far the ridges stay as they are at the feed, mm: coax wants a
    /// flat place.
    fn landing(&self) -> f64 {
        if self.ask.coax {
            self.dials.feed + self.apart() + COAX[2] + ROUND_IT[1]
        } else {
            0.0
        }
    }

    pub fn half_side(&self, z: f64) -> f64 {
        let x = (z / self.ask.long).clamp(0.0, 1.0);
        (self.dials.throat + (self.ask.side - self.dials.throat) * x) / 2.0
    }

    fn cut(&self, z: f64, out: f64) -> Cut {
        let a = &self.ask;
        Cut {
            h: self.half_side(z),
            g: self.half_gap(z),
            s: a.tip / 2.0,
            t: a.ridge / 2.0,
            w: self.half_side(z) + a.wall,
            b: out,
        }
    }

    pub fn line(&self) -> Option<Line> {
        self.line_on(&Plan::new(COARSE))
    }

    fn line_on(&self, plan: &Plan) -> Option<Line> {
        let long = self.ask.long;
        let mut at = Vec::new();
        let mut first = None;
        const N: usize = 14;
        for i in 0..=N {
            let z = long * (i as f64 / N as f64).powf(1.3);
            let w = wave(plan, &self.cut(z, 0.0))?;
            at.push((z, w.kc, w.z));
            first.get_or_insert(w);
        }
        let d = &self.dials;
        Some(Line {
            at,
            back: Back::new(&first?, d.throat, d.depth, d.gap),
            feed: d.feed,
            z0: self.ask.z0,
            pin: {
                let l = 2.0 * self.half_gap(d.feed);
                // (A round wire as the strip of twice its width.)
                let wide = if self.ask.coax {
                    4.0 * COAX[0]
                } else {
                    self.ask.tip
                };
                0.2 * l * ((4.0 * l / wide).ln() + PIN).max(0.2)
            },
            mouth: [MOUTH[0], MOUTH[1], MOUTH[2] * self.ask.side],
        })
    }

    pub fn band(&self, n: usize) -> Vec<f64> {
        let a = &self.ask;
        (0..n)
            .map(|i| a.lo * (a.hi / a.lo).powf(i as f64 / (n - 1) as f64))
            .collect()
    }

    pub fn sweep(&self, n: usize) -> Vec<At> {
        let Some(l) = self.line() else {
            return Vec::new();
        };
        self.band(n).into_iter().map(|f| l.at(f)).collect()
    }
}

/// How much of the horn a model holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Share {
    /// x and y over 0: between a magnetic and a conducting wall. One port.
    Quarter,
    /// x over 0. Its port reads twice the ohms.
    Half,
    /// All of it, both polarisations: for HFSS and for looking at.
    Whole,
}

/// Ahead of the horn, from the 3D solver.
#[derive(Clone, Copy, Debug)]
pub struct Gain {
    pub f: f64,
    /// dBi.
    pub gain: f64,
    /// 3 dB widths in the field's plane and square to it, degrees.
    pub beam: [Option<f64>; 2],
}

/// What the 3D solver says of the match.
#[derive(Clone, Debug, Default)]
pub struct Solved {
    pub s11: Vec<(f64, c64)>,
    pub moved: f64,
}

impl Made {
    /// The outlines along the ridges: closer where they open fast.
    fn stations(&self) -> Vec<f64> {
        let long = self.ask.long;
        // Even along the ridge's own edge: near the mouth it goes four
        // times as fast across as along.
        const N: usize = 30;
        const M: usize = 2000;
        let at = |i: usize| long * i as f64 / M as f64;
        let mut way = vec![0.0];
        for i in 1..=M {
            let up = self.half_gap(at(i)) - self.half_gap(at(i - 1));
            way.push(way[i - 1] + up.hypot(at(1)));
        }
        let mut v: Vec<f64> = (0..=N)
            .map(|k| {
                let to = way[M] * k as f64 / N as f64;
                at(way.partition_point(|w| *w < to - 1e-9).min(M))
            })
            .collect();
        v.insert(1, self.dials.feed);
        if self.ask.coax {
            v.push(self.landing());
        }
        v.sort_by(f64::total_cmp);
        v.dedup_by(|a, b| (*a - *b).abs() < 0.2);
        v
    }

    /// From station to station the ridges go straight.
    fn drawn(&self, z: f64, of: &[f64]) -> f64 {
        let i = of.partition_point(|s| *s < z).clamp(1, of.len() - 1);
        let (a, b) = (of[i - 1], of[i]);
        let t = ((z - a) / (b - a)).clamp(0.0, 1.0);
        self.half_gap(a) * (1.0 - t) + self.half_gap(b) * t
    }

    /// The model with air for frequencies from `from` GHz up.
    pub fn model(&self, share: Share, from: f64) -> Model {
        use crate::fem3d::{Lumped, Wall};
        let (a, d) = (&self.ask, &self.dials);
        let (s, t, w) = (a.tip / 2.0, a.ridge / 2.0, a.wall);
        let metal = |shape| Solid {
            shape,
            fill: Fill::Pec { net: 1 },
        };
        // Turned about the axis by quarters.
        let turned = |r: &[[f64; 2]], q: usize| -> Vec<[f64; 2]> {
            (r.iter())
                .map(|p| {
                    let p = [p[0] * MM, p[1] * MM];
                    [[p[0], p[1]], [-p[1], p[0]], [-p[0], -p[1]], [p[1], -p[0]]][q]
                })
                .collect()
        };
        // Off at the symmetry planes (alike in all of a loft's outlines).
        let cut = |mut r: Vec<[f64; 2]>| {
            let sides: &[usize] = match share {
                Share::Quarter => &[0, 1],
                Share::Half => &[0],
                Share::Whole => &[],
            };
            for &k in sides {
                let mut o = Vec::new();
                for (i, p) in r.iter().enumerate() {
                    let q = r[(i + 1) % r.len()];
                    if p[k] >= 0.0 {
                        o.push(*p);
                    }
                    if (p[k] > 0.0 && q[k] < 0.0) || (p[k] < 0.0 && q[k] > 0.0) {
                        let t = p[k] / (p[k] - q[k]);
                        let mut m = [0, 1].map(|j| p[j] + (q[j] - p[j]) * t);
                        m[k] = 0.0;
                        o.push(m);
                    }
                }
                r = o;
            }
            r
        };
        // Which of the four are in this share (0: at +x, 1: +y, 2: -x, 3: -y).
        let there: &[usize] = match share {
            Share::Quarter => &[0, 1],
            Share::Half => &[0, 1, 3],
            Share::Whole => &[0, 1, 2, 3],
        };
        let mut solids = Vec::new();
        // (First: the walls win where they meet.)
        let foam = self.foam();
        if foam > 0.0 {
            let h = self.half_side(0.0);
            let lo = [share == Share::Whole, share != Share::Quarter];
            let lo = lo.map(|whole| if whole { -h * MM } else { 0.0 });
            solids.push(Solid {
                shape: Shape::Box {
                    lo: [lo[0], lo[1], -d.depth * MM],
                    hi: [h * MM, h * MM, (foam - d.depth) * MM],
                },
                fill: Fill::Dielectric {
                    er: a.foam_er,
                    tand: a.foam_tand,
                },
            });
        }
        for &q in there {
            let wall = |h: f64| turned(&[[h, -h], [h + w, -h - w], [h + w, h + w], [h, h]], q);
            // With the ridges' own stations: rounded alike in a script, their
            // backs then lie on it.
            let mut rings = vec![(-d.depth * MM, cut(wall(self.half_side(0.0))))];
            for z in self.stations() {
                rings.push((z * MM, cut(wall(self.half_side(z)))));
            }
            solids.push(metal(Shape::Loft { axis: 2, rings }));
            let ridge = |z: f64| {
                let (g, h) = (self.half_gap(z), self.half_side(z));
                let c = t - s;
                turned(
                    &[[g, -s], [g + c, -t], [h, -t], [h, t], [g + c, t], [g, s]],
                    q,
                )
            };
            solids.push(metal(Shape::Loft {
                axis: 2,
                rings: (self.stations().iter())
                    .map(|z| (z * MM, cut(ridge(*z))))
                    .collect(),
            }));
        }
        let e = self.half_side(0.0) + w;
        solids.push(metal(Shape::Box {
            lo: [
                if share == Share::Whole { -e } else { 0.0 } * MM,
                if share == Share::Quarter { 0.0 } else { -e } * MM,
                (-d.depth - w) * MM,
            ],
            hi: [e * MM, e * MM, -d.depth * MM],
        }));
        let g = self.half_gap(d.feed);
        let air = 0.25 * C / from;
        let b = self.half_side(a.long) + w + air;
        let port = |name: &str, lo: [f64; 2], hi: [f64; 2], z: f64, dir: usize, r: f64| Lumped {
            name: name.into(),
            axis: 2,
            z: z * MM,
            lo: lo.map(|v| v * MM),
            hi: hi.map(|v| v * MM),
            dir,
            r,
            film: false,
        };
        let open = [Wall::Radiation; 6];
        let mut walls = open;
        let (mut lo, hi) = ([-b, -b, -d.depth - w - air], [b, b, a.long + air]);
        let lumped = match share {
            Share::Quarter => {
                (walls[0], walls[2]) = (Wall::Magnetic, Wall::Pec);
                (lo[0], lo[1]) = (0.0, 0.0);
                // Half the voltage, half the current.
                vec![port("V", [0.0, 0.0], [s, g], d.feed, 1, a.z0)]
            }
            Share::Half => {
                walls[0] = Wall::Magnetic;
                lo[0] = 0.0;
                if a.coax {
                    return self.with_coax(solids, lo, hi, walls);
                }
                vec![port("V", [0.0, -g], [s, g], d.feed, 1, 2.0 * a.z0)]
            }
            Share::Whole if a.coax => {
                vec![
                    self.coax_to(&mut solids, 1, false),
                    self.coax_to(&mut solids, 0, false),
                ]
            }
            Share::Whole => {
                // The other pin just in front of this one.
                let z = d.feed + self.apart();
                let far = self.drawn(z, &self.stations());
                vec![
                    port("V", [-s, -g], [s, g], d.feed, 1, a.z0),
                    port("H", [-far, -s], [far, s], z, 0, a.z0),
                ]
            }
        };
        Model {
            spec_ghz: None,
            lo: lo.map(|v| v * MM),
            hi: hi.map(|v| v * MM),
            walls,
            er: 1.0,
            solids,
            sheets: Vec::new(),
            ports: Vec::new(),
            copper: None,
            lumped,
        }
    }

    /// Half the horn with a short piece of square coax in the lower ridge, a
    /// port across it where the ridge is half way to its full thickness; the
    /// bore goes on behind, where no wave can.
    fn with_coax(
        &self,
        mut solids: Vec<Solid>,
        lo: [f64; 3],
        hi: [f64; 3],
        walls: [crate::fem3d::Wall; 6],
    ) -> Model {
        let (a, f) = (&self.ask, self.dials.feed);
        let g = self.half_gap(f);
        let c = (a.ridge - a.tip) / 2.0;
        let [pin, bore] = [0, 1].map(|i| COAX[i] * SQUARE[i]);
        let square = |r: f64, y: [f64; 2]| Shape::Box {
            lo: [0.0, y[0] * MM, (f - r) * MM],
            hi: [r * MM, y[1] * MM, (f + r) * MM],
        };
        let at = -g - c / 2.0;
        solids.push(Solid {
            shape: square(bore, [-g - c, -g]),
            fill: Fill::Dielectric {
                er: COAX_ER,
                tand: 0.0003,
            },
        });
        solids.push(Solid {
            shape: square(pin, [at, g]),
            fill: Fill::Pec { net: 1 },
        });
        let port = crate::fem3d::Lumped {
            name: "V".into(),
            axis: 1,
            z: at * MM,
            lo: [pin, f - pin].map(|v| v * MM),
            hi: [bore, f + pin].map(|v| v * MM),
            dir: 0,
            r: 2.0 * a.z0,
            film: false,
        };
        Model {
            spec_ghz: None,
            lo: lo.map(|v| v * MM),
            hi: hi.map(|v| v * MM),
            walls,
            er: 1.0,
            solids,
            sheets: Vec::new(),
            ports: Vec::new(),
            copper: None,
            lumped: vec![port],
        }
    }

    /// A round coax through the ridge at -y (`axis` 1) or -x (0) and out to
    /// the cavity's wall, its wire on into the ridge over there; the port for
    /// it, across the bore 1 mm inside the wall's inner face. For drawing and
    /// for HFSS: the solver's own start has the square one of `with_coax`.
    /// Of a `half`, what is at +x: in 12 flats of the same area.
    fn coax_to(&self, solids: &mut Vec<Solid>, axis: usize, half: bool) -> crate::fem3d::Lumped {
        let a = &self.ask;
        let f = self.dials.feed + if axis == 1 { 0.0 } else { self.apart() };
        let g = self.drawn(f, &self.stations());
        let h = self.half_side(f);
        let at = 1.0 - h;
        // The other two axes in increasing order: across, then along z.
        let rod = |r: f64, lo: f64, hi: f64, fill| Solid {
            shape: if half {
                let r = r * 1.0057;
                let turn = |i: i32| (f64::from(i - 6) * 15.0).to_radians().sin_cos();
                Shape::Prism {
                    axis,
                    poly: (0..=12)
                        .map(turn)
                        .map(|(s, c)| [if c < 1e-9 { 0.0 } else { r * c * MM }, (f + r * s) * MM])
                        .collect(),
                    lo: lo * MM,
                    hi: hi * MM,
                }
            } else {
                Shape::Cyl {
                    axis,
                    c: [0.0, f * MM],
                    r: r * MM,
                    lo: lo * MM,
                    hi: hi * MM,
                }
            },
            fill,
        };
        let ptfe = Fill::Dielectric {
            er: COAX_ER,
            tand: 0.0003,
        };
        solids.push(rod(COAX[1], at + 1.0, -g, ptfe));
        // (Into the ridge over there by as much as its tip's cut is deep.)
        let to = g + (a.ridge - a.tip) / 2.0;
        solids.push(rod(COAX[0], at + 1.0, to, Fill::Pec { net: 1 }));
        // At the port a short piece of the square coax with the same field:
        // flat sides for the port to lie between.
        let [pin, bore] = [0, 1].map(|i| COAX[i] * SQUARE[i]);
        let bar = |r: f64, y: [f64; 2], fill| {
            let low = if half { 0.0 } else { -r };
            let put = |x: f64, y: f64, z: f64| {
                let p = if axis == 1 { [x, y, z] } else { [y, x, z] };
                p.map(|v| v * MM)
            };
            Solid {
                shape: Shape::Box {
                    lo: put(low, y[0], f - r),
                    hi: put(r, y[1], f + r),
                },
                fill,
            }
        };
        solids.push(bar(bore, [at - 1.0 - 0.5 * a.wall, at + 1.0], ptfe));
        solids.push(bar(pin, [at, at + 1.0], Fill::Pec { net: 1 }));
        crate::fem3d::Lumped {
            name: if axis == 1 { "V" } else { "H" }.into(),
            axis,
            z: at * MM,
            lo: [pin, f - pin].map(|v| v * MM),
            hi: [bore, f + pin].map(|v| v * MM),
            dir: 0,
            r: a.z0,
            film: false,
        }
    }

    /// The half of the horn with its one coax drawn round, out to the wall.
    fn built(&self, from: f64) -> Model {
        let mut m = self.model(Share::Half, from);
        // The square pieces off, the round ones on.
        m.solids.truncate(m.solids.len() - 2);
        let mut port = self.coax_to(&mut m.solids, 1, true);
        port.r *= 2.0;
        m.lumped = vec![port];
        m
    }

    /// What of the horn S11 takes: with a coax in one ridge the two are no
    /// longer alike.
    fn least(&self) -> Share {
        if self.ask.coax {
            Share::Half
        } else {
            Share::Quarter
        }
    }

    /// The absorber's thickness: within the cavity, a sliver is none.
    fn foam(&self) -> f64 {
        let t = self.ask.foam.min(self.dials.depth);
        if t < 0.5 || self.ask.foam_er < 1.0 {
            0.0
        } else {
            t
        }
    }

    /// Between the two pins, mm.
    fn apart(&self) -> f64 {
        (0.6 * self.dials.gap).max(1.0)
    }

    /// That start with its thin cells merged, all but at the feed: drawn out
    /// along the horn, the ridges' tips and the coax's lines cut the whole
    /// cavity and the open air into strips (half the cells under a quality of
    /// 0.02, an echo of 0.09 from the mouth that HFSS has not, and spikes).
    fn tidied(&self, share: Share, from: f64, most: f64) -> Mesh {
        let d = &self.dials;
        let mut mesh = self.mesh(share, from, most);
        let feed = d.feed + 0.5 * self.apart();
        let away = |p: [f64; 3]| {
            let p = p.map(|v| v / MM);
            (p[0].hypot(p[1]), p[2] - feed)
        };
        let near = 1.5 * (self.ask.ridge.max(d.gap) + self.apart());
        let size = |p: [f64; 3]| {
            let (r, z) = away(p);
            let gap = 2.0 * self.half_gap(p[2] / MM);
            (0.6 * gap + 0.5 * (r - gap / 2.0).max(0.0) + 0.3 * z.max(0.0) + 0.7 * (-z).max(0.0))
                .min(most)
                * MM
        };
        let keep = |p: [f64; 3]| {
            let (r, z) = away(p);
            r.hypot(z) < near
        };
        crate::tidy::tidy(&self.model(share, from), &mut mesh, &size, &keep);
        mesh
    }

    /// The solver's start: the cross-section's triangles drawn out along the
    /// horn, with every side of wall and ridge on them.
    fn mesh(&self, share: Share, from: f64, most: f64) -> Mesh {
        let (a, d) = (&self.ask, &self.dials);
        let plan = Plan::new(Fine {
            coax: a.coax && share == Share::Half,
            tip: if a.coax && share == Share::Half { 3 } else { 1 },
            gap: 2,
            cut: 2,
            out: 6,
            far: 3,
        });
        let quarters: &[f64] = if share == Share::Quarter {
            &[1.0]
        } else {
            &[1.0, -1.0]
        };
        // Along the horn: each stretch cut finer than `most`, near the feed
        // no more than what is across there.
        let of = self.stations();
        let mut fix = vec![-d.depth - a.wall, -d.depth];
        let foam = self.foam();
        if foam > 0.0 && foam < d.depth - 0.5 {
            fix.push(foam - d.depth);
        }
        fix.push(0.0);
        fix.extend(of.iter().skip(1));
        if a.coax && share == Share::Half {
            for r in [COAX[0] * SQUARE[0], COAX[1] * SQUARE[1]] {
                fix.extend([d.feed - r, d.feed + r]);
            }
            fix.sort_by(f64::total_cmp);
        }
        let mut z = vec![fix[0]];
        for w in fix.windows(2) {
            let near = |z: f64| (0.8 * d.gap + 0.45 * (z - d.feed).abs()).min(most);
            let end = w[1];
            loop {
                let from = z[z.len() - 1];
                let left = end - from;
                let step = near(from + 0.3 * left).min(near(from) * 1.6);
                if left <= 1.4 * step {
                    z.push(end);
                    break;
                }
                z.push(from + step);
            }
        }
        let far = 0.25 * C / from;
        let n = (far / most).ceil().max(2.0) as usize;
        let (first, last) = (z[0], z[z.len() - 1]);
        let mut all: Vec<f64> = (1..=n)
            .rev()
            .map(|i| first - far * i as f64 / n as f64)
            .collect();
        all.extend(&z);
        all.extend((1..=n).map(|i| last + far * i as f64 / n as f64));
        // The cross-section's nodes, the image's on the plane the same ones.
        let b = self.half_side(a.long) + a.wall + far;
        let one = plan.nodes.len();
        let flat: Vec<bool> = (plan.nodes.iter())
            .map(|p| plan.place(*p, &self.cut(0.0, b))[1].abs() < 1e-9)
            .collect();
        let mut id = vec![vec![0usize; one]; quarters.len()];
        let mut flatmap: Vec<(usize, f64)> = Vec::new();
        for (q, sign) in quarters.iter().enumerate() {
            for i in 0..one {
                id[q][i] = if q > 0 && flat[i] {
                    id[0][i]
                } else {
                    flatmap.push((i, *sign));
                    flatmap.len() - 1
                };
            }
        }
        let across = flatmap.len();
        let mut nodes = Vec::with_capacity(across * all.len());
        for z in &all {
            let mut cut = self.cut(z.clamp(0.0, a.long), b);
            cut.g = self.drawn(z.clamp(0.0, a.long), &of);
            for (i, sign) in &flatmap {
                let p = plan.place(plan.nodes[*i], &cut);
                nodes.push([p[0] * MM, sign * p[1] * MM, z * MM]);
            }
        }
        let mut tets = Vec::new();
        for k in 0..all.len() - 1 {
            for q in &id {
                for (t, _) in &plan.tris {
                    // By their numbers: neighbours cut their common side alike.
                    let mut t = t.map(|i| q[i]);
                    t.sort_unstable();
                    let (lo, hi) = (t.map(|i| k * across + i), t.map(|i| (k + 1) * across + i));
                    for v in [
                        [lo[0], lo[1], lo[2], hi[2]],
                        [lo[0], lo[1], hi[1], hi[2]],
                        [lo[0], hi[0], hi[1], hi[2]],
                    ] {
                        tets.push(v.map(|i| i as u32));
                    }
                }
            }
        }
        Mesh {
            nodes,
            tets,
            short: false,
        }
    }

    pub fn setup(
        &self,
        share: Share,
        unknowns: usize,
        [from, top]: [f64; 2],
    ) -> crate::fem3d::Setup {
        let a = &self.ask;
        crate::fem3d::Setup {
            f_adapt: top,
            sweep: (self.band(81).into_iter())
                .filter(|f| *f >= from * 0.999 && *f <= top * 1.001)
                .collect(),
            max_unknowns: unknowns,
            max_passes: 10,
            z_ref: Some(a.z0 * if share == Share::Half { 2.0 } else { 1.0 }),
            delta_s: 0.03,
            interp_max: 90,
            start: Some(self.tidied(share, from, 0.45 * C / top)),
            ..Default::default()
        }
    }

    /// The band in pieces to solve one after the other, up to `top` GHz:
    /// each with air for its own waves and a mesh for them.
    pub fn bands(&self, top: f64) -> Vec<[f64; 2]> {
        let (lo, top) = (self.ask.lo, top.min(self.ask.hi));
        let n = ((top / lo).ln() / 4.5f64.ln()).ceil().max(1.0) as usize;
        let at = |i: usize| lo * (top / lo).powf(i as f64 / n as f64);
        (0..n).map(|i| [at(i), at(i + 1)]).collect()
    }

    /// The full-wave solver: S11 over these bands on a quarter of the horn.
    pub fn solve(
        &self,
        unknowns: usize,
        bands: &[[f64; 2]],
        mut progress: impl FnMut(&str) -> bool,
    ) -> Result<Solved, String> {
        let mut out = Solved::default();
        for b in bands {
            let set = self.setup(self.least(), unknowns, *b);
            let model = self.model(self.least(), b[0]);
            let sol = crate::fem3d::solve(&model, &set, &mut progress)?;
            let new = (sol.f.iter().zip(&sol.s)).map(|(f, s)| (*f, s[0]));
            out.s11.retain(|p| p.0 < b[0] * 0.999);
            out.s11.extend(new);
            let moved = sol.passes.last().and_then(|p| p.delta_s);
            out.moved = out.moved.max(moved.unwrap_or(1.0));
        }
        Ok(out)
    }

    /// Gain ahead and the beam's widths at each of these, on half the horn.
    pub fn gains(
        &self,
        unknowns: usize,
        at: &[f64],
        mut progress: impl FnMut(&str) -> bool,
    ) -> Result<Vec<Gain>, String> {
        use crate::{farfield, fem3d};
        let mut out = Vec::new();
        for &f in at {
            let mut set = self.setup(Share::Half, unknowns, [f, f]);
            set.sweep = vec![f];
            set.delta_s = 0.05;
            set.fields = Some(fem3d::FieldAsk {
                f_ghz: f,
                port: 0,
                points: 2_000_000,
                weights: Vec::new(),
                each: None,
                planes: Vec::new(),
            });
            let model = self.model(Share::Half, f);
            let sol = fem3d::solve(&model, &set, &mut progress)?;
            let g = sol.fields.as_ref().ok_or("no fields kept")?;
            let ff = farfield::compute(&model, g, sol.s.first().map(|s| size(s[0])), 3.0)?;
            out.push(Gain {
                f,
                // (The first direction: straight ahead.)
                gain: farfield::db(ff.gain(0)),
                beam: [ff.beamwidth(90.0), ff.beamwidth(0.0)],
            });
        }
        Ok(out)
    }

    /// A quarter of the horn between its two symmetry planes, for HFSS, up
    /// to `top` GHz: half of the band wants an eighth of the mesh. With a
    /// coax a half, as the two ridges are then not alike.
    pub fn script(&self, name: &str, top: f64) -> crate::hfss::Export {
        let a = &self.ask;
        let hi = top.min(a.hi).max(1.5 * a.lo);
        let mut setup = self.setup(self.least(), 900_000, [a.lo, hi]);
        setup.refine = 0.2;
        setup.start = None;
        setup.f_adapt = hi;
        setup.also = vec![a.lo * 1.1, (a.lo * hi).sqrt()];
        setup.sweep = (0..=400)
            .map(|i| a.lo * 0.9 + (hi - a.lo * 0.9) * f64::from(i) / 400.0)
            .collect();
        let opt = crate::hfss::Options {
            name: name.into(),
            ..Default::default()
        };
        let model = if a.coax {
            self.built(a.lo)
        } else {
            self.model(Share::Quarter, a.lo)
        };
        crate::hfss::script_with(&model, &setup, "Trace: quad-ridged horn", &opt)
    }

    pub fn sizes(&self) -> Vec<(String, String)> {
        let (a, d) = (&self.ask, &self.dials);
        let mut v = vec![
            ("Mouth inside", format!("{:.1} x {:.1} mm", a.side, a.side)),
            (
                "Horn, cavity",
                format!("{:.1} + {:.1} mm long", a.long, d.depth),
            ),
            (
                "Cavity inside",
                format!("{:.1} x {:.1} mm", d.throat, d.throat),
            ),
            (
                "Ridges",
                format!("{:.2} mm thick, tip {:.2} mm, 45° cut", a.ridge, a.tip),
            ),
            (
                "Gap at the feed",
                format!("{:.2} mm", 2.0 * self.half_gap(d.feed)),
            ),
            (
                "Pins",
                format!(
                    "{:.2} and {:.2} mm from the ridges' ends",
                    d.feed,
                    d.feed + self.apart()
                ),
            ),
            ("Walls", format!("{:.2} mm", a.wall)),
            (
                "Opening",
                format!("exp, {:.3} steep, {:.1} % straight", d.rate, 100.0 * d.line),
            ),
        ];
        if self.foam() > 0.0 {
            v.push((
                "Absorber",
                format!("{:.1} mm on the cavity's back wall", self.foam()),
            ));
        }
        if a.coax {
            let [wire, bore, out] = COAX.map(|r| 2.0 * r);
            v.push((
                "Coax",
                format!(
                    "0.085 inch, in a {out:.2} mm hole through the ridge; its {wire:.2} mm wire over the gap, {:.1} mm into the other ridge; PTFE {bore:.2} mm",
                    (a.ridge - a.tip) / 2.0
                ),
            ));
        }
        v.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.dials.gap < 1.0 {
            v.push("The ridges are under 1 mm apart at the feed: hard to make, and little power goes through.".into());
        }
        if self.ask.side < 0.95 * C / self.ask.lo / 2.0 {
            v.push(
                "The mouth is narrower than half a wave at the low end: little gets out there."
                    .into(),
            );
        }
        if self.ask.coax && self.ask.ridge < 2.0 * COAX[2] + 1.0 {
            v.push(format!(
                "The coax's hole is {:.2} mm wide: a ridge {:.1} mm thick leaves under 0.5 mm of metal beside it.",
                2.0 * COAX[2],
                self.ask.ridge
            ));
        }
        v
    }

    /// The ridge's edge for the mill: along the horn, half the gap, half the
    /// horn's side, mm.
    pub fn profile(&self) -> String {
        let mut o = String::from("z mm,ridge from the axis mm,wall from the axis mm\n");
        for i in 0..=200 {
            let z = self.ask.long * f64::from(i) / 200.0;
            o += &format!("{z:.3},{:.4},{:.4}\n", self.half_gap(z), self.half_side(z));
        }
        o
    }

    pub fn touchstone(&self, of: &[(f64, c64)]) -> String {
        use std::fmt::Write;
        let mut o = format!(
            "! Quad-ridged horn designed in Trace\n# GHz S RI R {}\n",
            self.ask.z0
        );
        for (f, s) in of {
            let _ = writeln!(o, "{f:.6} {:.7} {:.7}", s.re, s.im);
        }
        o
    }
}

/// The horn for a band.
pub fn design(ask: &Ask) -> Result<Made, String> {
    let mut a = *ask;
    if !(a.lo > 0.0 && a.hi > 1.2 * a.lo) {
        return Err("The band's end must be well over its start.".into());
    }
    if a.hi > 40.0 * a.lo {
        return Err("One horn covers a band of 40 to 1 at most.".into());
    }
    let half = C / a.lo / 2.0;
    if a.side <= 0.0 {
        a.side = (1.015 * half).round();
    }
    if a.long <= 0.0 {
        a.long = (1.02 * half).round();
    }
    if a.side < 0.8 * half {
        return Err(format!(
            "A mouth {:.0} mm wide does not let {} GHz out: {:.0} mm or more.",
            a.side,
            a.lo,
            0.8 * half
        ));
    }
    if !(a.tip > 0.0 && a.ridge > a.tip && a.wall > 0.0) {
        return Err("A ridge is thicker than its tip, and the walls have some thickness.".into());
    }
    let wave = C / a.lo;
    let short = C / a.hi;
    let plan = Plan::new(COARSE);
    // As shares of a range each: gap, throat, depth, feed, rate, line.
    let least = a.tip * 1.05 + 0.1;
    let range = [
        [least, least + 0.12 * short],
        [0.08 * wave, 0.2 * wave],
        [0.02 * wave, 0.12 * wave],
        [0.02 * short, 0.12 * short],
        [1.0, 9.0],
        [0.0, 0.3],
    ];
    let make = |x: &[f64]| {
        let v: Vec<f64> = (x.iter().zip(&range))
            .map(|(x, r)| r[0] + (r[1] - r[0]) * x.clamp(0.0, 1.0))
            .collect();
        let to = |v: f64, by: f64| (v / by).round() * by;
        Made {
            ask: a,
            dials: Dials {
                gap: to(v[0], 0.01),
                throat: to(v[1], 0.1).max(1.2 * a.ridge + v[0]),
                depth: to(v[2], 0.1),
                feed: to(v[3], 0.05).max(if a.coax {
                    COAX[2] + ROUND_IT[0]
                } else {
                    a.tip / 2.0 + 0.2
                }),
                rate: v[4],
                line: v[5],
            },
        }
    };
    let cost = |x: &Vec<f64>| -> f64 {
        let m = make(x);
        let Some(l) = m.line_on(&plan) else {
            return 9.0;
        };
        let s: Vec<f64> = m.band(110).iter().map(|f| size(l.at(*f).s11)).collect();
        let worst = s.iter().fold(0.0, |m: f64, v| m.max(*v));
        worst + 0.3 * s.iter().sum::<f64>() / s.len() as f64
    };
    // Differential evolution: from a spread of designs, each tried against
    // steps between others.
    let mut seed = 11u64;
    let mut dice = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    const MANY: usize = 32;
    let mut all: Vec<Vec<f64>> = (0..MANY)
        .map(|_| range.iter().map(|_| dice()).collect())
        .collect();
    let mut seen = crate::reflectless::at_once(&all, &cost);
    for _ in 0..28 {
        let best = (0..MANY)
            .min_by(|a, b| seen[*a].total_cmp(&seen[*b]))
            .unwrap_or(0);
        let next: Vec<Vec<f64>> = (0..MANY)
            .map(|i| {
                let mut one = || ((dice() * MANY as f64) as usize).min(MANY - 1);
                let (p, q) = (one(), one());
                let must = one() % range.len();
                (0..range.len())
                    .map(|k| {
                        if k == must || dice() < 0.8 {
                            let v = all[i][k]
                                + 0.5 * (all[best][k] - all[i][k])
                                + 0.6 * (all[p][k] - all[q][k]);
                            // Back in from the edge it went over.
                            if v < 0.0 {
                                (-v).min(1.0)
                            } else if v > 1.0 {
                                (2.0 - v).max(0.0)
                            } else {
                                v
                            }
                        } else {
                            all[i][k]
                        }
                    })
                    .collect()
            })
            .collect();
        for (i, (x, s)) in (next.iter().zip(crate::reflectless::at_once(&next, &cost))).enumerate()
        {
            if s < seen[i] {
                (all[i], seen[i]) = (x.clone(), s);
            }
        }
    }
    let best = (0..MANY)
        .min_by(|a, b| seen[*a].total_cmp(&seen[*b]))
        .unwrap_or(0);
    Ok(make(&all[best]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the ridges almost gone, a square guide: cut off at c / 2a, 2 x
    /// 377 ohm by voltage and power.
    #[test]
    fn an_empty_guide_as_in_the_books() {
        let k = Cut {
            h: 50.0,
            g: 49.0,
            s: 0.4,
            t: 0.8,
            w: 0.0,
            b: 0.0,
        };
        let w = wave(&Plan::new(COARSE), &k).unwrap();
        let kc = PI / 100.0;
        assert!((w.kc / kc - 1.0).abs() < 0.02, "{} {kc}", w.kc);
        assert!((w.z / (2.0 * Z_AIR) - 1.0).abs() < 0.05, "{}", w.z);
        // All of it in the empty guide's first mode.
        let b = Back::new(&w, 100.0, 50.0, 98.0);
        assert!((b.modes[0].2 * w.z / Z_AIR - 1.0).abs() < 0.05);
    }

    #[test]
    fn the_plan_fills_the_corner() {
        let p = Plan::new(COARSE);
        let k = Cut {
            h: 60.0,
            g: 1.2,
            s: 1.0,
            t: 6.0,
            w: 62.0,
            b: 0.0,
        };
        let mut sum = 0.0;
        for (t, part) in &p.tris {
            let q = t.map(|i| p.place(p.nodes[i], &k));
            let a = (q[1][0] - q[0][0]) * (q[2][1] - q[0][1])
                - (q[2][0] - q[0][0]) * (q[1][1] - q[0][1]);
            assert!(a.abs() > 1e-9);
            if *part != Part::Out {
                sum += a.abs() / 2.0;
            }
        }
        assert!((sum - 3600.0).abs() < 1e-6, "{sum}");
    }

    /// Its air at an eighth of a wavelength is millions of cells.
    #[test]
    fn the_script_does_not_mesh_all_the_air_fine() {
        let m = Made {
            ask: Ask {
                side: 507.0,
                long: 510.0,
                ridge: 12.0,
                tip: 2.0,
                ..Default::default()
            },
            dials: Dials {
                gap: 3.87,
                throat: 168.0,
                depth: 80.0,
                feed: 1.95,
                rate: 6.7,
                line: 0.03,
            },
        };
        let s = m.script("x", 6.0).script;
        let at = s
            .find("AssignLengthOp")
            .map(|i| &s[i..(i + 400).min(s.len())]);
        assert_eq!(at, None);
    }

    /// Every tetrahedron is wholly in metal or wholly out of it, and as much
    /// metal as there is.
    #[test]
    fn the_mesh_holds_the_horn() {
        let m = Made {
            ask: Ask {
                side: 507.0,
                long: 510.0,
                ridge: 12.0,
                tip: 2.0,
                ..Default::default()
            },
            dials: Dials {
                gap: 3.87,
                throat: 168.0,
                depth: 80.0,
                feed: 1.95,
                rate: 6.7,
                line: 0.03,
            },
        };
        for share in [Share::Quarter, Share::Half] {
            let model = m.model(share, 0.3);
            let mesh = m.mesh(share, 0.3, 22.0);
            let (mut all, mut metal) = (0.0, 0.0);
            for t in &mesh.tets {
                let p = t.map(|i| mesh.nodes[i as usize]);
                let d = [1, 2, 3].map(|k| [0, 1, 2].map(|a| p[k][a] - p[0][a]));
                let v = (d[0][0] * (d[1][1] * d[2][2] - d[1][2] * d[2][1])
                    - d[0][1] * (d[1][0] * d[2][2] - d[1][2] * d[2][0])
                    + d[0][2] * (d[1][0] * d[2][1] - d[1][1] * d[2][0]))
                    .abs()
                    / 6.0;
                assert!(v > 1e-15, "flat");
                all += v;
                let mid = [0, 1, 2].map(|a| p.iter().map(|q| q[a]).sum::<f64>() / 4.0);
                if model
                    .solids
                    .iter()
                    .any(|s| crate::fem3d::inside(&s.shape, mid, 0.0))
                {
                    metal += v;
                }
            }
            let b = [0, 1, 2].map(|a| model.hi[a] - model.lo[a]);
            assert!((all / (b[0] * b[1] * b[2]) - 1.0).abs() < 1e-9);
            // The four walls, the ridges and the plate, in mm3.
            let ask = &m.ask;
            let ring = |h: f64| 4.0 * ((h + ask.wall).powi(2) - h * h);
            let mut want = ring(84.0) * 80.0 + 4.0 * 86.0 * 86.0 * 2.0;
            const N: usize = 4000;
            let of = m.stations();
            for i in 0..N {
                let z = (i as f64 + 0.5) / N as f64 * ask.long;
                let (g, h) = (m.drawn(z, &of), m.half_side(z));
                let one = ask.ridge * (h - g) - (ask.ridge - ask.tip).powi(2) / 4.0;
                want += (ring(h) + 4.0 * one) * ask.long / N as f64;
            }
            want *= if share == Share::Quarter { 0.25 } else { 0.5 };
            assert!(
                (metal * 1e9 / want - 1.0).abs() < 1e-3,
                "{} of {want}",
                metal * 1e9
            );
            println!("{share:?}: {} tetrahedra", mesh.tets.len());
        }
    }

    /// The 3D solver on dials: `D=gap,throat,depth,feed,rate,line` TOP N
    #[test]
    #[ignore]
    fn against_3d() {
        let v = |k: &str, d: f64| std::env::var(k).map_or(d, |v| v.parse().unwrap());
        let d: Vec<f64> = (std::env::var("D").unwrap().split(','))
            .map(|v| v.parse().unwrap())
            .collect();
        let m = Made {
            ask: Ask {
                side: 507.0,
                long: 510.0,
                ridge: 12.0,
                tip: v("TIP", 2.0),
                ..Default::default()
            },
            dials: Dials {
                gap: d[0],
                throat: d[1],
                depth: d[2],
                feed: d[3],
                rate: d[4],
                line: d[5],
            },
        };
        let l = m.line().unwrap();
        let s = (m.solve(
            v("N", 200000.0) as usize,
            &[[v("FROM", 0.3), v("TOP", 2.0)]],
            |l| {
                eprintln!("{l}");
                true
            },
        ))
        .unwrap();
        for (f, s) in s.s11 {
            let q = l.at(f);
            println!(
                "{f:.3} GHz  3D {:6.1} dB {:6.0}°   quick {:6.1} dB {:6.0}°",
                20.0 * size(s).log10(),
                s.im.atan2(s.re).to_degrees(),
                q.s11_db(),
                q.s11.im.atan2(q.s11.re).to_degrees()
            );
        }
    }

    /// Gain: `D=` as above, AT=GHz
    #[test]
    #[ignore]
    fn gain_3d() {
        let d: Vec<f64> = (std::env::var("D").unwrap().split(','))
            .map(|v| v.parse().unwrap())
            .collect();
        let v = |k: &str, d: f64| std::env::var(k).map_or(d, |v| v.parse().unwrap());
        let m = Made {
            ask: Ask {
                side: 507.0,
                long: 510.0,
                ridge: 12.0,
                tip: v("TIP", 2.0),
                ..Default::default()
            },
            dials: Dials {
                gap: d[0],
                throat: d[1],
                depth: d[2],
                feed: d[3],
                rate: d[4],
                line: d[5],
            },
        };
        let at: Vec<f64> = (std::env::var("AT").unwrap().split(','))
            .map(|v| v.parse().unwrap())
            .collect();
        let g = m.gains(v("N", 200000.0) as usize, &at, |l| {
            eprintln!("{l}");
            true
        });
        println!("{g:?}");
    }

    /// The fitted numbers against a file of 3D results: GHz, dB, degrees.
    #[test]
    #[ignore]
    fn fit() {
        let of: Vec<(f64, c64)> = std::fs::read_to_string(std::env::var("OF").unwrap())
            .unwrap()
            .lines()
            .map(|l| {
                let v: Vec<f64> = l.split_whitespace().map(|v| v.parse().unwrap()).collect();
                let (m, p) = (10f64.powf(v[1] / 20.0), v[2].to_radians());
                (v[0], c(m * p.cos(), m * p.sin()))
            })
            .collect();
        let m = Made {
            ask: Ask {
                side: 507.0,
                long: 510.0,
                ridge: 12.0,
                tip: 2.0,
                ..Default::default()
            },
            dials: Dials {
                gap: 3.87,
                throat: 168.6,
                depth: 80.7,
                feed: 1.95,
                rate: 6.748813,
                line: 0.034336,
            },
        };
        // lost, pin, mouth
        let put = |x: &[f64]| {
            let mut l = m.line().unwrap();
            (l.back.lost, l.pin) = (x[0].abs(), x[1]);
            l.mouth = [x[2], x[3], x[4]];
            l
        };
        let off = |x: &Vec<f64>| {
            let l = put(x);
            let e = of.iter().map(|(f, s)| size(l.at(*f).s11 - s).powi(2));
            (e.sum::<f64>() / of.len() as f64).sqrt()
        };
        let mut best = vec![1.4, 1.76, 0.76, 0.14, 10.0];
        let mut least = off(&best);
        let mut step = [0.4, 0.3, 0.3, 0.3, 40.0];
        let mut n = 7u64;
        let mut dice = || {
            n = n
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (n >> 33) as f64 / (1u64 << 30) as f64 - 1.0
        };
        for _ in 0..90 {
            let of: Vec<Vec<f64>> = (0..16)
                .map(|_| {
                    (0..5)
                        .map(|k| best[k] + step[k] * dice() * dice().abs())
                        .collect()
                })
                .collect();
            let s = crate::reflectless::at_once(&of, &off);
            let i = (0..16).min_by(|a, b| s[*a].total_cmp(&s[*b])).unwrap();
            if s[i] < least {
                (least, best) = (s[i], of[i].clone());
            } else {
                step = step.map(|v| v * 0.9);
            }
        }
        println!("off {least:.3}: {best:.3?}");
        let l = put(&best);
        for (f, s) in &of {
            let q = l.at(*f).s11;
            let db = |s: c64| 20.0 * size(s).log10();
            let deg = |s: c64| s.im.atan2(s.re).to_degrees();
            println!(
                "{f:.3} {:6.1} {:5.0}  quick {:6.1} {:5.0}",
                db(*s),
                deg(*s),
                db(q),
                deg(q)
            );
        }
    }

    /// The coax-fed horn: nothing thin left in the open air, its wire whole,
    /// an absorber's face on the mesh, both ends in a script.
    #[test]
    fn coax_and_absorber() {
        let m = Made {
            ask: Ask {
                side: 660.0,
                long: 510.0,
                ridge: 5.0,
                tip: 1.8,
                foam: 20.0,
                coax: true,
                ..Default::default()
            },
            dials: Dials {
                gap: 2.69,
                throat: 147.9,
                depth: 118.0,
                feed: 1.6,
                rate: 6.949,
                line: 0.0,
            },
        };
        let mesh = m.mesh(Share::Half, 2.2, 20.0);
        let at = |x: f64, z: f64| {
            (mesh.nodes.iter())
                .any(|p| (p[0] / MM - x).abs() < 1e-6 && (p[2] / MM - z).abs() < 1e-6)
        };
        assert!(at(0.0, 20.0 - 118.0), "the absorber's face");
        assert!(at(COAX[0] * SQUARE[0], 1.6), "the wire's side at the feed");
        // Near the mouth the first line off the middle is well away from it.
        let near = (mesh.nodes.iter())
            .filter(|p| p[2] > 480.0 * MM && p[2] < 509.0 * MM)
            .filter(|p| p[1].abs() < 50.0 * MM && p[0] > 1e-6)
            .map(|p| p[0] / MM)
            .fold(f64::MAX, f64::min);
        assert!(near > 10.0, "a sliver {near} mm wide in the open air");
        let s = m.script("x", 3.0).script;
        assert!(s.matches("prism(").count() >= 2, "the round coax");
        assert_eq!(m.model(Share::Whole, 0.3).lumped.len(), 2);
        assert_eq!(m.sizes().len(), 10);
    }

    /// LO HI TIP RIDGE
    #[test]
    #[ignore]
    fn print_one() {
        let v = |k: &str, d: f64| std::env::var(k).map_or(d, |v| v.parse().unwrap());
        let t = std::time::Instant::now();
        let m = design(&Ask {
            lo: v("LO", 0.3),
            hi: v("HI", 6.0),
            tip: v("TIP", 1.2),
            ridge: v("RIDGE", 8.0),
            ..Default::default()
        })
        .unwrap();
        println!("{:?} {:?} {:?}", t.elapsed(), m.dials, m.ask);
        let l = m.line().unwrap();
        for p in &l.at {
            println!(
                "z {:7.1}  cutoff {:.3} GHz  {:.1} ohm",
                p.0,
                p.1 * C / 2.0 / PI,
                p.2
            );
        }
        for s in m.sweep(v("PTS", 40.0) as usize) {
            println!("{:.3} GHz  VSWR {:.2}  {:.1} dB", s.f, s.vswr(), s.s11_db());
        }
    }
}
