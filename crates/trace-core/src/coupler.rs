//! A wideband directional coupler: two striplines side by side, close at
//! one end and drifting apart to nothing at the other.
//!
//! In stripline both modes travel at one speed, so with Ze Zo = Z0² all
//! along nothing comes back and nothing reaches the fourth port; what the
//! third gets is what the even mode's line alone sends back. A step in it
//! couples the same at every frequency, and the long taper after it is only
//! there to end without a second step, from the lowest frequency up. The
//! line's impedances are Cohn's exact ones for thin strips, as wide as have
//! the capacitance of the real ones' thickness.
//!
//! The same coupling holds from either end, so with a detector on both
//! coupled ports it reads forward and reflected power at once.

use crate::divider::{c, corners, ratio, size};
use crate::filter_line::Sub;
use faer::c64;
use std::f64::consts::PI;

const C0: f64 = 299_792_458.0;
const MM: f64 = 1e-3;
/// Knots along the taper, and steps in a bend.
const KNOTS: usize = 14;
const TURN: usize = 6;
/// Teeth on a line, each as wide as the slit after it: this part of the
/// distance between the planes.
const TEETH: usize = 12;
const TOOTH: f64 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ask {
    /// GHz.
    pub lo: f64,
    pub hi: f64,
    pub z0: f64,
    /// Coupling, dB down (20).
    pub couple: f64,
    /// Stripline: `h` between the planes.
    pub sub: Sub,
    /// The coupled length, mm; 0: as long as the lowest frequency wants.
    pub len: f64,
    /// Between the two ports on one end, mm.
    pub apart: f64,
    /// Straight line at each port, mm.
    pub feed: f64,
    /// How steeply the lines leave each other, degrees. Where they lean
    /// apart their fields still meet and their currents no longer run side
    /// by side: that is what reaches the fourth port.
    pub lean: f64,
    /// Depth of the teeth along the lines' outer edges at their close end,
    /// mm; 0: none. Bending apart there, what flows on the lines' inner
    /// edges (lines opposite) goes a little further than on the outer ones
    /// (lines alike), and that difference reaches the fourth port. The
    /// teeth, half of them beyond the edge, slow the lines alike and leave
    /// the impedance.
    pub teeth: f64,
}

impl Default for Ask {
    fn default() -> Ask {
        Ask {
            lo: 1.0,
            hi: 18.0,
            z0: 50.0,
            couple: 20.0,
            sub: Sub {
                strip: true,
                er: 3.0,
                tand: 0.001,
                h: 1.524,
                t: 0.017,
                rough: 0.0,
                sigma: crate::filter_line::COPPER,
            },
            len: 0.0,
            apart: 14.0,
            feed: 4.0,
            lean: 50.0,
            teeth: 0.0,
        }
    }
}

/// Ports: 1 in, 2 through, 3 coupled (beside 1), 4 isolated (beside 2).
#[derive(Clone, Copy, Debug)]
pub struct S {
    pub s11: c64,
    pub s21: c64,
    pub s31: c64,
    pub s41: c64,
    /// The same seen from port 2: its own reflection, port 4's share.
    pub s22: c64,
    pub s42: c64,
}

#[derive(Clone, Debug)]
pub struct Made {
    pub ask: Ask,
    /// Width of a line on its own, mm.
    pub w0: f64,
    /// Along the coupled length: where, width, gap, mm.
    pub knots: Vec<[f64; 3]>,
    /// Loss at 1 GHz: the conductor's, and the laminate's, neper a mm.
    loss: [f64; 2],
}

/// What a strip `t` thick has at its inner and its outer edge beyond a thin
/// one of the same capacitance, beside another `s` away. Its faces stand
/// nearer the planes, which counts as width; its edges have sides. Fitted to
/// finite differences: right to 0.06 of `t` for `t` up to 0.05 `b` and `s`
/// from 0.08 `b`.
pub fn grown(b: f64, t: f64, w: f64, s: f64) -> [f64; 2] {
    if t <= 0.0 {
        return [0.0; 2];
    }
    let edge = 0.327 + (b / t).ln() / (2.0 * PI);
    let near = (0.017 * b / s).min(edge / 2.0);
    [t * (edge - near), t * (edge + w / (b - t))]
}

/// Even and odd impedance of two thin strips `w` wide, `s` apart, between
/// planes `b` apart.
pub fn pair(er: f64, b: f64, w: f64, s: f64) -> [f64; 2] {
    let a = (PI * w / 2.0 / b).tanh();
    let d = (PI * (w + s) / 2.0 / b).tanh();
    let f = 30.0 * PI / er.sqrt();
    [f / ratio(a * d), f / ratio((a / d).min(1.0 - 1e-12))]
}

fn alone(er: f64, b: f64, w: f64) -> f64 {
    30.0 * PI / er.sqrt() / ratio((PI * w / 2.0 / b).tanh())
}

/// Of a wave's size, dB.
pub fn db(v: c64) -> f64 {
    20.0 * size(v).max(1e-6).log10()
}

/// `f` falls from `lo` to `hi`: where it is 0.
fn root(mut lo: f64, mut hi: f64, f: impl Fn(f64) -> f64) -> f64 {
    for _ in 0..60 {
        let m = (lo + hi) / 2.0;
        if f(m) > 0.0 {
            lo = m;
        } else {
            hi = m;
        }
    }
    (lo + hi) / 2.0
}

impl Ask {
    /// Even and odd impedance of the real strips.
    fn pair(&self, w: f64, s: f64) -> [f64; 2] {
        let u = &self.sub;
        let [i, o] = grown(u.h, u.t, w, s);
        pair(u.er, u.h, w + i + o, (s - 2.0 * i).max(1e-3 * u.h))
    }

    fn alone(&self, w: f64) -> f64 {
        let u = &self.sub;
        let [i, o] = grown(u.h, u.t, w, f64::INFINITY);
        alone(u.er, u.h, w + i + o)
    }

    fn lean(&self) -> f64 {
        self.lean.clamp(5.0, 75.0) * PI / 180.0
    }

    /// The width that keeps Ze Zo = Z0² at a gap `s`.
    fn width(&self, s: f64) -> f64 {
        let b = self.sub.h;
        root(0.02 * b, 6.0 * b, |w| {
            let [e, o] = self.pair(w, s);
            e * o - self.z0 * self.z0
        })
    }

    /// Width and gap for ln(Ze / Z0) = -ln(Zo / Z0) = `q`.
    fn strips(&self, q: f64) -> [f64; 2] {
        let b = self.sub.h;
        let s = root(0.01 * b, 5.0 * b, |s| {
            let [e, o] = self.pair(self.width(s), s);
            (e / o).ln() / 2.0 - q
        });
        [self.width(s), s]
    }
}

pub fn design(ask: &Ask) -> Result<Made, String> {
    let a = ask;
    if !(a.lo > 0.0 && a.hi > 1.2 * a.lo && a.hi <= 60.0) {
        return Err("The band must run upwards from above 0 GHz.".into());
    }
    if !(8.0..=40.0).contains(&a.couple) {
        return Err("Coupling of 8 to 40 dB: closer than that asks for overlaid lines.".into());
    }
    if !(a.sub.strip && a.sub.er >= 1.0 && a.sub.h > 0.0 && a.z0 > 10.0) {
        return Err("Stripline: a laminate between two planes.".into());
    }
    let w0 = root(0.02 * a.sub.h, 6.0 * a.sub.h, |w| a.alone(w) - a.z0);
    // The next kind of wave between the planes.
    let next = C0 / 1e6 / (a.sub.er.sqrt() * (2.0 * w0 + PI * a.sub.h / 2.0));
    if a.hi > 0.9 * next {
        return Err(format!(
            "Planes {:.2} mm apart carry a second kind of wave from {next:.0} GHz: a thinner laminate.",
            a.sub.h
        ));
    }
    let wave = |f: f64| C0 / 1e6 / f / a.sub.er.sqrt();
    let len = if a.len > 0.0 {
        a.len
    } else {
        0.35 * wave(a.lo)
    };
    let r = a.sub.line(w0).map_or(0.0, |l| l.r_ghz);
    let mut m = Made {
        ask: *a,
        w0,
        knots: Vec::new(),
        loss: [
            r / 2.0 / a.z0 * MM,
            PI * 1e9 * a.sub.er.sqrt() / C0 * a.sub.tand * MM,
        ],
    };
    let k = 10f64.powf(-a.couple / 20.0);
    let x: Vec<f64> = (0..KNOTS - 1)
        .map(|i| (2.0 * k * (-3.0 * i as f64 / (KNOTS - 2) as f64).exp()).ln())
        .collect();
    let first = m.with(&x, len);
    m = first.tuned(&x, len, &|_| 0.0);
    Ok(m)
}

/// A line's lower and upper edge at `x`, by its `cuts`.
fn edges(cuts: &[[f64; 3]], x: f64) -> [f64; 2] {
    let i = cuts.partition_point(|c| c[0] < x).clamp(1, cuts.len() - 1);
    let (a, b) = (cuts[i - 1], cuts[i]);
    let t = ((x - a[0]) / (b[0] - a[0])).clamp(0.0, 1.0);
    [a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

impl Made {
    /// Knots for these ln q; the last has none left.
    fn with(&self, x: &[f64], len: f64) -> Made {
        let mut m = self.clone();
        let n = x.len();
        let place = |i: usize| (i as f64 / n as f64).powf(1.3) * len;
        m.knots = (0..=n)
            .map(|i| {
                let q = if i < n { x[i].exp() } else { 0.002 };
                let [w, s] = self.ask.strips(q.clamp(0.002, 1.2));
                [place(i), w, s]
            })
            .collect();
        m
    }

    /// The same with these gaps at the knots, each line's width to match.
    pub fn with_gaps(&self, gaps: &[f64]) -> Made {
        let mut m = self.clone();
        for (k, s) in m.knots.iter_mut().zip(gaps) {
            (k[1], k[2]) = (self.ask.width(*s), *s);
        }
        m
    }

    fn radius(&self) -> f64 {
        2.5 * self.w0
    }

    /// Steps along both lines, from port 1's end: length, ln(Ze / Z0).
    fn steps(&self) -> Vec<[f64; 2]> {
        let a = &self.ask;
        let q = |w: f64, s: f64| {
            let [e, o] = a.pair(w, s);
            (e / o).ln() / 2.0
        };
        let fine = C0 / 1e6 / a.hi / a.sub.er.sqrt() / 24.0;
        // Where the lines turn away they still see each other a little.
        let away = |k: &[f64; 3], dir: f64| -> Vec<[f64; 2]> {
            let mut from = [k[0], (k[1] + k[2]) / 2.0];
            let mut o = Vec::new();
            for p in self.out(k, dir) {
                let (dx, dy) = (p[0] - from[0], p[1] - from[1]);
                let l = dx.hypot(dy);
                let n = (l / fine).ceil().max(1.0);
                for i in 0..n as usize {
                    let y = from[1] + dy * (i as f64 + 0.5) / n;
                    let s = 2.0 * y - k[1];
                    // (Past two planes' distance nothing is left.)
                    let q = if s < 3.0 * a.sub.h {
                        q(k[1], s) * dx.abs() / l
                    } else {
                        0.0
                    };
                    o.push([l / n, q]);
                }
                from = [p[0], p[1]];
            }
            o
        };
        let mut o: Vec<[f64; 2]> = away(&self.knots[0], -1.0).into_iter().rev().collect();
        for k in self.knots.windows(2) {
            let l = k[1][0] - k[0][0];
            let n = (l / fine).ceil().max(1.0) as usize;
            for i in 0..n {
                let t = (i as f64 + 0.5) / n as f64;
                let at = |j: usize| k[0][j] + (k[1][j] - k[0][j]) * t;
                o.push([l / n as f64, q(at(1), at(2))]);
            }
        }
        o.extend(away(&self.knots[self.knots.len() - 1], 1.0));
        o
    }

    /// Loss and phase a mm at `f` GHz.
    fn gamma(&self, f: f64) -> c64 {
        let rough = crate::sim::loss::rough(f * 1e9, self.ask.sub.rough);
        c(
            self.loss[0] * f.sqrt() * rough + self.loss[1] * f,
            2.0 * PI * f * 1e6 * self.ask.sub.er.sqrt() / C0,
        )
    }

    /// The even mode's reflection from either end.
    fn even(&self, steps: &[[f64; 2]], f: f64) -> [c64; 2] {
        let g = self.gamma(f);
        let one = c(1.0, 0.0);
        let chain = |it: &mut dyn Iterator<Item = &[f64; 2]>| {
            let (mut back, mut q) = (c(0.0, 0.0), 0.0f64);
            let step = |r: f64, g: c64| (c(r, 0.0) + g) / (one + g * r);
            for s in it {
                back = step(((q - s[1]) / 2.0).tanh(), back);
                let d = g * (2.0 * s[0]);
                back *= c(d.im.cos(), -d.im.sin()) * (-d.re).exp();
                q = s[1];
            }
            step((q / 2.0).tanh(), back)
        };
        [chain(&mut steps.iter().rev()), chain(&mut steps.iter())]
    }

    /// S at `f` GHz from the design's own lines, at the ports.
    pub fn s(&self, f: f64) -> S {
        self.answer(&self.steps(), f)
    }

    fn answer(&self, steps: &[[f64; 2]], f: f64) -> S {
        let g = self.gamma(f);
        let turn = |l: f64| {
            let d = g * l;
            c(d.im.cos(), -d.im.sin()) * (-d.re).exp()
        };
        let [near, far] = self.even(steps, f);
        // (The steps run from port to port.)
        let all: f64 = steps.iter().map(|s| s[0]).sum();
        let zero = c(0.0, 0.0);
        let k = size(near).powi(2);
        S {
            s11: zero,
            s21: turn(all) * (1.0 - k).max(0.0).sqrt(),
            s31: near,
            s41: zero,
            s22: zero,
            s42: far,
        }
    }

    /// Tuned to the coupling asked for, `more` dB above the lines' own.
    fn tuned(&self, x: &[f64], len: f64, more: &dyn Fn(f64) -> f64) -> Made {
        let a = &self.ask;
        let n = 90;
        let f: Vec<f64> = (0..n)
            .map(|i| a.lo + (a.hi - a.lo) * i as f64 / (n - 1) as f64)
            .collect();
        let miss = |x: &[f64]| -> Vec<f64> {
            let m = self.with(x, len);
            let st = m.steps();
            let mut r: Vec<f64> = (f.iter())
                .map(|f| {
                    // Midway between both coupled ports: the far one's wave
                    // crosses the line, and its loss, twice.
                    let [near, far] = m.even(&st, *f);
                    (db(near) + db(far)) / 2.0 + a.couple + more(*f)
                })
                .collect();
            // Smooth, and never narrower again.
            r.extend(x.windows(3).map(|x| 0.03 * (x[0] - 2.0 * x[1] + x[2])));
            r.extend(x.windows(2).map(|x| 5.0 * (x[1] - x[0]).max(0.0)));
            r
        };
        self.with(&least_squares(&miss, x.to_vec(), 60), len)
    }

    fn free(&self) -> Vec<f64> {
        let a = &self.ask;
        (self.knots[..self.knots.len() - 1].iter())
            .map(|k| {
                let [e, o] = a.pair(k[1], k[2]);
                ((e / o).ln() / 2.0).ln()
            })
            .collect()
    }

    /// The gaps put right by a 3D solve of them, or by a measurement: what
    /// that has beyond the lines' own answer is allowed for.
    pub fn corrected(&self, found: &[(f64, S)]) -> Made {
        // Both the coupled ports, evened out over a tenth of the band.
        let off: Vec<(f64, f64)> = (found.iter())
            .map(|(f, s)| {
                let o = self.s(*f);
                let d = db(s.s31) - db(o.s31) + db(s.s42) - db(o.s42);
                (*f, d / 2.0)
            })
            .collect();
        let wide = (self.ask.hi - self.ask.lo) / 12.0;
        let more = |f: f64| {
            let (mut sum, mut all) = (0.0, 1e-12);
            for (g, d) in &off {
                let w = (-((g - f) / wide).powi(2)).exp();
                sum += w * d;
                all += w;
            }
            sum / all
        };
        let len = self.knots[self.knots.len() - 1][0];
        self.tuned(&self.free(), len, &more)
    }

    /// Along the board from the coupled part's end to the ports' side.
    fn lead(&self, k: &[f64; 3]) -> f64 {
        let (r, lean) = (self.radius(), self.ask.lean());
        let rise = self.ask.apart / 2.0 - (k[1] + k[2]) / 2.0;
        let turned = 2.0 * r * (1.0 - lean.cos());
        2.0 * r * lean.sin() + (rise - turned).max(0.0) / lean.tan() + self.ask.feed
    }

    /// Out from the coupled part's end `k`: a bend away, a slope, a bend
    /// back, and straight on to the port. Points and widths.
    fn out(&self, k: &[f64; 3], dir: f64) -> Vec<[f64; 3]> {
        let (r, lean) = (self.radius(), self.ask.lean());
        let y = (k[1] + k[2]) / 2.0;
        let yp = self.ask.apart / 2.0;
        let end = self.lead(k);
        let back = end - self.ask.feed;
        let mut o = Vec::new();
        for i in 1..=TURN {
            let u = i as f64 / TURN as f64;
            let t = u * lean;
            let w = k[1] + (self.w0 - k[1]) * u;
            o.push([k[0] + dir * r * t.sin(), y + r * (1.0 - t.cos()), w]);
        }
        for i in 0..=TURN {
            let t = (1.0 - i as f64 / TURN as f64) * lean;
            o.push([
                k[0] + dir * (back - r * t.sin()),
                yp - r * (1.0 - t.cos()),
                self.w0,
            ]);
        }
        o.push([k[0] + dir * end, yp, self.w0]);
        o
    }

    /// The upper line's middle from port to port, with its width, and which
    /// points begin and end the coupled part.
    fn trail(&self) -> (Vec<[f64; 3]>, usize, usize) {
        let n = self.knots.len();
        let mut p: Vec<[f64; 3]> = self.out(&self.knots[0], -1.0).into_iter().rev().collect();
        let first = p.len();
        p.extend(self.knots.iter().map(|k| [k[0], (k[1] + k[2]) / 2.0, k[1]]));
        let last = p.len() - 1;
        p.extend(self.out(&self.knots[n - 1], 1.0));
        (p, first, last)
    }

    /// The upper line cut straight up at each point along it: where, and
    /// its lower and upper edge; `thin`: of the thin strip that does as it
    /// does, thickness and all.
    fn cuts(&self, thin: bool) -> Vec<[f64; 3]> {
        let (p, first, last) = self.trail();
        let n = p.len();
        (0..n)
            .map(|i| {
                let (a, b) = (p[i.max(1) - 1], p[(i + 1).min(n - 1)]);
                // Along the coupled part the gap is as designed; the ends
                // stand square on the board's edge.
                let lean = if (first..=last).contains(&i) || i == 0 || i == n - 1 {
                    1.0
                } else {
                    (b[0] - a[0]).hypot(b[1] - a[1]) / (b[0] - a[0])
                };
                let h = p[i][2] / 2.0 * lean;
                let u = &self.ask.sub;
                let t = if thin { u.t } else { 0.0 };
                let [near, far] = grown(u.h, t, p[i][2], 2.0 * (p[i][1] - h)).map(|g| g * lean);
                [p[i][0], p[i][1] - h - near, p[i][1] + h + far]
            })
            .collect()
    }

    /// The upper line's outline; the lower is its mirror image.
    pub fn line(&self) -> Vec<[f64; 2]> {
        self.outline(false)
    }

    fn outline(&self, thin: bool) -> Vec<[f64; 2]> {
        let c = self.cuts(thin);
        let flanks = self.flanks();
        let mut top: Vec<[f64; 2]> = Vec::new();
        let (from, to) = match flanks[..] {
            [a, .., b] => (a, b),
            _ => (f64::MAX, f64::MAX),
        };
        top.extend(
            c.iter()
                .filter(|c| c[0] < from - 1e-6)
                .map(|c| [c[0], c[2]]),
        );
        if from < f64::MAX {
            top.push([from, edges(&c, from)[1]]);
        }
        for (k, x) in flanks.windows(2).enumerate() {
            let off = self.teeth() / 2.0 * if k % 2 == 0 { 1.0 } else { -1.0 };
            let (a, b) = (x[0], x[1]);
            top.push([a, edges(&c, a)[1] + off]);
            let within = c.iter().filter(|c| c[0] > a + 1e-6 && c[0] < b - 1e-6);
            top.extend(within.map(|c| [c[0], c[2] + off]));
            top.push([b, edges(&c, b)[1] + off]);
        }
        if to < f64::MAX {
            top.push([to, edges(&c, to)[1]]);
        }
        top.extend(c.iter().filter(|c| c[0] > to + 1e-6).map(|c| [c[0], c[2]]));
        if to == f64::MAX {
            top = c.iter().map(|c| [c[0], c[2]]).collect();
        }
        (c.iter().map(|c| [c[0], c[1]]))
            .chain(top.into_iter().rev())
            .collect()
    }

    /// The teeth's depth: no more than leaves the line most of its width,
    /// and none on a coupler hardly longer than they are.
    fn teeth(&self) -> f64 {
        let n = self.knots.len();
        let long = self.knots[n - 1][0] - self.knots[0][0];
        if long < 3.0 * TOOTH * self.ask.sub.h * TEETH as f64 {
            return 0.0;
        }
        self.ask.teeth.clamp(0.0, 0.8 * self.knots[0][1])
    }

    /// Where the teeth's sides are along the board: a tooth first, a tooth
    /// last.
    fn flanks(&self) -> Vec<f64> {
        if self.teeth() <= 0.0 {
            return Vec::new();
        }
        let from = self.knots[0][0];
        let w = TOOTH * self.ask.sub.h;
        (0..2 * TEETH).map(|k| from + w * k as f64).collect()
    }

    /// The start mesh of one half (`part`), along its line.
    fn mesh(&self) -> crate::fem3d::Mesh {
        let f = self.frame();
        let h = self.ask.sub.h;
        let cuts = self.cuts(true);
        let step = C0 / 1e6 / self.ask.hi / self.ask.sub.er.sqrt() / 7.0;
        let mut x = vec![cuts[0][0]];
        let mut at: Vec<f64> = cuts.iter().map(|c| c[0]).collect();
        let flanks = self.flanks();
        at.extend(&flanks);
        at.extend(flanks.windows(2).map(|f| (f[0] + f[1]) / 2.0));
        at.sort_by(f64::total_cmp);
        at.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        for c in at.windows(2) {
            let n = ((c[1] - c[0]) / step).ceil().max(1.0);
            x.extend((1..=n as usize).map(|i| c[0] + (c[1] - c[0]) * i as f64 / n));
        }
        // Across: 0 to 1 below the line, 1 to 2 on it, 2 to 3 above it.
        // Fine about the strip's edges, where the field has no bound: a
        // coarse mesh there gives the two ways to travel two speeds, and
        // that difference is all that reaches the fourth port.
        // With teeth, 2 to 3 is from their roots to their tips, the plain
        // edge between, and 3 to 4 above.
        let a = self.teeth() / 2.0;
        let mut y = vec![0.0, 0.5, 0.85, 1.0, 1.03, 1.15, 1.5, 1.85];
        if a > 0.0 {
            y.extend([1.97, 2.0, 2.15, 2.4, 2.5, 2.6, 2.85]);
            y.extend([3.0, 3.007, 3.04, 3.15, 3.45, 4.0]);
        } else {
            y.extend([1.97, 2.0, 2.007, 2.04, 2.15, 2.45, 3.0]);
        }
        let z = [0.0, 0.25, 0.42, 0.48, 0.5, 0.52, 0.58, 0.75, 1.0].map(|z| z * h * MM);
        crate::fem3d::grid_warped(&x, &y, &z, |p| {
            let [lo, hi] = edges(&cuts, p[0]);
            let v = match p[1] {
                v if v <= 1.0 => lo * v,
                v if v <= 2.0 => lo + (hi - a - lo) * (v - 1.0),
                v if a > 0.0 && v <= 3.0 => hi - a + 2.0 * a * (v - 2.0),
                v if a > 0.0 => hi + a + (f[3] - hi - a) * (v - 3.0),
                v => hi + (f[3] - hi) * (v - 2.0),
            };
            [p[0] * MM, v * MM, p[2]]
        })
    }

    /// The board, mm.
    pub fn frame(&self) -> [f64; 4] {
        let a = &self.ask;
        let (first, last) = (&self.knots[0], &self.knots[self.knots.len() - 1]);
        let y = a.apart / 2.0 + 4.0;
        [-self.lead(first), -y, last[0] + self.lead(last), y]
    }

    /// Ground vias: everywhere but near the lines.
    pub fn fence(&self) -> Vec<[f64; 2]> {
        let f = self.frame();
        let (p, _, _) = self.trail();
        let step = (C0 / 1e6 / self.ask.hi / self.ask.sub.er.sqrt() / 4.5).clamp(0.8, 5.0);
        let clear = 1.1 * self.ask.sub.h + self.w0 / 2.0;
        let mut o = Vec::new();
        let m = 0.6;
        let (nx, ny) = (
            ((f[2] - f[0] - 2.0 * m) / step).floor(),
            ((f[3] - m) / step).floor(),
        );
        let dx = (f[2] - f[0] - 2.0 * m) / nx;
        for i in 0..=nx as usize {
            for j in 0..=ny as usize {
                let q = [f[0] + m + i as f64 * dx, f[3] - m - j as f64 * step];
                let near = p.windows(2).any(|p| {
                    crate::fdtd::seg_dist(q, [p[0][0], p[0][1]], [p[1][0], p[1][1]]) < clear
                });
                if !near && q[1] > 0.4 {
                    o.push(q);
                    o.push([q[0], -q[1]]);
                }
            }
        }
        o
    }

    /// Coupling's least and most, dB, and the most loss through, in the
    /// band, of S found elsewhere or its own; then the least directivity.
    pub fn worst(&self, of: &[(f64, S)]) -> [f64; 5] {
        let a = &self.ask;
        let mut w = [f64::MAX, f64::MIN, f64::MIN, f64::MAX, f64::MIN];
        for (f, s) in of {
            if *f < 0.999 * a.lo || *f > 1.001 * a.hi {
                continue;
            }
            for v in [db(s.s31), db(s.s42)] {
                w[0] = w[0].min(v);
                w[1] = w[1].max(v);
            }
            w[2] = w[2].max(-db(s.s21));
            w[3] = w[3].min(db(s.s31).min(db(s.s42)) - db(s.s41));
            w[4] = w[4].max(db(s.s11)).max(db(s.s22));
        }
        w
    }

    /// Its own S over the band and a little beyond.
    pub fn own(&self) -> Vec<(f64, S)> {
        let st = self.steps();
        (self.sweep(200).into_iter())
            .map(|f| (f, self.answer(&st, f)))
            .collect()
    }

    fn sweep(&self, n: u32) -> Vec<f64> {
        let a = &self.ask;
        let (lo, hi) = (0.5 * a.lo, 1.08 * a.hi);
        (0..=n)
            .map(|i| lo + (hi - lo) * f64::from(i) / f64::from(n))
            .collect()
    }

    pub fn sizes(&self) -> Vec<(String, String)> {
        let f = self.frame();
        let mut v: Vec<(String, String)> = Vec::new();
        let mut put = |k: &str, t: String| v.push((k.into(), t));
        put(
            "Board",
            format!("{:.1} x {:.1} mm", f[2] - f[0], f[3] - f[1]),
        );
        put("Ports' lines", format!("{:.2} mm wide", self.w0));
        for k in &self.knots {
            put(
                &format!("At {:.2} mm", k[0]),
                format!("{:.3} mm wide, {:.3} mm apart", k[1], k[2]),
            );
        }
        v
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut v = Vec::new();
        let s = self.knots[0][2];
        if s < 0.1 {
            v.push(format!(
                "The lines come within {s:.3} mm of each other: a thicker laminate, or less coupling."
            ));
        }
        let w = self.worst(&self.own());
        if w[1] - w[0] > 1.5 {
            v.push(format!(
                "The coupling varies by {:.1} dB over the band: longer lines.",
                w[1] - w[0]
            ));
        }
        v
    }

    /// The whole coupler, four wave ports.
    pub fn model(&self) -> crate::fem3d::Model {
        self.build(None, false)
    }

    /// Half of it: the upper line, both alike or opposite. Ports 1 and 2.
    fn part(&self, alike: bool) -> crate::fem3d::Model {
        self.build(Some(alike), true)
    }

    fn build(&self, part: Option<bool>, thin: bool) -> crate::fem3d::Model {
        use crate::antenna::{dbox, sheet};
        use crate::fem3d::{Copper, Mode, Model, Port, Wall};
        let f = self.frame();
        let s = &self.ask.sub;
        let up = self.outline(thin);
        let low: Vec<[f64; 2]> = up.iter().rev().map(|p| [p[0], -p[1]]).collect();
        let y0 = if part.is_some() { 0.0 } else { f[1] };
        let mut sheets = vec![sheet(s.h / 2.0, &up, 1)];
        if part.is_none() {
            sheets.push(sheet(s.h / 2.0, &low, 2));
        }
        let port = |i: usize, high: bool, lo: f64, hi: f64, signal: u32| Port {
            name: format!("P{i}"),
            axis: 0,
            high,
            lo: [lo * MM, 0.0],
            hi: [hi * MM, s.h * MM],
            mode: Mode::Tem { signal },
            deembed: 0.0,
            passive: false,
        };
        let mut ports = vec![port(1, false, 0.0, f[3], 1), port(2, true, 0.0, f[3], 1)];
        if part.is_none() {
            ports.push(port(3, false, f[1], 0.0, 2));
            ports.push(port(4, true, f[1], 0.0, 2));
        }
        let across = if part == Some(true) {
            Wall::Magnetic
        } else {
            Wall::Pec
        };
        Model {
            spec_ghz: None,
            lo: [f[0] * MM, y0 * MM, 0.0],
            hi: [f[2] * MM, f[3] * MM, s.h * MM],
            walls: [
                Wall::Pec,
                Wall::Pec,
                across,
                Wall::Pec,
                Wall::Pec,
                Wall::Pec,
            ],
            er: s.er,
            solids: vec![dbox([f[0], y0, 0.0], [f[2], f[3], s.h], s.er, s.tand)],
            sheets,
            ports,
            copper: Some(Copper {
                rough_um: s.rough,
                sigma: crate::filter_line::COPPER,
                walls: [false, false, false, false, true, true],
            }),
            lumped: Vec::new(),
        }
    }

    pub fn setup(&self, unknowns: usize) -> crate::fem3d::Setup {
        let f = self.frame();
        crate::fem3d::Setup {
            f_adapt: self.ask.hi,
            // Each solved: the phase turns many times over the band, and a
            // curve through few points goes astray; the sizes are smooth.
            sweep: self.sweep((0.4 * (f[2] - f[0])).clamp(12.0, 80.0) as u32),
            max_unknowns: unknowns,
            max_passes: 12,
            order: 2,
            delta_s: 0.005,
            interp_tol: 0.0,
            ..Default::default()
        }
    }

    /// Solved in 3D as two halves, the lines alike and opposite: the
    /// little that reaches the fourth port is then a difference of two
    /// clean numbers. S, and whether both meshes settled.
    pub fn solve(
        &self,
        unknowns: usize,
        progress: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(Vec<(f64, S)>, bool), String> {
        let mut set = self.setup(unknowns);
        set.start = Some(self.mesh());
        let mut one = |alike: bool| {
            let word = if alike { "alike" } else { "opposite" };
            crate::fem3d::solve(&self.part(alike), &set, |l| {
                progress(&format!("lines {word}: {l}"))
            })
        };
        let (e, o) = (one(true)?, one(false)?);
        let h = c(0.5, 0.0);
        let s = (e.f.iter().zip(e.s.iter().zip(&o.s)))
            .map(|(f, (e, o))| {
                (
                    *f,
                    S {
                        s11: (e[0] + o[0]) * h,
                        s21: (e[2] + o[2]) * h,
                        s31: (e[0] - o[0]) * h,
                        s41: (e[2] - o[2]) * h,
                        s22: (e[3] + o[3]) * h,
                        s42: (e[3] - o[3]) * h,
                    },
                )
            })
            .collect();
        Ok((s, e.converged && o.converged))
    }

    pub fn script(&self, name: &str, unknowns: usize) -> crate::hfss::Export {
        let mut set = self.setup(unknowns);
        set.sweep = self.sweep(148);
        // Settled low in the band too, twice over.
        set.also = vec![(self.ask.lo * self.ask.hi).sqrt()];
        let mut model = self.model();
        // The metal's middle midway between the planes.
        let t = self.ask.sub.t;
        for s in &mut model.sheets {
            s.at -= t / 2.0 * MM;
        }
        let opt = crate::hfss::Options {
            name: name.into(),
            copper: t,
            ..Default::default()
        };
        crate::hfss::script_with(&model, &set, "Trace: tapered coupler", &opt)
    }

    /// For Momentum in Keysight ADS, with S found in Trace beside it. The
    /// planes go on without end there, so it has no ground vias.
    pub fn momentum(&self, name: &str, of: &[(f64, S)]) -> String {
        let (f, up) = (self.frame(), self.line());
        let low = up.iter().rev().map(|p| [p[0], -p[1]]).collect();
        let middle = |x: f64| {
            let on: Vec<f64> = (up.iter())
                .filter(|p| (p[0] - x).abs() < 1e-6)
                .map(|p| p[1])
                .collect();
            on.iter().sum::<f64>() / on.len().max(1) as f64
        };
        let (l, r) = (middle(f[0]), middle(f[2]));
        // Some thirty of the many frequencies.
        let step = of.len().div_ceil(30).max(1);
        let seen = (of.iter().step_by(step))
            .map(|(f, s)| (*f, [s.s11, s.s21, s.s31, s.s41].map(db).to_vec()))
            .collect();
        let flat = crate::ads::Flat {
            sub: &self.ask.sub,
            z0: self.ask.z0,
            metal: vec![up, low],
            ports: vec![
                [f[0], l, 180.0],
                [f[2], r, 0.0],
                [f[0], -l, 180.0],
                [f[2], -r, 0.0],
            ],
            band: [self.ask.lo, self.ask.hi],
            seen,
        };
        crate::ads::momentum(&flat, name)
    }

    /// S as a .s4p file.
    pub fn touchstone(&self, of: &[(f64, S)]) -> String {
        use std::fmt::Write;
        let mut o = format!(
            "! Coupler designed in Trace: 1 in, 2 through, 3 coupled, 4 isolated\n# GHz S RI R {}\n",
            self.ask.z0
        );
        for (f, s) in of {
            let rows = [
                [s.s11, s.s21, s.s31, s.s41],
                [s.s21, s.s22, s.s41, s.s42],
                [s.s31, s.s41, s.s11, s.s21],
                [s.s41, s.s42, s.s21, s.s22],
            ];
            for (i, r) in rows.iter().enumerate() {
                if i == 0 {
                    let _ = write!(o, "{f:.6}");
                }
                for v in r {
                    let _ = write!(o, " {:.7} {:.7}", v.re, v.im);
                }
                o.push('\n');
            }
        }
        o
    }

    /// A board of its own: planes outside, the lines within.
    pub fn to_board(&self) -> crate::Board {
        use crate::divider::{area, bare_board, via};
        let f = self.frame();
        let mut b = bare_board(&self.ask.sub, &f);
        let up = self.line();
        for (i, name) in ["MAIN", "COUPLED"].iter().enumerate() {
            b.nets.push(crate::Net {
                name: (*name).into(),
                ..Default::default()
            });
            let y = if i == 0 { 1.0 } else { -1.0 };
            let l = up.iter().map(|p| [p[0], p[1] * y]).collect();
            area(&mut b, 1, 1 + i as u32, vec![l]);
        }
        for l in [0, 2] {
            area(&mut b, l, 0, vec![corners(&f)]);
        }
        for v in self.fence() {
            via(&mut b, v, 0.3, 0.6);
        }
        crate::connectivity::analyse(&mut b);
        b.rules = crate::rules::filled(&b);
        b
    }
}

/// S from a Touchstone file with this coupler's four ports.
pub fn from_network(n: &crate::touchstone::Network) -> Result<Vec<(f64, S)>, String> {
    if n.ports != 4 {
        return Err("a file with four ports (.s4p) is needed".into());
    }
    Ok((n.f.iter().zip(&n.s))
        .map(|(f, s)| {
            let s = |a: usize, b: usize| {
                let v = s[(a - 1) * 4 + b - 1];
                c(v.re, v.im)
            };
            (
                *f,
                S {
                    s11: s(1, 1),
                    s21: s(2, 1),
                    s31: s(3, 1),
                    s41: s(4, 1),
                    s22: s(2, 2),
                    s42: s(4, 2),
                },
            )
        })
        .collect())
}

/// Levenberg and Marquardt.
pub(crate) fn least_squares(
    f: &dyn Fn(&[f64]) -> Vec<f64>,
    mut x: Vec<f64>,
    rounds: usize,
) -> Vec<f64> {
    let n = x.len();
    let sum = |r: &[f64]| r.iter().map(|v| v * v).sum::<f64>();
    let mut r = f(&x);
    let mut damp = 1e-2;
    for _ in 0..rounds {
        let col: Vec<Vec<f64>> = (0..n)
            .map(|i| {
                let mut p = x.clone();
                p[i] += 1e-4;
                f(&p).iter().zip(&r).map(|(a, b)| (a - b) / 1e-4).collect()
            })
            .collect();
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        let was = sum(&r);
        let mut better = false;
        for _ in 0..8 {
            // (JᵀJ + damp diag) d = -Jᵀr, by elimination.
            let mut m: Vec<Vec<f64>> = (0..n)
                .map(|i| {
                    let mut row: Vec<f64> = (0..n).map(|j| dot(&col[i], &col[j])).collect();
                    row[i] *= 1.0 + damp;
                    row[i] += 1e-9;
                    row.push(-dot(&col[i], &r));
                    row
                })
                .collect();
            for i in 0..n {
                let top = m[i].clone();
                for row in m.iter_mut().skip(i + 1) {
                    let k = row[i] / top[i];
                    row.iter_mut().zip(&top).for_each(|(a, b)| *a -= k * b);
                }
            }
            let mut d = vec![0.0; n];
            for i in (0..n).rev() {
                let s: f64 = (i + 1..n).map(|j| m[i][j] * d[j]).sum();
                d[i] = (m[i][n] - s) / m[i][i];
            }
            let p: Vec<f64> = x
                .iter()
                .zip(&d)
                .map(|(a, b)| a + b.clamp(-0.4, 0.4))
                .collect();
            let q = f(&p);
            if sum(&q) < was {
                (x, r) = (p, q);
                damp *= 0.3;
                better = true;
                break;
            }
            damp *= 4.0;
        }
        if !better || was - sum(&r) < 1e-5 * was {
            break;
        }
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cohns_strips() {
        // Far apart each is on its own; and what is asked for comes out.
        let a = Ask::default();
        let [e, o] = pair(3.0, 1.524, 1.0, 12.0);
        assert!((e - o).abs() < 1e-6 && (e - alone(3.0, 1.524, 1.0)).abs() < 1e-6);
        let [w, s] = a.strips(0.1);
        let [e, o] = a.pair(w, s);
        assert!((e * o - 2500.0).abs() < 0.1 && ((e / o).ln() - 0.2).abs() < 1e-4);
    }

    #[test]
    fn thick_strips() {
        // Against finite differences of the cross-section.
        for (t, w, s, e, o) in [
            (0.017, 0.91, 0.2356, 60.0, 38.75),
            (0.035, 0.951, 0.3934, 54.88, 40.59),
        ] {
            let mut a = Ask::default();
            a.sub.t = t;
            let [x, y] = a.pair(w, s);
            assert!(
                (x / e - 1.0).abs() < 0.004 && (y / o - 1.0).abs() < 0.004,
                "{x} {y}"
            );
        }
    }

    #[test]
    fn teeth_about_the_edge() {
        let area = |p: &[[f64; 2]]| {
            let n = p.len();
            let two = |i: usize| p[i][0] * p[(i + 1) % n][1] - p[(i + 1) % n][0] * p[i][1];
            ((0..n).map(two).sum::<f64>() / 2.0).abs()
        };
        let ask = Ask {
            teeth: 0.5,
            ..Ask::default()
        };
        let m = design(&ask).unwrap();
        let bare = |teeth: f64| Made {
            ask: Ask { teeth, ..m.ask },
            ..m.clone()
        };
        let (with, without) = (m.line(), bare(0.0).line());
        // A tooth first and last, so one more than there are slits.
        let one = TOOTH * m.ask.sub.h * m.ask.teeth / 2.0;
        assert!((area(&with) - area(&without) - one).abs() < 1e-3);
        let long = |p: &[[f64; 2]]| p.iter().map(|p| p[1]).fold(0.0, f64::max);
        assert!((long(&with) - long(&without)).abs() < 1e-9);
        // Never through the line.
        assert!(bare(9.0).teeth() < 0.81 * m.knots[0][1]);
    }

    #[test]
    fn one_to_eighteen() {
        let m = design(&Ask::default()).unwrap();
        let w = m.worst(&m.own());
        assert!(w[0] > -20.9 && w[1] < -19.3, "{w:?}");
        assert!(w[2] < 1.2 && m.knots[0][2] > 0.15, "{w:?}");
        // The same from its other end: all that does not go through.
        let s = m.s(6.0);
        assert!((size(s.s31) / size(s.s42) - 1.0).abs() < 0.12);
        // Its outline turns nowhere on itself, and the board has it all.
        let b = m.to_board();
        assert_eq!(b.nets.len(), 3);
        assert!(b.geometry.vias.len() > 100);
        assert_eq!(m.model().ports.len(), 4);
    }
}
