//! A comb-line filter in a milled box, as they are bought: posts in cavities
//! of their own, two rows of them, walls between with a window where the
//! wave goes on, a tuning screw over each post and a wire from each
//! connector to the first and last post.
//!
//! Dimensioned by port tuning: the whole box is solved in 3D with a port
//! between every post and the lid. With those ports shorted nothing
//! resonates, so three frequencies tell the box's admittances over the
//! band; from them come, without a fit, what every screw still lacks, every
//! coupling and how hard the connectors pull. Windows, taps and screws are
//! moved by that and the box is solved again.

use crate::fem3d::{c64, Copper, Fill, Lumped, Mode, Model, Port, Setup, Shape, Solid, Wall};
use crate::filter::Band;
use crate::hfss::{script_with, Export, Fillet, Options};
use std::f64::consts::PI;

const C0: f64 = 299_792_458.0;
const E0: f64 = 8.854_187_8e-12;
const MM: f64 = 1e-3;

/// What is chosen, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxSpec {
    pub band: Band,
    /// The ports' impedance.
    pub z0: f64,
    /// Each cavity's side.
    pub side: f64,
    /// From floor to lid.
    pub high: f64,
    /// The walls between cavities.
    pub wall: f64,
    /// Post, the bore in its top and the screw in that.
    pub post: f64,
    pub bore: f64,
    pub screw: f64,
    /// The connector's wire.
    pub wire: f64,
    /// The skin's conductivity, S/m, and roughness, um.
    pub sigma: f64,
    pub rough: f64,
    /// The radius a milling cutter leaves in each cavity's corners (0:
    /// square).
    pub corner: f64,
    /// The hole through the outer wall round each connector's wire: air, to
    /// an SMA jack whose PTFE and pin end flush with its flange (0: ideal
    /// ports at the wall's inside).
    pub hole: f64,
    /// The outer wall's thickness.
    pub skin: f64,
}

/// An SMA jack's pin and PTFE, mm, and how much of them a model has.
const PIN: f64 = 1.27;
const PTFE: f64 = 4.1;
const JACK: f64 = 2.0;
/// The hole's length in the search's models.
const LINE: f64 = 1.5;
const PTFE_ER: f64 = 2.1;
/// The side of the square notch that does to the field in a corner what a
/// rounding of radius 1 does (the energy of a 2D field, both ways).
const NOTCH: f64 = 0.38;

impl BoxSpec {
    /// A box for a band: smaller parts of a wave where the wave is long,
    /// as they are made.
    pub fn new(band: Band) -> BoxSpec {
        let wave = C0 / (band.f0() * 1e9) * 1e3;
        let r = |v: f64| (v * 10.0).round() / 10.0;
        let s = wave / 345.0;
        let side = r(28.0 * s.powf(0.55));
        let post = r(0.36 * side);
        // A metric screw that leaves the bore a wall and itself room.
        let screw = [1.0, 1.2, 1.6, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0]
            .into_iter()
            .rfind(|d| *d <= 0.42 * post)
            .unwrap_or(1.0);
        BoxSpec {
            band,
            z0: 50.0,
            side,
            high: r(43.0 * s.powf(0.92)),
            wall: r((0.1 * side).max(1.5)),
            post,
            bore: r(screw + (0.2 * post).max(0.8)),
            screw,
            wire: r((0.12 * post).max(0.6)),
            sigma: 6.1e7,
            rough: 0.0,
            corner: 0.0,
            hole: 0.0,
            skin: 3.0,
        }
    }

    /// The hole that keeps the wire's line at 50 ohm, to a tenth of a mm.
    pub fn hole_50(&self) -> f64 {
        (self.wire * (50.0_f64 / 59.96).exp() * 10.0).round() / 10.0
    }
}

/// Which model of the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// Square posts, a capacitor in place of each screw, a port at each:
    /// the search's.
    Tune,
    /// The box with its screws, in square metal of the round one's
    /// capacitance, and the same ports: sets the screws.
    Screws,
    /// The box as made, with a port between every post's rim and the lid.
    Ports,
    /// The box as made: two ports.
    Made,
}

/// The filter: its cavities along the wave's way.
#[derive(Clone, Debug)]
pub struct BoxFilter {
    pub spec: BoxSpec,
    /// All posts' length from the floor.
    pub post: f64,
    /// Each screw, from the lid down.
    pub screw: Vec<f64>,
    /// Each window between a cavity and the next.
    pub window: Vec<f64>,
    /// The wires' height over the floor: in and out.
    pub tap: [f64; 2],
    /// What stands for the screws while the box is solved: a capacitor
    /// over each post, pF, that brings it near the band, so that every
    /// cavity fills and the mesh follows.
    load: f64,
    /// What the last solve showed.
    pub seen: Option<Seen>,
    /// What a box known to be right reads as, in place of the band's own
    /// couplings and of screws that lack nothing: what the reading is off
    /// by goes out of the comparison.
    aim: Option<Aim>,
}

#[derive(Clone, Debug)]
struct Aim {
    lacks: Vec<f64>,
    k: Vec<f64>,
    qe: [f64; 2],
}

/// The box as its ports see it.
#[derive(Clone, Debug)]
pub struct Seen {
    /// The solved frequencies and there the admittances: the connectors
    /// first, then each post's gap; row by row.
    f: Vec<f64>,
    y: Vec<Vec<c64>>,
    n: usize,
    /// Capacitance each screw still lacks, pF.
    pub lacks: Vec<f64>,
    /// Coupling coefficients, one to the next.
    pub k: Vec<f64>,
    /// The connectors' external Q.
    pub qe: [f64; 2],
    pub unknowns: usize,
    pub delta_s: f64,
}

/// `a` (n by n, row by row) over `b` (n by m), in place; false if singular.
fn gauss(n: usize, m: usize, a: &mut [c64], b: &mut [c64]) -> bool {
    for k in 0..n {
        let Some(p) =
            (k..n).max_by(|i, j| (a[i * n + k].norm_sqr()).total_cmp(&a[j * n + k].norm_sqr()))
        else {
            return false;
        };
        if a[p * n + k].norm_sqr() < 1e-60 {
            return false;
        }
        for j in 0..n {
            a.swap(k * n + j, p * n + j);
        }
        for j in 0..m {
            b.swap(k * m + j, p * m + j);
        }
        let d = c64::new(1.0, 0.0) / a[k * n + k];
        for i in 0..n {
            if i == k {
                continue;
            }
            let q = a[i * n + k] * d;
            for j in k..n {
                let v = a[k * n + j];
                a[i * n + j] -= q * v;
            }
            for j in 0..m {
                let v = b[k * m + j];
                b[i * m + j] -= q * v;
            }
        }
        for j in 0..m {
            b[k * m + j] *= d;
        }
        for j in k..n {
            a[k * n + j] *= d;
        }
    }
    true
}

/// A window at its widest, of the cavity's side.
const FULL: f64 = 0.98;

/// On the mill's own grid, 0.01 mm: lines of the mesh a micron apart would
/// be merged, and a wire there lose its port.
fn mill(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// The posts' ports: a light load on a resonance, ohm.
const LOOSE: f64 = 2000.0;
/// At most so many boxes solved in a design.
const ROUNDS: usize = 12;

impl BoxFilter {
    /// Where cavity `i` stands: its column and row. The way winds through
    /// the two rows, so that in and out lie at the box's two ends.
    fn place(i: usize) -> (usize, usize) {
        let c = i / 2;
        (
            c,
            if c.is_multiple_of(2) {
                i % 2
            } else {
                1 - i % 2
            },
        )
    }

    /// A box of known sizes, as `sizes` writes them: nothing solved.
    pub fn of_sizes(spec: BoxSpec, text: &str) -> Result<BoxFilter, String> {
        let n = spec.band.order;
        let read = |key: &str, many: usize| -> Result<Vec<f64>, String> {
            let line = (text.lines())
                .find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key))
                .ok_or(format!("no line `{key}=`"))?;
            let v: Result<Vec<f64>, _> = line.1.split(',').map(|v| v.trim().parse()).collect();
            let v = v.map_err(|e| format!("{key}: {e}"))?;
            if v.len() != many || v.iter().any(|v: &f64| !v.is_finite() || *v <= 0.0) {
                return Err(format!("{key}: {many} sizes are wanted"));
            }
            Ok(v)
        };
        let tap = read("wires", 2)?;
        Ok(BoxFilter {
            spec,
            post: read("posts", 1)?[0],
            screw: read("screws", n)?,
            window: read("windows", n - 1)?,
            tap: [tap[0], tap[1]],
            load: 0.0,
            seen: None,
            aim: None,
        })
    }

    /// What the search found, mm, for `of_sizes`.
    pub fn sizes(&self) -> String {
        let row = |v: &[f64]| {
            let v: Vec<String> = v.iter().map(|v| format!("{v:.4}")).collect();
            v.join(", ")
        };
        format!(
            "posts={}\nwindows={}\nscrews={}\nwires={}\n",
            row(&[self.post]),
            row(&self.window),
            row(&self.screw),
            row(&self.tap)
        )
    }

    /// (S11, S21) in dB at `f` GHz with the screws as they stand.
    pub fn as_set(&self, f: f64) -> [f64; 2] {
        let Some(q) = &self.seen else {
            return [0.0, -200.0];
        };
        q.response(f, &vec![0.0; q.lacks.len()], self.spec.z0, self.q())
            .map(|v| 20.0 * v.max(1e-10).log10())
    }

    pub fn order(&self) -> usize {
        self.spec.band.order
    }

    /// The inside, mm.
    pub fn size(&self) -> [f64; 3] {
        let s = &self.spec;
        let along = |n: usize| n as f64 * (s.side + s.wall) - s.wall;
        let n = self.order();
        [along(n.div_ceil(2)), along(n.min(2)), s.high]
    }

    /// Cavity `i`'s middle, mm.
    pub fn centre(&self, i: usize) -> [f64; 2] {
        let (c, r) = Self::place(i);
        let at = |k: usize| (k as f64) * (self.spec.side + self.spec.wall) + self.spec.side / 2.0;
        [at(c), at(r)]
    }

    /// A first box: right enough for the solves to start from.
    fn first(spec: BoxSpec) -> BoxFilter {
        let n = spec.band.order;
        let k = spec.band.couplings();
        BoxFilter {
            spec,
            post: mill(0.92 * spec.high),
            screw: vec![0.3 * spec.high; n],
            window: (k.iter())
                .map(|k| 2.0 * mill(spec.side * (k / 0.09).powf(0.36).clamp(0.15, 0.95) / 2.0))
                .collect(),
            tap: [mill((0.95 * spec.high / spec.band.external_q()[0].sqrt()).min(0.4 * spec.high));
                2],
            load: 0.2,
            seen: None,
            aim: None,
        }
    }

    /// The 3D model.
    pub fn model(&self, view: View) -> Model {
        let s = &self.spec;
        let n = self.order();
        let size = self.size();
        let metal = |lo: [f64; 3], hi: [f64; 3], net: u32| {
            let mut b = crate::antenna::dbox(lo, hi, 1.0, 0.0);
            b.fill = Fill::Pec { net };
            b
        };
        // For the port tuning, square bars of the round ones' capacitance:
        // they lie on the mesh's own lines, so every box is meshed alike.
        let square = matches!(view, View::Tune | View::Screws);
        // Half a square's side for a rod, or for a bore, this wide.
        let rod_q = |d: f64| mill(if square { 1.695 * d / 4.0 } else { d / 2.0 });
        let bore_q = |d: f64| mill(if square { d / 0.5393 / 4.0 } else { d / 2.0 });
        let rod = |c: [f64; 2], d: f64, lo: f64, hi: f64, fill: Fill| {
            let shape = if square {
                let q = rod_q(d);
                Shape::Box {
                    lo: [(c[0] - q) * MM, (c[1] - q) * MM, lo * MM],
                    hi: [(c[0] + q) * MM, (c[1] + q) * MM, hi * MM],
                }
            } else {
                Shape::Cyl {
                    axis: 2,
                    c: c.map(|v| v * MM),
                    r: d / 2.0 * MM,
                    lo: lo * MM,
                    hi: hi * MM,
                }
            };
            Solid { shape, fill }
        };
        let mut solids = Vec::new();
        // The walls between neighbours: whole, or either side of a window.
        let used = |c: usize, r: usize| (0..n).find(|i| Self::place(*i) == (c, r));
        let step = s.side + s.wall;
        let cols = n.div_ceil(2);
        let wall = |solids: &mut Vec<Solid>,
                    a: Option<usize>,
                    b: Option<usize>,
                    lo: [f64; 2],
                    hi: [f64; 2]| {
            let open = match (a, b) {
                (Some(a), Some(b)) if a.abs_diff(b) == 1 => self.window[a.min(b)],
                _ => 0.0,
            };
            // Along the wall: the longer way of the two.
            let k = usize::from(hi[1] - lo[1] > hi[0] - lo[0]);
            let mid = (lo[k] + hi[k]) / 2.0;
            if open <= 0.0 {
                solids.push(metal([lo[0], lo[1], 0.0], [hi[0], hi[1], s.high], 0));
                return;
            }
            let (mut h1, mut l2) = (hi, lo);
            h1[k] = mid - open / 2.0;
            l2[k] = mid + open / 2.0;
            solids.push(metal([lo[0], lo[1], 0.0], [h1[0], h1[1], s.high], 0));
            solids.push(metal([l2[0], l2[1], 0.0], [hi[0], hi[1], s.high], 0));
        };
        for c in 0..cols {
            let x = c as f64 * step;
            if n > 1 {
                wall(
                    &mut solids,
                    used(c, 0),
                    used(c, 1),
                    [x, s.side],
                    [x + s.side, s.side + s.wall],
                );
            }
            for r in 0..size[1].div_euclid(s.side) as usize {
                if c + 1 < cols {
                    let y = r as f64 * step;
                    wall(
                        &mut solids,
                        used(c, r),
                        used(c + 1, r),
                        [x + s.side, y],
                        [x + step, y + s.side],
                    );
                }
            }
            // Where walls cross, and a corner no cavity needs.
            if c + 1 < cols && n > 1 {
                solids.push(metal(
                    [x + s.side, s.side, 0.0],
                    [x + step, s.side + s.wall, s.high],
                    0,
                ));
            }
            for r in 0..n.min(2) {
                if used(c, r).is_none() {
                    let y = r as f64 * step;
                    solids.push(metal([x, y, 0.0], [x + s.side, y + s.side, s.high], 0));
                }
            }
        }
        // A cutter's roundings, as notches that do the same.
        let q = mill(NOTCH * s.corner);
        if q > 0.0 {
            for (c, _) in self.corners() {
                let mid = |k: usize| c[k] + if c[k] < self.middle(c)[k] { q } else { -q };
                let far = [mid(0), mid(1)];
                let lo = [c[0].min(far[0]), c[1].min(far[1]), 0.0];
                let hi = [c[0].max(far[0]), c[1].max(far[1]), s.high];
                solids.push(metal(lo, hi, 0));
            }
        }
        let air = Fill::Dielectric { er: 1.0, tand: 0.0 };
        let mut lumped = Vec::new();
        for i in 0..n {
            let c = self.centre(i);
            let net = i as u32 + 1;
            solids.push(rod(c, s.post, 0.0, self.post, Fill::Pec { net }));
            // The screw in its bore is a capacitor of its own: left out of
            // the port tuning, whose mesh is then free for the windows.
            if view == View::Tune {
                let er = 1.0 + self.load / self.gap_pf();
                let slab = Fill::Dielectric { er, tand: 0.0 };
                solids.push(rod(c, s.post, self.post, s.high, slab));
                let a = 0.25 * s.post;
                lumped.push(Lumped {
                    film: false,
                    name: format!("T{}", i + 1),
                    axis: 1,
                    z: c[1] * MM,
                    lo: [(c[0] - a) * MM, self.post * MM],
                    hi: [(c[0] + a) * MM, s.high * MM],
                    dir: 1,
                    r: LOOSE,
                });
                continue;
            }
            // The bore holds the screw at its deepest and a little more.
            if square {
                let q = bore_q(s.bore);
                let mut b = crate::antenna::dbox(
                    [c[0] - q, c[1] - q, self.floor()],
                    [c[0] + q, c[1] + q, self.post],
                    1.0,
                    0.0,
                );
                b.fill = air;
                solids.push(b);
            } else {
                solids.push(rod(c, s.bore, self.floor(), self.post, air));
            }
            let tip = s.high - self.screw[i];
            solids.push(rod(c, s.screw, tip, s.high, Fill::Pec { net: 0 }));
            if view != View::Made {
                lumped.push(Lumped {
                    film: false,
                    name: format!("T{}", i + 1),
                    axis: 1,
                    z: c[1] * MM,
                    lo: [(c[0] + bore_q(s.bore)) * MM, self.post * MM],
                    hi: [(c[0] + rod_q(s.post)) * MM, s.high * MM],
                    dir: 1,
                    r: LOOSE,
                });
            }
        }
        // The connectors: a wire from the post to just short of the wall,
        // the port across what is left.
        let a = mill(0.425 * s.wire);
        let short = mill((0.2 * (s.side - s.post) / 2.0).min(s.wire));
        let mut ends = Vec::new();
        let mut ports = Vec::new();
        let (mut lo, mut hi) = ([0.0; 3], size);
        if s.hole > 0.0 {
            // The outer walls the wires go through, and the floor: the
            // jack's PTFE reaches below the box's inside.
            // The search has a short piece of the hole alone, a matched
            // line: the jack's pin beside it would leave the mesh a gap of
            // a tenth of a mm (600 k unknowns for three posts).
            let t = if square { LINE } else { s.skin + JACK };
            let low = self.tap[0].min(self.tap[1]) - PTFE / 2.0 - 0.3;
            (lo[0], hi[0]) = (-t, size[0] + t);
            let mut blocks = vec![
                ([lo[0], 0.0, lo[2]], [0.0, size[1], size[2]]),
                ([size[0], 0.0, lo[2]], [hi[0], size[1], size[2]]),
            ];
            if !square {
                lo[2] = mill(low.min(-0.3));
                blocks.iter_mut().for_each(|b| b.0[2] = lo[2]);
                blocks.push(([0.0, 0.0, lo[2]], [size[0], size[1], 0.0]));
            }
            for (k, (a, b)) in blocks.into_iter().enumerate() {
                solids.insert(k, metal(a, b, 0));
            }
        }
        for (e, i) in [(0, 0), (1, n - 1)] {
            let (c, z) = (self.centre(i), self.tap[e]);
            if s.hole > 0.0 {
                let ptfe = Fill::Dielectric {
                    er: PTFE_ER,
                    tand: 0.0004,
                };
                let net = Fill::Pec { net: i as u32 + 1 };
                // Along the wire: the post, the wall's outside, the face.
                let t = if square { LINE } else { s.skin };
                let (post, out, face) = if e == 0 {
                    (c[0], -t, lo[0])
                } else {
                    (c[0], size[0] + t, hi[0])
                };
                let inside = if e == 0 { 0.0 } else { size[0] };
                let mut lie = |half: f64, d: f64, a: f64, b: f64, fill: Fill| {
                    let (a, b) = (a.min(b), a.max(b));
                    let shape = if square {
                        Shape::Box {
                            lo: [a, c[1] - half, z - half].map(|v| v * MM),
                            hi: [b, c[1] + half, z + half].map(|v| v * MM),
                        }
                    } else {
                        Shape::Cyl {
                            axis: 0,
                            c: [c[1] * MM, z * MM],
                            r: d / 2.0 * MM,
                            lo: a * MM,
                            hi: b * MM,
                        }
                    };
                    solids.push(Solid { shape, fill });
                };
                lie(bore_q(s.hole), s.hole, inside, out, air);
                if !square {
                    lie(bore_q(PTFE), PTFE, out, face, ptfe);
                    lie(rod_q(PIN), PIN, out, face, net);
                }
                lie(rod_q(s.wire), s.wire, post, out, net);
                let w = if square { s.hole } else { PTFE } / 2.0 + 0.1;
                ports.push(Port {
                    name: format!("P{}", e + 1),
                    axis: 0,
                    high: e == 1,
                    lo: [(c[1] - w) * MM, (z - w) * MM],
                    hi: [(c[1] + w) * MM, (z + w) * MM],
                    mode: Mode::Tem {
                        signal: i as u32 + 1,
                    },
                    deembed: 0.0,
                    passive: false,
                });
                continue;
            }
            // In at the low end of x; out at the high one, or where a lone
            // cavity leaves it.
            let (wire, gap) = if e == 0 {
                ([short, c[0]], [0.0, short])
            } else {
                ([c[0], size[0] - short], [size[0] - short, size[0]])
            };
            solids.push(metal(
                [wire[0], c[1] - a, z - a],
                [wire[1], c[1] + a, z + a],
                i as u32 + 1,
            ));
            ends.push(Lumped {
                film: false,
                name: format!("P{}", e + 1),
                axis: 1,
                z: c[1] * MM,
                lo: [gap[0] * MM, (z - a) * MM],
                hi: [gap[1] * MM, (z + a) * MM],
                dir: 0,
                r: s.z0,
            });
        }
        ends.extend(lumped);
        if view != View::Made {
            // Air where each metal goes: a dielectric's faces are always
            // mesh lines, a conductor's may be merged into a neighbour.
            let twins: Vec<Solid> = (solids.iter())
                .filter(|s| matches!(s.fill, Fill::Pec { .. }))
                .map(|s| Solid {
                    fill: air,
                    shape: s.shape.clone(),
                })
                .collect();
            solids.splice(0..0, twins);
        }
        Model {
            spec_ghz: None,
            lo: lo.map(|v| v * MM),
            hi: hi.map(|v| v * MM),
            walls: [Wall::Pec; 6],
            er: 1.0,
            solids,
            sheets: Vec::new(),
            ports,
            copper: (view == View::Made).then_some(Copper {
                rough_um: s.rough,
                sigma: crate::filter_line::COPPER,
                walls: if s.hole > 0.0 {
                    // The others are metal blocks' far sides.
                    [false, false, true, true, false, true]
                } else {
                    [true; 6]
                },
            }),
            lumped: ends,
        }
    }

    /// Every cavity's corners, and the middle of a cutter's rounding there.
    fn corners(&self) -> Vec<([f64; 2], [f64; 2])> {
        let (h, r) = (self.spec.side / 2.0, self.spec.corner);
        (0..self.order())
            .map(|i| self.centre(i))
            .flat_map(|c| {
                [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(a, b)| {
                    (
                        [c[0] + a * h, c[1] + b * h],
                        [c[0] + a * (h - r), c[1] + b * (h - r)],
                    )
                })
            })
            .collect()
    }

    /// The middle of the cavity that a corner belongs to.
    fn middle(&self, corner: [f64; 2]) -> [f64; 2] {
        let d = |c: [f64; 2]| (c[0] - corner[0]).hypot(c[1] - corner[1]);
        (0..self.order())
            .map(|i| self.centre(i))
            .min_by(|a, b| d(*a).total_cmp(&d(*b)))
            .unwrap_or(corner)
    }

    /// The HFSS script of the box, its corners truly round.
    pub fn script(&self, view: View, setup: &Setup, title: &str, opt: &Options) -> Export {
        let mut p = self.clone();
        let mut opt = opt.clone();
        if self.spec.corner > 0.0 {
            opt.fillets = (self.corners().into_iter())
                .map(|(at, mid)| Fillet {
                    at: at.map(|v| v * MM),
                    mid: mid.map(|v| v * MM),
                    z: [0.0, self.spec.high * MM],
                })
                .collect();
            p.spec.corner = 0.0;
        }
        script_with(&p.model(view), setup, title, &opt)
    }

    /// The bore's bottom over the floor.
    pub fn floor(&self) -> f64 {
        0.3 * self.post
    }

    /// The plain capacitance between a post's top and the lid, pF.
    fn gap_pf(&self) -> f64 {
        E0 * 1e9 * PI / 4.0 * self.spec.post.powi(2) / (self.spec.high - self.post)
    }

    /// How much a screw's depth adds in its bore, pF a mm.
    fn screw_pf(&self) -> f64 {
        2.0 * PI * E0 * 1e9 / (self.spec.bore / self.spec.screw).ln()
    }

    /// What the screw's bore takes from the post's top, pF.
    fn bore_pf(&self) -> f64 {
        E0 * 1e9 * PI / 4.0 * self.spec.bore.powi(2) / (self.spec.high - self.post)
    }

    /// The couplings and external Q wanted.
    fn wants(&self) -> (Vec<f64>, [f64; 2]) {
        let b = &self.spec.band;
        match &self.aim {
            Some(a) => (a.k.clone(), a.qe),
            None => (b.couplings(), b.external_q()),
        }
    }

    /// What each screw's post lacks, beside what it should, pF.
    fn short(&self) -> Vec<f64> {
        let Some(q) = &self.seen else {
            return Vec::new();
        };
        let aim = |i: usize| self.aim.as_ref().map_or(0.0, |a| a.lacks[i]);
        (q.lacks.iter().enumerate())
            .map(|(i, l)| l - aim(i))
            .collect()
    }

    /// How far off the last solve showed it: the worst coupling or
    /// external Q, as a ratio less one.
    pub fn off(&self) -> Option<f64> {
        let q = self.seen.as_ref()?;
        let (k, qe) = self.wants();
        Some(
            (q.k.iter().zip(k))
                .chain(q.qe.iter().zip(qe))
                .map(|(a, b)| (a / b - 1.0).abs())
                .fold(0.0, f64::max),
        )
    }

    /// The screws, from the capacitance the posts want.
    fn set_screws(&mut self) {
        let Some(q) = &self.seen else { return };
        let gap = self.spec.high - self.post;
        let (lost, per) = (self.bore_pf(), self.screw_pf());
        let deep = self.spec.high - self.floor() - 0.5;
        self.screw = (q.lacks.iter())
            .map(|c| (gap + (c + lost) / per).clamp(0.2, deep))
            .collect();
    }

    /// Moves windows, taps and (`posts`) the posts' length by what the last
    /// solve showed; `was` is the box before this one, whose solve tells
    /// how fast each window works.
    fn step(&mut self, was: Option<&BoxFilter>, posts: bool) {
        let Some(q) = self.seen.take() else { return };
        let s = self.spec;
        let (ks, qes) = self.wants();
        for (i, want) in ks.iter().enumerate() {
            let own = (q.k[i] / want).ln();
            let mut power = 3.0;
            if let Some((o, p)) = was.and_then(|p| Some((p.seen.as_ref()?, p))) {
                let dw = (self.window[i] / p.window[i]).ln();
                if dw.abs() > 0.03 {
                    power = ((q.k[i] / o.k[i]).ln() / dw).clamp(1.5, 6.0);
                }
            }
            let w = self.window[i] * (-own / power).clamp(-0.4, 0.4).exp();
            self.window[i] = w.clamp(0.05 * s.side, FULL * s.side);
        }
        for (e, want) in qes.iter().enumerate() {
            let t = self.tap[e] * (q.qe[e] / want).sqrt().clamp(0.5, 2.0);
            self.tap[e] = t.clamp(0.6 * s.wire, 0.9 * self.post);
        }
        let mean = q.lacks.iter().sum::<f64>() / q.lacks.len() as f64;
        self.load = mean.max(0.0);
        if posts {
            // Screws a fifth of the height into their bores, and room to
            // turn either way.
            let want = 0.2 * s.high * self.screw_pf() - self.bore_pf();
            let gap = s.high - self.post;
            let t = 2.0 * PI * s.band.f0() * 1e9 * self.post * MM / C0;
            let line = 2.0 * PI * E0 * 1e9 / (1.08 * s.side / s.post).ln();
            let rate = self.gap_pf() / gap + line / t.sin().powi(2);
            let d = ((mean - want) / rate).clamp(-0.12 * s.high, 0.12 * s.high);
            self.post = (self.post + d).clamp(0.4 * s.high, 0.96 * s.high);
            self.load = (mean - d * rate).max(0.0);
        }
        self.window
            .iter_mut()
            .for_each(|w| *w = 2.0 * mill(*w / 2.0));
        self.tap = self.tap.map(mill);
        self.post = mill(self.post);
    }

    /// Dimensions a filter: solves, moves, and solves again, on about
    /// `unknowns` for each post.
    pub fn design(
        spec: BoxSpec,
        unknowns: usize,
        progress: &mut dyn FnMut(&str) -> bool,
    ) -> Result<BoxFilter, String> {
        let n = spec.band.order;
        if !(2..=12).contains(&n) {
            return Err("A box takes 2 to 12 posts.".into());
        }
        let mut p = BoxFilter::first(spec);
        let mut was: Option<BoxFilter> = None;
        let mut best: Option<BoxFilter> = None;
        for round in 1..=ROUNDS {
            // The posts' length first, on a coarse mesh; then the rest.
            let coarse = round <= 4;
            let each = if coarse { unknowns / 2 } else { unknowns };
            p.look(View::Tune, each * n, progress)?;
            let off = p.off().unwrap_or(f64::MAX);
            if !off.is_finite() {
                break;
            }
            let mean = p
                .seen
                .as_ref()
                .map_or(0.0, |q| q.lacks.iter().sum::<f64>() / n as f64);
            let go = progress(&format!(
                "round {round}: couplings within {:.1} %, posts {:.3} mm, screws {mean:.3} pF",
                100.0 * off,
                p.post
            ));
            if !go {
                return Err("Stopped.".into());
            }
            if !coarse {
                if best
                    .as_ref()
                    .and_then(BoxFilter::off)
                    .is_none_or(|b| off < b)
                {
                    best = Some(p.clone());
                }
                if off < 0.025 {
                    break;
                }
            }
            // A window as wide as its cavity can do no more.
            let full = FULL * spec.side - 1e-6;
            if let Some(q) = &p.seen {
                let most = (p.window.iter().zip(&q.k).zip(spec.band.couplings()))
                    .find(|((w, k), want)| **w >= full && **k < 0.95 * want);
                if let (Some(((_, k), want)), true) = (most, round > 2) {
                    return Err(format!(
                        "Posts in cavities of their own couple by {k:.4} at most here, and this band needs {want:.4}: narrow it to about {:.0} MHz, make the cavities smaller (side=), or use cavity-combline.",
                        900.0 * k / want * (spec.band.hi - spec.band.lo)
                    ));
                }
            }
            let before = p.clone();
            p.step(was.as_ref(), round <= 3);
            was = Some(before);
        }
        let mut p = best.ok_or("No box found.")?;
        p.set_screws();
        Ok(p)
    }

    /// Sets the screws in the box itself: solves it with them in, turns
    /// them, and looks again. Its couplings stay as `design` read them, on
    /// a mesh that had only the windows to see to.
    pub fn tune(
        &mut self,
        unknowns: usize,
        progress: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        for _ in 0..5 {
            let mut p = self.clone();
            p.look(View::Screws, unknowns * self.order(), progress)?;
            let turned = p.turn();
            if !progress(&format!("round: screws turned by up to {turned:.3} mm")) {
                return Err("Stopped.".into());
            }
            self.screw = p.screw;
            if turned < 0.003 * self.spec.high {
                break;
            }
        }
        Ok(())
    }

    /// Moves this box until it reads as `right` does, a box known to be
    /// right that differs from it in a few details (square corners, ideal
    /// ports): both solved alike, so what the mesh and the square posts are
    /// off by is in both. One of `rounds` corrects by the first look and
    /// solves no more: enough for small details that HFSS sees next.
    pub fn follow(
        &mut self,
        right: &BoxFilter,
        rounds: usize,
        unknowns: usize,
        progress: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        let each = unknowns * self.order();
        let mut r = right.clone();
        r.look(View::Screws, each, progress)?;
        let q = r.seen.ok_or("The box to follow was not read.")?;
        self.aim = Some(Aim {
            lacks: q.lacks,
            k: q.k,
            qe: q.qe,
        });
        let mut was: Option<BoxFilter> = None;
        let mut best: Option<(f64, BoxFilter)> = None;
        for round in 1..=rounds.max(1) {
            self.look(View::Screws, each, progress)?;
            let off = self.off().unwrap_or(f64::MAX);
            let before = self.clone();
            let turned = self.turn();
            let go = progress(&format!(
                "round {round}: couplings within {:.1} %, screws within {turned:.3} mm",
                100.0 * off
            ));
            if !go {
                return Err("Stopped.".into());
            }
            if let (Some(q), Some(a)) = (&self.seen, &self.aim) {
                progress(&format!(
                    "round {round}: k {:.5?} for {:.5?}, Qe {:.2?} for {:.2?}, lacks {:.4?} for {:.4?} pF",
                    q.k, a.k, q.qe, a.qe, q.lacks, a.lacks
                ));
            }
            if rounds <= 1 {
                self.step(None, false);
                self.load = 0.0;
                return Ok(());
            }
            // A screw's depth counts about as a coupling: a hundredth of a
            // millimetre as one percent.
            let score = off.max(turned);
            if best.as_ref().is_none_or(|b| score < b.0) {
                best = Some((score, before.clone()));
            }
            if score < 0.01 {
                break;
            }
            self.step(was.as_ref(), false);
            self.load = 0.0;
            was = Some(before);
        }
        *self = best.ok_or("No box found.")?.1;
        // What is left to turn, turned.
        self.turn();
        Ok(())
    }

    /// Whether the box's details fit it.
    pub fn check(&self) -> Result<(), String> {
        let s = &self.spec;
        let widest = self.window.iter().copied().fold(0.0, f64::max);
        let free = (s.side - widest) / 2.0;
        if s.corner < 0.0 || s.corner > free {
            return Err(format!(
                "corner={}: 0 to {free:.2} mm, what the widest window leaves",
                s.corner
            ));
        }
        if s.hole != 0.0 && !(1.3 * s.wire..=PTFE - 0.5).contains(&s.hole) {
            return Err(format!(
                "hole={}: {:.1} to {:.1} mm round this wire (50 ohm: {:.1})",
                s.hole,
                1.3 * s.wire,
                PTFE - 0.5,
                s.hole_50()
            ));
        }
        if s.skin < 0.5 {
            return Err("skin=: 0.5 mm or more".into());
        }
        Ok(())
    }

    /// Unloaded Q of a post, about: the metal's loss on it and its walls.
    pub fn q(&self) -> f64 {
        let s = &self.spec;
        let mut c = crate::filter_rods::Cavity::new(s.band.f0());
        (c.b, c.rod, c.sigma, c.rough) = (s.side, s.post, s.sigma, s.rough);
        c.q(s.band.f0())
    }

    /// (S11, S21) in dB at `f` GHz with the screws tuned.
    pub fn response(&self, f: f64) -> [f64; 2] {
        let Some(q) = &self.seen else {
            return [0.0, -200.0];
        };
        let c: Vec<f64> = self.short().iter().map(|l| l - self.load).collect();
        q.response(f, &c, self.spec.z0, self.q())
            .map(|v| 20.0 * v.max(1e-10).log10())
    }

    /// The solve that `Seen` is read from.
    pub fn setup(&self, unknowns: usize) -> Setup {
        let (f0, w) = (self.spec.band.f0(), self.spec.band.fbw());
        let far = (2.0 * w).clamp(0.02, 0.15);
        Setup {
            f_adapt: f0,
            sweep: vec![f0 * (1.0 - far), f0, f0 * (1.0 + far)],
            max_unknowns: unknowns,
            max_passes: 12,
            // Couplings are a hundredth of what the ports send back.
            delta_s: 0.0002,
            // Cells of a sixth of a cavity: a wave is far longer.
            per_lambda: C0 / (f0 * 1e9) * 1e3 / self.spec.side * 6.0,
            z_ref: Some(50.0),
            order: 2,
            interp_tol: 0.0,
            ..Default::default()
        }
    }

    /// Solves the box with a port at every post and reads it.
    pub fn look(
        &mut self,
        view: View,
        unknowns: usize,
        progress: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        let sol = crate::fem3d::solve(&self.model(view), &self.setup(unknowns), |l| progress(l))?;
        let moved = sol.passes.last().and_then(|p| p.delta_s).unwrap_or(1.0);
        self.see(sol.f, &sol.s)?;
        if let Some(q) = &mut self.seen {
            (q.unknowns, q.delta_s) = (sol.unknowns, moved);
            if view == View::Tune {
                q.lacks.iter_mut().for_each(|l| *l += self.load);
            }
        }
        Ok(())
    }

    /// Reads S of the box with a port at every post (50 ohm, the
    /// connectors first) at three or more frequencies.
    pub fn see(&mut self, f: Vec<f64>, s: &[Vec<c64>]) -> Result<(), String> {
        let n = self.order() + 2;
        let one = c64::new(1.0, 0.0);
        if f.len() < 3 || s.iter().any(|s| s.len() != n * n) {
            return Err(format!("three frequencies and {n} ports are needed"));
        }
        // The first, the middle and the last.
        let pick = [0, f.len() / 2, f.len() - 1];
        let mut y = Vec::new();
        for i in pick {
            // Y = (1 + S)^-1 (1 - S) / 50.
            let mut a = s[i].clone();
            let mut b: Vec<c64> = a.iter().map(|v| -*v).collect();
            for k in 0..n {
                a[k * n + k] += one;
                b[k * n + k] += one;
            }
            if !gauss(n, n, &mut a, &mut b) {
                return Err("The solve's ports cannot be read.".into());
            }
            y.push(b.iter().map(|v| *v / 50.0).collect());
        }
        let mut seen = Seen {
            f: pick.map(|i| f[i]).to_vec(),
            y,
            n,
            lacks: Vec::new(),
            k: Vec::new(),
            qe: [0.0; 2],
            unknowns: 0,
            delta_s: 0.0,
        };
        seen.read(self.spec.band.f0(), self.spec.z0);
        self.seen = Some(seen);
        Ok(())
    }

    /// What `see` read has its screws in: no capacitors stand for them.
    pub fn loaded(&mut self) {
        self.load = 0.0;
    }

    /// Turns the screws by what a look at the box as made says they lack
    /// (pF); the furthest turn, mm.
    pub fn turn(&mut self) -> f64 {
        let per = self.screw_pf();
        let deep = self.spec.high - self.floor() - 0.5;
        let short = self.short();
        let mut most: f64 = 0.0;
        for (v, l) in self.screw.iter_mut().zip(&short) {
            most = most.max((l / per).abs());
            *v = mill((*v + l / per).clamp(0.2, deep));
        }
        most
    }

    /// Corrects the box by a look at it as made: turns the screws, and moves
    /// windows and wires where they are off by over 2 %. The furthest turn,
    /// mm. What was seen is of the box before, so it is dropped.
    pub fn correct(&mut self) -> f64 {
        let turned = self.turn();
        if self.off().is_some_and(|o| o.is_finite() && o > 0.02) {
            self.step(None, false);
        }
        self.load = 0.0;
        self.seen = None;
        turned
    }

    /// The box, posts, screws, lid and connectors' wires as a STEP file.
    pub fn step_file(&self, name: &str) -> Vec<u8> {
        use crate::connmodel::{Frame, Step};
        const SILVER: [u8; 3] = [200, 204, 210];
        const DARK: [u8; 3] = [60, 62, 68];
        const BRASS: [u8; 3] = [212, 175, 85];
        let (s, size) = (&self.spec, self.size());
        let up = |o: [f64; 3]| Frame {
            o,
            u: [1.0, 0.0, 0.0],
            v: [0.0, 1.0, 0.0],
            w: [0.0, 0.0, 1.0],
        };
        let base = up([0.0; 3]);
        let t = s.skin;
        let rect = |a: [f64; 2], b: [f64; 2]| vec![a, [b[0], a[1]], b, [a[0], b[1]]];
        let mut out = Step::default();
        let (lo, hi) = ([-t, -t], [size[0] + t, size[1] + t]);
        out.plate(&base, "Floor", SILVER, &rect(lo, hi), &[], [-t, 0.0]);
        let z = [0.0, s.high];
        for (a, b) in [(lo, [hi[0], 0.0]), ([lo[0], size[1]], hi)] {
            out.plate(&base, "Wall", SILVER, &rect(a, b), &[], z);
        }
        for (e, i, x) in [(0, 0, -t), (1, self.order() - 1, size[0])] {
            let f = Frame {
                o: [x, 0.0, 0.0],
                u: [0.0, 1.0, 0.0],
                v: [0.0, 0.0, 1.0],
                w: [1.0, 0.0, 0.0],
            };
            let hole = ([self.centre(i)[1], self.tap[e]], s.hole / 2.0);
            let holes = if s.hole > 0.0 { vec![hole] } else { Vec::new() };
            let side = rect([0.0, 0.0], [size[1], s.high]);
            out.plate(&f, "Wall", SILVER, &side, &holes, [0.0, t]);
        }
        // What a cutter leaves in the corners.
        if s.corner > 0.0 {
            for (at, mid) in self.corners() {
                let a0 = (at[1] - mid[1]).signum().atan2(0.0);
                let a1 = if at[0] > mid[0] {
                    0.0
                } else {
                    a0.signum() * PI
                };
                let mut round = vec![at];
                round.extend((0..=12).map(|k| {
                    let a = a0 + (a1 - a0) * f64::from(k) / 12.0;
                    [mid[0] + s.corner * a.cos(), mid[1] + s.corner * a.sin()]
                }));
                out.plate(&base, "Corner", SILVER, &round, &[], z);
            }
        }
        // The walls between cavities, as the model has them.
        let mut plain = self.clone();
        (plain.spec.corner, plain.spec.hole) = (0.0, 0.0);
        for b in plain.model(View::Made).solids {
            if let (Shape::Box { lo, hi }, Fill::Pec { net: 0 }) = (&b.shape, &b.fill) {
                let p = |v: &[f64; 3]| [v[0] / MM, v[1] / MM];
                out.plate(&base, "Wall", SILVER, &rect(p(lo), p(hi)), &[], z);
            }
        }
        let holes: Vec<([f64; 2], f64)> = (0..self.order())
            .map(|i| (self.centre(i), s.screw / 2.0))
            .collect();
        let lid = [s.high, s.high + 2.0];
        out.plate(&base, "Lid", DARK, &rect(lo, hi), &holes, lid);
        for (i, v) in self.screw.iter().enumerate() {
            let c = self.centre(i);
            let f = up([c[0], c[1], 0.0]);
            let (p, b, r) = (s.post / 2.0, s.bore / 2.0, s.screw / 2.0);
            let post = [
                [0.0, 0.0],
                [p, 0.0],
                [p, self.post],
                [b, self.post],
                [b, self.floor()],
                [0.0, self.floor()],
            ];
            out.turned(&f, "Post", SILVER, &post);
            let (tip, end) = (s.high - v, lid[1] + 3.0 + s.screw);
            out.turned(
                &f,
                "Screw",
                BRASS,
                &[[0.0, tip], [r, tip], [r, end], [0.0, end]],
            );
            // Its lock nut: a hexagon.
            let a = 0.95 * s.screw;
            let hex: Vec<[f64; 2]> = (0..6)
                .map(|k| (f64::from(k) * 60.0).to_radians())
                .map(|t| [c[0] + a * t.cos(), c[1] + a * t.sin()])
                .collect();
            let nut = [lid[1], lid[1] + 0.8 * s.screw];
            out.plate(&base, "Nut", BRASS, &hex, &[(c, r)], nut);
        }
        // The lid's own screws, and an SMA jack at either end.
        let edge = |n: f64| (n / 14.0).ceil().max(1.0) as usize;
        let (nx, ny) = (edge(size[0]), edge(size[1]));
        let (a, b) = (-t / 2.0, [size[0] + t / 2.0, size[1] + t / 2.0]);
        let along = |i: usize, n: usize, hi: f64| a + (hi - a) * i as f64 / n as f64;
        let mut heads: Vec<[f64; 2]> = Vec::new();
        for i in 0..=nx {
            heads.extend([a, b[1]].map(|y| [along(i, nx, b[0]), y]));
        }
        for i in 1..ny {
            heads.extend([a, b[0]].map(|x| [x, along(i, ny, b[1])]));
        }
        for c in heads {
            let head = [
                [0.0, lid[1]],
                [1.2, lid[1]],
                [1.2, lid[1] + 1.0],
                [0.0, lid[1] + 1.0],
            ];
            out.turned(&up([c[0], c[1], 0.0]), "Lid screw", DARK, &head);
        }
        for (e, i) in [(0, 0), (1, self.order() - 1)] {
            let (c, way) = (self.centre(i), if e == 0 { -1.0 } else { 1.0 });
            let x = if e == 0 { lo[0] } else { hi[0] };
            // A right-handed frame looking out of the box.
            let f = Frame {
                o: [x, c[1], self.tap[e]],
                u: [0.0, 0.0, -way],
                v: [0.0, 1.0, 0.0],
                w: [way, 0.0, 0.0],
            };
            // The flange stands clear of the ground the box lies on.
            let q = 4.0;
            let flange = [[-q, -q], [q, -q], [q, q], [-q, q]];
            // With a hole for its PTFE, that ends flush with the flange.
            let through = s.hole > 0.0;
            let bore = [([0.0, 0.0], PTFE / 2.0)];
            let bore = if through { &bore[..] } else { &[] };
            out.plate(&f, "SMA flange", BRASS, &flange, bore, [0.0, 1.6]);
            if through {
                let ring = [
                    [PIN / 2.0, 0.0],
                    [PTFE / 2.0, 0.0],
                    [PTFE / 2.0, 1.6],
                    [PIN / 2.0, 1.6],
                ];
                out.turned(&f, "PTFE", [240, 240, 234], &ring);
                let r = PIN / 2.0;
                let stub = [[0.0, 0.0], [r, 0.0], [r, 1.6], [0.0, 1.6]];
                out.turned(&f, "Pin", BRASS, &stub);
            }
            let shell = [[2.3, 1.6], [3.1, 1.6], [3.1, 9.5], [2.3, 9.5]];
            out.turned(&f, "SMA", BRASS, &shell);
            let ptfe = [[0.64, 1.6], [2.3, 1.6], [2.3, 7.6], [0.64, 7.6]];
            out.turned(&f, "PTFE", [240, 240, 234], &ptfe);
            let pin = [[0.0, 1.6], [0.64, 1.6], [0.64, 7.6], [0.0, 7.6]];
            out.turned(&f, "Pin", BRASS, &pin);
            // Its wire to the post, through the wall.
            let reach = c[0] - x;
            let r = s.wire / 2.0;
            let long = -reach * way + s.post / -2.0;
            let wire = [[0.0, -long], [r, -long], [r, 0.0], [0.0, 0.0]];
            out.turned(&f, "Wire", BRASS, &wire);
        }
        out.finish(name)
    }
}

impl Seen {
    /// The admittances at `f`, GHz (a parabola through the three solved).
    fn at(&self, f: f64) -> Vec<c64> {
        let x = &self.f;
        let l = |i: usize| -> f64 {
            (0..3)
                .filter(|j| *j != i)
                .map(|j| (f - x[j]) / (x[i] - x[j]))
                .product()
        };
        let w = [l(0), l(1), l(2)];
        (0..self.n * self.n)
            .map(|k| self.y[0][k] * w[0] + self.y[1][k] * w[1] + self.y[2][k] * w[2])
            .collect()
    }

    /// The posts' own admittances with the connectors closed by `z0`.
    fn posts(&self, f: f64, z0: f64) -> Vec<c64> {
        let (y, n) = (self.at(f), self.n);
        let m = n - 2;
        let g = c64::new(1.0 / z0, 0.0);
        let mut a = vec![y[0] + g, y[1], y[n], y[n + 1] + g];
        let mut b: Vec<c64> = (0..2)
            .flat_map(|i| (0..m).map(move |j| (i, j)))
            .map(|(i, j)| y[i * n + 2 + j])
            .collect();
        gauss(2, m, &mut a, &mut b);
        let mut out = Vec::with_capacity(m * m);
        for i in 0..m {
            for j in 0..m {
                let r = (i + 2) * n;
                out.push(y[r + 2 + j] - y[r] * b[j] - y[r + 1] * b[m + j]);
            }
        }
        out
    }

    fn read(&mut self, f0: f64, z0: f64) {
        let m = self.n - 2;
        let w = |f: f64| 2.0 * PI * f * 1e9;
        let d = 0.002 * f0;
        let (y, up, dn) = (
            self.posts(f0, z0),
            self.posts(f0 + d, z0),
            self.posts(f0 - d, z0),
        );
        let own = |v: &[c64], i: usize| v[i * m + i].im;
        self.lacks = (0..m).map(|i| -own(&y, i) / w(f0) * 1e12).collect();
        // Susceptance slopes with the screws' capacitance added.
        let slope: Vec<f64> = (0..m)
            .map(|i| {
                let c = self.lacks[i] * 1e-12;
                let rise = (own(&up, i) - own(&dn, i)) / (w(f0 + d) - w(f0 - d)) + c;
                w(f0) / 2.0 * rise
            })
            .collect();
        self.k = (0..m.saturating_sub(1))
            .map(|i| y[i * m + i + 1].im.abs() / (slope[i] * slope[i + 1]).sqrt())
            .collect();
        self.qe = [0, m - 1].map(|i| slope[i] / y[i * m + i].re.max(1e-12));
    }

    /// S11 and S21 (as sizes) with `c` pF more over each post and posts of
    /// unloaded Q `q`.
    pub fn response(&self, f: f64, c: &[f64], z0: f64, q: f64) -> [f64; 2] {
        let (y, n) = (self.at(f), self.n);
        let w = 2.0 * PI * f * 1e9;
        let g = c64::new(1.0 / z0, 0.0);
        let mut a = y;
        for (i, c) in c.iter().enumerate() {
            let k = (i + 2) * n + i + 2;
            // The slope stands for the energy that is lost from.
            let lost = if q > 0.0 { w * self.stored(i) / q } else { 0.0 };
            a[k] += c64::new(lost, w * c * 1e-12);
        }
        a[0] += g;
        a[n + 1] += g;
        let mut b = vec![c64::new(0.0, 0.0); n];
        b[0] = g * 2.0;
        if !gauss(n, 1, &mut a, &mut b) {
            return [1.0, 0.0];
        }
        [
            (b[0] - c64::new(1.0, 0.0)).norm_sqr().sqrt(),
            b[1].norm_sqr().sqrt(),
        ]
    }

    /// The capacitance that holds as much energy as post `i` does.
    fn stored(&self, i: usize) -> f64 {
        let (k, m) = ((i + 2) * self.n + i + 2, self.f.len() - 1);
        let w = |f: f64| 2.0 * PI * f * 1e9;
        let rise = (self.y[m][k].im - self.y[0][k].im) / (w(self.f[m]) - w(self.f[0]));
        (rise + self.lacks[i] * 1e-12) / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::Shape as Kind;

    fn spec(lo: f64, hi: f64, order: usize) -> BoxSpec {
        BoxSpec::new(Band {
            shape: Kind::Chebyshev(0.0436),
            order,
            lo,
            hi,
        })
    }

    #[test]
    fn a_look_corrects_the_box() {
        let band = Band {
            lo: 3.96,
            hi: 4.04,
            order: 3,
            shape: crate::filter::Shape::Chebyshev(0.1),
        };
        let text = "posts=9.79\nwindows=5.98, 5.98\nscrews=1.9, 1.8, 1.9\nwires=1.45, 1.45";
        let mut p = BoxFilter::of_sizes(BoxSpec::new(band), text).unwrap();
        let (want, qe) = (band.couplings(), band.external_q());
        p.seen = Some(Seen {
            f: Vec::new(),
            y: Vec::new(),
            n: 5,
            lacks: vec![0.05, 0.0, 0.05],
            k: want.iter().map(|k| k * 1.15).collect(),
            qe,
            unknowns: 0,
            delta_s: 0.0,
        });
        let before = p.clone();
        assert!(p.correct() > 0.0);
        assert!(p.screw[0] > before.screw[0] && p.screw[1] == before.screw[1]);
        assert!(p.window.iter().all(|w| *w < 5.9 && *w > 5.5));
        assert_eq!(p.tap, before.tap);
        assert!(p.seen.is_none());
    }

    #[test]
    fn sizes_come_back() {
        let band = Band {
            lo: 3.96,
            hi: 4.04,
            order: 3,
            shape: crate::filter::Shape::Chebyshev(0.1),
        };
        let text = "posts=9.79\nwindows=5.98, 5.26\nscrews=1.9, 1.8, 1.9\nwires=1.45, 1.44";
        let p = BoxFilter::of_sizes(BoxSpec::new(band), text).unwrap();
        let q = BoxFilter::of_sizes(p.spec, &p.sizes()).unwrap();
        assert_eq!(
            (p.post, &p.screw, &p.window, p.tap),
            (q.post, &q.screw, &q.window, q.tap)
        );
        assert!(BoxFilter::of_sizes(p.spec, "posts=9").is_err());
    }

    #[test]
    fn a_box_of_two_rows() {
        let p = BoxFilter::first(spec(3.97, 4.03, 5));
        // In at one end, out at the other; neighbours share a wall.
        let c: Vec<[f64; 2]> = (0..5).map(|i| p.centre(i)).collect();
        let step = p.spec.side + p.spec.wall;
        for w in c.windows(2) {
            let d = (w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1]);
            assert!((d - step).abs() < 1e-9);
        }
        assert!(c[0][0] < step && c[4][0] > 2.0 * step);
        assert_eq!(p.model(View::Made).lumped.len(), 2);
        assert_eq!(p.model(View::Ports).lumped.len(), 7);
        let step = String::from_utf8(p.step_file("box")).unwrap();
        assert_eq!(step.matches("'Post'").count(), 5);
        assert!(BoxFilter::design(spec(3.9, 4.1, 1), 1000, &mut |_| true).is_err());
    }

    #[test]
    fn a_box_as_it_is_milled() {
        let mut p = BoxFilter::first(spec(3.97, 4.03, 3));
        let plain = p.model(View::Made);
        assert!(plain.ports.is_empty() && plain.lo == [0.0; 3]);
        (p.spec.corner, p.spec.hole) = (1.5, p.spec.hole_50());
        assert!((p.spec.hole - 1.4).abs() < 1e-9);
        p.check().unwrap();
        for v in [View::Screws, View::Ports, View::Made] {
            let m = p.model(v);
            // Jacks at either end, the posts' own ports after them.
            assert_eq!(m.ports.len(), 2);
            assert!(!m.ports[0].high && m.ports[1].high);
            assert_eq!(m.lumped.len(), if v == View::Made { 0 } else { 3 });
            let t = if v == View::Screws { 1.5e-3 } else { 5e-3 };
            assert!((m.lo[0] + t).abs() < 1e-9);
            assert_eq!(m.lo[2] < -0.5e-3, v != View::Screws);
        }
        let s = p.script(View::Made, &p.setup(1000), "t", &Options::default());
        assert_eq!(s.script.matches("box(\"Corner").count(), 12);
        assert_eq!(s.script.matches("AssignWavePort").count(), 2);
        let step = String::from_utf8(p.step_file("box")).unwrap();
        assert_eq!(step.matches("'Corner'").count(), 12);
        p.spec.corner = 5.0;
        assert!(p.check().is_err());
        (p.spec.corner, p.spec.hole) = (0.0, 0.6);
        assert!(p.check().is_err());
    }

    /// A box made of ideal parts reads back as what it was made of.
    #[test]
    fn reads_what_the_ports_say() {
        let mut p = BoxFilter::first(spec(3.95, 4.05, 3));
        let b = p.spec.band;
        let (k, qe, f0) = (b.couplings(), b.external_q(), b.f0());
        let w0 = 2.0 * PI * f0 * 1e9;
        // Shunt resonators of 0.5 pF, 0.02 pF short of f0, joined by
        // inverters; the connectors through inverters too.
        let (c, less) = (0.5e-12, 0.02e-12);
        let slope = w0 * c;
        let f: Vec<f64> = [0.98, 1.0, 1.02].map(|v| v * f0).to_vec();
        let s: Vec<Vec<c64>> = (f.iter())
            .map(|f| {
                let w = 2.0 * PI * f * 1e9;
                let n = 5;
                let mut y = vec![c64::new(0.0, 0.0); n * n];
                for i in 0..3 {
                    let own = w * (c - less) - w0 * w0 * c / w;
                    y[(i + 2) * n + i + 2] = c64::new(0.0, own);
                }
                let mut join = |a: usize, b: usize, j: f64| {
                    y[a * n + b] = c64::new(0.0, j);
                    y[b * n + a] = c64::new(0.0, j);
                };
                join(2, 3, k[0] * slope);
                join(3, 4, k[1] * slope);
                join(0, 2, (slope / qe[0] / 50.0).sqrt());
                join(1, 4, (slope / qe[1] / 50.0).sqrt());
                // S = (1 + 50 Y)^-1 (1 - 50 Y).
                let mut a: Vec<c64> = y.iter().map(|v| *v * 50.0).collect();
                let mut b: Vec<c64> = a.iter().map(|v| -*v).collect();
                for i in 0..n {
                    a[i * n + i] += c64::new(1.0, 0.0);
                    b[i * n + i] += c64::new(1.0, 0.0);
                }
                assert!(gauss(n, n, &mut a, &mut b));
                b
            })
            .collect();
        p.see(f, &s).unwrap();
        assert!(p.off().unwrap() < 0.01, "{:?}", p.off());
        let q = p.seen.as_ref().unwrap();
        for l in &q.lacks {
            assert!((l - 0.02).abs() < 1e-4, "{l}");
        }
        // Tuned, it is the filter asked for: 20 dB down at the edges.
        for f in [b.lo, f0, b.hi] {
            let r = q.response(f, &q.lacks, 50.0, 0.0);
            assert!(r[0] < 0.115, "{f}: {r:?}");
        }
        assert!(p.turn() > 0.0);
    }

    #[test]
    #[ignore]
    fn a_box_designed() {
        let s = spec(3.96, 4.04, 3);
        let p = BoxFilter::design(s, 40_000, &mut |_| true).unwrap();
        assert!(p.off().unwrap() < 0.03);
        for f in [3.965, 4.0, 4.035] {
            assert!(p.response(f)[0] < -17.0);
        }
    }
}
