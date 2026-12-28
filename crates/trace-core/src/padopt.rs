//! Optimising a connector's signal pad on the board: its width and length,
//! the ground cut-out under it and how near its ground vias stand, against
//! S11 goals. Each trial makes the change on a copy of the board as real
//! edits (pad size, pour cutouts, moved vias), pours the copper again and
//! solves the cut-out about the pad with the 3D FEM. What wins can be put
//! on the board with the same edits.
//!
//! A surface connector itself is not modelled: it is a 50 ohm lumped port
//! from the pad to the ground copper beside it. S11 is seen from the line.
//!
//! The two pads of a differential pair change together, over one cut-out,
//! with a 100 ohm port between them; S11 is then the pair's own (Sdd11).
//! A through-hole pin of a coaxial connector is solved with a 50 ohm coax
//! standing on the board: its pad and the opening in the planes change.

use crate::antenna::{goal_fit, GoalFit, S11Goal};
use crate::edit::{apply_all, Edit, Prims, Shapes};
use crate::fem3d::{self, Fill, Lumped, Mode, Model, Port, Setup, Shape, Solid};
use crate::geometry::{LayerRef, Pad};
use crate::optimize::{self, Eval, Method, Space};
use crate::planar::{self, Part};
use crate::{Board, Length, Point, Polygon, Side};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;

type P = [f64; 2];
type C = crate::fdtd::Cx;
const MIL: f64 = 25.4e-6;
/// How far beside the pad its ground vias are looked for (mil).
const VIA_REACH: f64 = 80.0;
const NO_LINE: &str = "the pad's line does not run far enough over ground copper to be driven";

/// The dimensions that can be varied, in mil (`depth` counts layers).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Design {
    /// The pad across the line and along it.
    pub w: f64,
    pub l: f64,
    /// The ground cut-out's margin past the pad's edges, and how many
    /// copper layers under the pad it goes through (0: none).
    pub void: f64,
    pub depth: f64,
    /// From the pad's side edges to the centres of the nearest ground vias.
    pub via: f64,
}

impl Design {
    pub const KEYS: [&'static str; 5] = ["w", "l", "void", "depth", "via"];

    pub fn get(&self, k: &str) -> Option<f64> {
        Some(match k {
            "w" => self.w,
            "l" => self.l,
            "void" => self.void,
            "depth" => self.depth,
            "via" => self.via,
            _ => return None,
        })
    }

    pub fn set(&mut self, k: &str, v: f64) -> bool {
        match k {
            "w" => self.w = v,
            "l" => self.l = v,
            "void" => self.void = v,
            "depth" => self.depth = v.round(),
            "via" => self.via = v,
            _ => return false,
        }
        true
    }

    pub fn label(k: &str) -> &'static str {
        match k {
            "w" => "Pad width, across the line",
            "l" => "Pad length, along the line",
            "void" => "Ground cut-out past the pad's edges",
            "depth" => "Layers the cut-out goes through",
            "via" => "Pad's side edge to the nearest ground vias",
            _ => "",
        }
    }
}

/// One dimension offered, with limits and step.
#[derive(Clone, Debug)]
pub struct Vary {
    pub key: &'static str,
    pub on: bool,
    pub lo: f64,
    pub hi: f64,
    pub step: f64,
}

/// What is optimised.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// One surface pad.
    Single,
    /// Two pads side by side, of a pair's two nets.
    Pair { mate: usize, other: u32 },
    /// A coaxial connector's through-hole pin, its body on the top or the
    /// bottom of the board (mil).
    Pin {
        on_top: bool,
        pin_r: f64,
        bore_r: f64,
        body: f64,
    },
}

/// PTFE in a coaxial connector.
const PTFE: f64 = 2.1;
/// How much of the connector's coax stands on the board, and how far its
/// pin sticks out on the other side (mil).
const COAX: f64 = 120.0;
const TAIL: f64 = 40.0;
/// Pads of a pair further apart than this are two connectors' (mil).
const PAIR_REACH: f64 = 150.0;

/// A pad ready to optimise.
#[derive(Clone, Debug)]
pub struct PadJob {
    pub pad: usize,
    pub net: u32,
    /// The window solved (x0, y0, x1, y1 mil).
    pub win: [f64; 4],
    /// The pad as it is on the board.
    pub now: Design,
    /// What the line does: it leaves the pad along `axis`, upwards or not.
    pub axis: usize,
    pub up: bool,
    layer: u8,
    /// The connector's port: the sides of the pad (axis, up) it can be on,
    /// best first; none: across to the nearest ground pad.
    port: Vec<(usize, bool)>,
    /// Ground vias that move with `via`: (via, its side of the pad).
    vias: Vec<(usize, f64)>,
    /// Copper layers under the pad, nearest first; for a through-hole pin
    /// every layer but the line's.
    under: Vec<u8>,
    kind: Kind,
    /// Half the distance between a pair's pads (0: one pad).
    spread: f64,
}

fn mil(p: Point) -> P {
    [p.x.mil(), p.y.mil()]
}

/// A pad's half sizes along x and y (mil), for one turned by a multiple of
/// 90 degrees.
fn half(p: &Pad) -> Option<P> {
    let r = p.rotation_deg.rem_euclid(180.0);
    let (sx, sy) = (p.size_x.mil() / 2.0, p.size_y.mil() / 2.0);
    if !(0.5..=179.5).contains(&r) {
        Some([sx, sy])
    } else if (r - 90.0).abs() < 0.5 {
        Some([sy, sx])
    } else {
        None
    }
}

fn ring_of(p: &Pad) -> Vec<P> {
    if !p.outline.is_empty() {
        return p.outline.iter().map(|&q| mil(q)).collect();
    }
    let c = mil(p.at);
    let (s, co) = p.rotation_deg.to_radians().sin_cos();
    let (x, y) = (p.size_x.mil() / 2.0, p.size_y.mil() / 2.0);
    [(-x, -y), (x, -y), (x, y), (-x, y)]
        .map(|(u, v)| [c[0] + u * co - v * s, c[1] + u * s + v * co])
        .to_vec()
}

/// As `ring_of`, a round pad as a circle.
fn outline_of(p: &Pad) -> Vec<P> {
    let (x, y) = (p.size_x.mil(), p.size_y.mil());
    if p.outline.is_empty() && p.shape == crate::PadShape::Round && (x - y).abs() < 0.01 {
        return circle(mil(p.at), x / 2.0);
    }
    ring_of(p)
}

/// 32 corners, their edges' middles on the circle or outside it.
fn circle(c: P, r: f64) -> Vec<P> {
    let step = std::f64::consts::TAU / 32.0;
    let r = r / (step / 2.0).cos();
    (0..32)
        .map(|k| (step * k as f64).sin_cos())
        .map(|(y, x)| [c[0] + r * x, c[1] + r * y])
        .collect()
}

/// The land of a pad on copper layer `l`, if it has one there.
fn on_layer(p: &Pad, l: u8) -> bool {
    p.layer == LayerRef::Copper(l) || p.layer == LayerRef::AllCopper
}

fn seg_seg(a: P, b: P, c: P, d: P) -> f64 {
    let cross = |o: P, p: P, q: P| (p[0] - o[0]) * (q[1] - o[1]) - (p[1] - o[1]) * (q[0] - o[0]);
    if cross(a, b, c) * cross(a, b, d) < 0.0 && cross(c, d, a) * cross(c, d, b) < 0.0 {
        return 0.0;
    }
    let s = crate::fdtd::seg_dist;
    s(a, c, d).min(s(b, c, d)).min(s(c, a, b)).min(s(d, a, b))
}

/// Distance from a segment to a filled ring, mil (0 inside).
fn seg_ring(a: P, b: P, r: &[P]) -> f64 {
    if crate::route::inside(a, r) {
        return 0.0;
    }
    (0..r.len())
        .map(|i| seg_seg(a, b, r[i], r[(i + 1) % r.len()]))
        .fold(f64::MAX, f64::min)
}

fn ring_ring(a: &[P], b: &[P]) -> f64 {
    if b.first().is_some_and(|&q| crate::route::inside(q, a)) {
        return 0.0;
    }
    (0..a.len())
        .map(|i| seg_ring(a[i], a[(i + 1) % a.len()], b))
        .fold(f64::MAX, f64::min)
}

impl PadJob {
    /// Prepares pad `pad` of `board`, or says why it cannot be done.
    pub fn new(board: &Board, pad: usize) -> Result<PadJob, String> {
        let g = &board.geometry;
        let p = g.pads.get(pad).ok_or("no such pad")?;
        let st = crate::fdtd::stack(&board.stackup);
        let nl = st.sheet.len();
        if nl < 2 || st.slabs.len() + 1 < nl {
            return Err("the stack-up needs its copper layers and the dielectrics between".into());
        }
        let through = p.hole.0 > 0;
        let own = match p.layer {
            _ if through => None,
            LayerRef::Copper(l) if l == 0 || l as usize == nl - 1 => Some(l),
            LayerRef::Copper(_) => return Err("the pad is not on an outer layer".into()),
            _ => return Err("the pad is not on a copper layer".into()),
        };
        let ground = crate::cutout::ground_nets(board);
        let net = p.net.ok_or("the pad has no net")?;
        if ground.get(net as usize) == Some(&true) {
            return Err("that is a ground pad: pick the signal pad".into());
        }
        let h = half(p).ok_or("the pad is turned by an angle other than 90 degrees")?;
        let c = mil(p.at);
        // The line: the track ending on the pad that runs furthest from it.
        let far = |q: P| ((q[0] - c[0]).abs() - h[0]).max((q[1] - c[1]).abs() - h[1]);
        let mut ends: Vec<(P, u8)> = Vec::new();
        for t in g.tracks.iter().filter(|t| t.net == Some(net) && !t.text) {
            let LayerRef::Copper(l) = t.layer else {
                continue;
            };
            if own.is_some_and(|o| o != l) || l as usize >= nl {
                continue;
            }
            let (a, b) = (mil(t.start), mil(t.end));
            for (a, b) in [(a, b), (b, a)] {
                if far(a) <= 1.0 && far(b) > 1.0 {
                    ends.push((b, l));
                }
            }
        }
        let (d, layer) = ends
            .into_iter()
            .max_by(|a, b| far(a.0).total_cmp(&far(b.0)))
            .map(|(q, l)| ([q[0] - c[0], q[1] - c[1]], l))
            .ok_or(match own {
                Some(_) => "no track leaves the pad on its own layer",
                None => "no track leaves the pin",
            })?;
        let top = layer == 0;
        // The side of the pad it leaves by.
        let axis = usize::from(d[1].abs() * h[0] > d[0].abs() * h[1]);
        let up = d[axis] > 0.0;
        let o = 1 - axis;
        let (kind, spread) = if through {
            (pin_of(board, pad, layer, nl, &ground)?, 0.0)
        } else {
            match mate_of(board, pad, net) {
                Some((mate, other)) => (
                    Kind::Pair { mate, other },
                    pair_spread(&g.pads[pad], &g.pads[mate], o)?,
                ),
                None => (Kind::Single, 0.0),
            }
        };
        // From here on the middle and half sizes of all that changes.
        let (alone, mut c, mut h) = (h, c, h);
        if let Kind::Pair { mate, .. } = kind {
            let q = mil(g.pads[mate].at);
            c = [(c[0] + q[0]) / 2.0, (c[1] + q[1]) / 2.0];
            h[o] += spread;
        }
        let first = if top || through {
            st.sheet[1] - st.sheet[0]
        } else {
            st.sheet[nl - 1] - st.sheet[nl - 2]
        };
        let mut m = (6.0 * first).clamp(60.0, 120.0);
        if let Kind::Pin { body, .. } = kind {
            m = m.max(body + 50.0 - h[0].min(h[1]));
        }
        let win = [
            c[0] - h[0] - m,
            c[1] - h[1] - m,
            c[0] + h[0] + m,
            c[1] + h[1] + m,
        ];
        let deepest = 3.min(nl.saturating_sub(2).max(1));
        let under: Vec<u8> = if through {
            (0..nl as u8).filter(|&l| l != layer).collect()
        } else {
            (1..=deepest)
                .map(|k| if top { k as u8 } else { (nl - 1 - k) as u8 })
                .collect()
        };
        // Ground vias beside it: on each side, the nearest column.
        let mut vias = Vec::new();
        let mut near = f64::MAX;
        let held = |i: usize| {
            let v = &g.vias[i];
            let r = v.diameter.mil() / 2.0;
            g.tracks.iter().any(|t| {
                t.net == v.net
                    && [t.start, t.end].iter().any(|&q| {
                        let q = mil(q);
                        (q[0] - v.at.x.mil()).hypot(q[1] - v.at.y.mil()) < r
                    })
            })
        };
        for side in [-1.0, 1.0].into_iter().filter(|_| !through) {
            let col: Vec<(usize, f64)> = (g.vias.iter().enumerate())
                .filter(|(_, v)| {
                    v.net.is_some_and(|n| ground.get(n as usize) == Some(&true))
                        && v.from_layer.min(v.to_layer) <= layer
                        && v.from_layer.max(v.to_layer) >= layer
                })
                .filter_map(|(i, v)| {
                    let q = mil(v.at);
                    let e = side * (q[o] - c[o]) - h[o];
                    ((0.0..=VIA_REACH).contains(&e) && (q[axis] - c[axis]).abs() <= h[axis] + 30.0)
                        .then_some((i, e))
                })
                .collect();
            let Some(e0) = col.iter().map(|x| x.1).min_by(f64::total_cmp) else {
                continue;
            };
            near = near.min(e0);
            vias.extend(
                col.into_iter()
                    .filter(|x| x.1 < e0 + 8.0 && !held(x.0))
                    .map(|x| (x.0, side)),
            );
        }
        let mut job = PadJob {
            pad,
            net,
            win,
            now: Design {
                w: 2.0 * alone[o],
                l: 2.0 * alone[axis],
                void: 0.0,
                depth: 0.0,
                via: if vias.is_empty() { 0.0 } else { near },
            },
            axis,
            up,
            layer,
            port: Vec::new(),
            vias,
            under,
            kind,
            spread,
        };
        // A cut-out an earlier run made.
        let old = job.own_cutouts(board);
        if let Some(b) = old.first().map(|&i| bounds(&g.cutouts[i])) {
            // A pin's opening has its corners a little outside the circle.
            let out = if job.is_pin() {
                (std::f64::consts::PI / 32.0).cos()
            } else {
                1.0
            };
            job.now.void = ((b[2] - b[0]) / 2.0 * out - h[0]).max(-h[0].min(h[1]));
            job.now.depth = old.len() as f64;
        }
        if job.kind != Kind::Single {
            job.model(board)?;
            return Ok(job);
        }
        // The connector's port: opposite the line, else beside the pad, to
        // whichever ground copper is nearest.
        let mut sides = [(axis, !up), (o, false), (o, true)]
            .into_iter()
            .filter_map(|s| job.side_port(board, s, &ground).map(|q| (q.2, s)))
            .collect::<Vec<_>>();
        sides.sort_by(|a, b| {
            if (a.0 - b.0).abs() < 0.5 {
                std::cmp::Ordering::Equal
            } else {
                a.0.total_cmp(&b.0)
            }
        });
        job.port = sides.iter().map(|s| s.1).collect();
        if let Some((gap, (a, u))) = sides.first() {
            // The window holds the port and a little of the copper past it.
            let need = h[*a] + gap + 30.0;
            if *u {
                job.win[2 + a] = job.win[2 + a].max(c[*a] + need);
            } else {
                job.win[*a] = job.win[*a].min(c[*a] - need);
            }
        }
        // Fails here, not at the first solve, when there is no port.
        job.model(board)?;
        Ok(job)
    }

    /// The pads that change: one, or a pair's two.
    pub fn pads(&self) -> Vec<usize> {
        match self.kind {
            Kind::Pair { mate, .. } => vec![self.pad, mate],
            _ => vec![self.pad],
        }
    }

    pub fn is_pair(&self) -> bool {
        matches!(self.kind, Kind::Pair { .. })
    }

    pub fn is_pin(&self) -> bool {
        matches!(self.kind, Kind::Pin { .. })
    }

    /// The impedance S11 is told against.
    pub fn ohms(&self) -> f64 {
        if self.is_pair() {
            100.0
        } else {
            50.0
        }
    }

    /// The dimensions of a design that mean something here.
    pub fn keys(&self) -> Vec<&'static str> {
        let used = |k: &&str| match *k {
            "l" | "depth" => !self.is_pin(),
            "via" => self.has_vias(),
            _ => true,
        };
        Design::KEYS.iter().copied().filter(used).collect()
    }

    pub fn label(&self, k: &str) -> &'static str {
        match (k, self.kind) {
            ("w", Kind::Pin { .. }) => "Pad diameter",
            ("void", Kind::Pin { .. }) => "Opening in the planes past the pad",
            ("w", Kind::Pair { .. }) => "Width of each pad, across the line",
            ("l", Kind::Pair { .. }) => "Length of each pad, along the line",
            ("void", Kind::Pair { .. }) => "Ground cut-out past the two pads' edges",
            ("via", Kind::Pair { .. }) => "Outer pad edges to the nearest ground vias",
            _ => Design::label(k),
        }
    }

    /// What stands for the connector.
    pub fn about(&self) -> &'static str {
        match self.kind {
            Kind::Single => {
                "The connector is a 50 ohm port from the pad to the ground beside it, not its \
                 real shape: check the winner with the maker's 3D model if you have one."
            }
            Kind::Pair { .. } => {
                "Both pads change alike, over one cut-out. The connector is a 100 ohm port \
                 between them, not its real shape; S11 is the pair's (Sdd11, 100 ohm)."
            }
            Kind::Pin { .. } => {
                "The connector is a 50 ohm PTFE coax standing on the board, its pin 10 mil \
                 thinner than the hole: check the winner with the maker's 3D model if you have one."
            }
        }
    }

    /// The design in words.
    pub fn words(&self, d: &Design) -> String {
        if self.is_pin() {
            return match self.layers_cut(d) {
                0 => format!("pad {:.1} mil, planes opened by their clearance alone", d.w),
                _ => format!(
                    "pad {:.1} mil, planes opened {:.1} mil past it",
                    d.w, d.void
                ),
            };
        }
        let two = if self.is_pair() { "two pads" } else { "pad" };
        let mut out = format!("{two} {:.1} x {:.1} mil", d.w, d.l);
        if d.depth < 1.0 {
            out += ", no ground cut-out";
        } else {
            out += &format!(
                ", ground cut {:.1} mil past the pad{} on {:.0} layer{}",
                d.void,
                if self.is_pair() { "s" } else { "" },
                d.depth,
                if d.depth > 1.0 { "s" } else { "" }
            );
        }
        if self.has_vias() {
            out += &format!(", ground vias {:.1} mil from it", d.via);
        }
        out
    }

    /// How many of the layers under it design `d` cuts.
    fn layers_cut(&self, d: &Design) -> usize {
        let h = self.span(d);
        if h[0] + d.void <= 0.5 || h[1] + d.void <= 0.5 {
            return 0;
        }
        match self.kind {
            // Through every plane, or left to the pours' own clearance.
            Kind::Pin { .. } if d.void > 0.0 => self.under.len(),
            Kind::Pin { .. } => 0,
            _ => (d.depth.max(0.0) as usize).min(self.under.len()),
        }
    }

    /// The middle of what changes: the pad's, or between a pair's two.
    fn centre(&self, board: &Board) -> P {
        let at = |i: usize| mil(board.geometry.pads[i].at);
        let c = at(self.pad);
        match self.kind {
            Kind::Pair { mate, .. } => {
                let q = at(mate);
                [(c[0] + q[0]) / 2.0, (c[1] + q[1]) / 2.0]
            }
            _ => c,
        }
    }

    /// Half the size of all pads together.
    fn span(&self, d: &Design) -> P {
        let mut h = self.halves(d);
        h[1 - self.axis] += self.spread;
        h
    }

    /// The cut-out's outline.
    fn opening(&self, board: &Board, d: &Design) -> Vec<P> {
        let (c, h) = (self.centre(board), self.span(d));
        let h = [h[0] + d.void, h[1] + d.void];
        if self.is_pin() {
            return circle(c, h[0]);
        }
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .map(|(u, v)| [c[0] + u * h[0], c[1] + v * h[1]])
            .to_vec()
    }

    /// Whether ground vias stand beside the pad that can be moved.
    pub fn has_vias(&self) -> bool {
        !self.vias.is_empty()
    }

    /// The dimensions offered: the pad 30% smaller to 20% larger, the
    /// cut-out to half the pad's width past it; the vias from where they
    /// clear the pad. Limits stop where the neighbours are too near.
    pub fn offers(&self, board: &Board) -> Vec<Vary> {
        let n = self.now;
        let r = |v: f64| (v * 2.0).round() / 2.0;
        if let Kind::Pin { bore_r, .. } = self.kind {
            let g = &board.geometry;
            let hole = g.pads[self.pad].hole.mil();
            let c = self.centre(board);
            // The planes stay joined to the ground pins and vias round it.
            let near = |at: Point, r: f64| {
                let q = mil(at);
                Some((q[0] - c[0]).hypot(q[1] - c[1]) - r).filter(|d| *d > hole / 2.0)
            };
            let holes = (g.pads.iter().enumerate())
                .filter(|(i, p)| *i != self.pad && p.hole.0 > 0)
                .filter_map(|(_, p)| near(p.at, p.hole.mil() / 2.0));
            let holes = holes.chain((g.vias.iter()).filter_map(|v| near(v.at, v.hole.mil() / 2.0)));
            let room = holes.fold(f64::MAX, f64::min) - n.w / 2.0 - 5.0;
            let mut w = Vary {
                key: "w",
                on: true,
                // A ring of 6 mil round the hole at least.
                lo: r((0.7 * n.w).max(hole + 12.0).min(n.w)),
                hi: r((1.3 * n.w).min(2.0 * bore_r - 12.0).max(n.w)),
                step: 0.5,
            };
            let ok = |w: f64| self.fits(board, &Design { w, ..n }).is_ok();
            while w.hi > n.w && !ok(w.hi) {
                w.hi = (w.hi - w.step).max(n.w);
            }
            let void = Vary {
                key: "void",
                on: true,
                lo: 5.0,
                hi: r(room.clamp(10.0, 100.0)),
                step: 0.5,
            };
            return vec![w, void];
        }
        let mut out = vec![
            Vary {
                key: "w",
                on: true,
                lo: r(0.7 * n.w),
                hi: r(1.2 * n.w),
                step: 0.5,
            },
            Vary {
                key: "l",
                on: false,
                lo: r(0.7 * n.l),
                hi: r(1.2 * n.l),
                step: 0.5,
            },
            Vary {
                key: "void",
                on: true,
                lo: 0.0,
                hi: r((0.5 * n.w).clamp(6.0, 40.0)),
                step: 0.5,
            },
            Vary {
                key: "depth",
                on: self.under.len() > 1,
                // None at all is the board as drawn, solved first.
                lo: f64::from(self.under.len() > 1),
                hi: self.under.len() as f64,
                step: 1.0,
            },
        ];
        if self.has_vias() {
            out.push(Vary {
                key: "via",
                on: false,
                lo: r((0.6 * n.via).max(8.0).min(n.via)),
                hi: r((1.6 * n.via).min(VIA_REACH)),
                step: 0.5,
            });
        }
        for v in &mut out {
            if v.key == "void" || v.key == "depth" {
                continue;
            }
            let now = n.get(v.key).unwrap_or(0.0);
            let ok = |x: f64| {
                let mut d = n;
                d.set(v.key, x);
                if v.key == "w" {
                    self.leave_vias(&mut d);
                }
                self.fits(board, &d).is_ok()
            };
            while v.hi > now && !ok(v.hi) {
                v.hi = (v.hi - v.step).max(now);
            }
            while v.lo < now && !ok(v.lo) {
                v.lo = (v.lo + v.step).min(now);
            }
        }
        out
    }

    /// Half of one pad.
    fn halves(&self, d: &Design) -> P {
        if self.is_pin() {
            [d.w / 2.0; 2]
        } else if self.axis == 0 {
            [d.l / 2.0, d.w / 2.0]
        } else {
            [d.w / 2.0, d.l / 2.0]
        }
    }

    /// Pour cutouts centred on the pad, square to it, under it (round
    /// ones at a pin).
    fn own_cutouts(&self, board: &Board) -> Vec<usize> {
        let c = self.centre(board);
        let corners = if self.is_pin() { 32 } else { 4 };
        (board.geometry.cutouts.iter().enumerate())
            .filter(|(_, q)| {
                let b = bounds(q);
                q.outline.len() == corners
                    && matches!(q.layer, LayerRef::Copper(l) if self.under.contains(&l))
                    && ((b[0] + b[2]) / 2.0 - c[0]).abs() < 0.1
                    && ((b[1] + b[3]) / 2.0 - c[1]).abs() < 0.1
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// Pad `i` as design `d` makes it.
    fn sized(&self, board: &Board, i: usize, d: &Design) -> Pad {
        let mut p = board.geometry.pads[i].clone();
        let (new, old) = (self.halves(d), self.halves(&self.now));
        let c = p.at;
        for q in &mut p.outline {
            let v = [q.x.mil() - c.x.mil(), q.y.mil() - c.y.mil()];
            *q = Point::mil(
                c.x.mil() + v[0] * new[0] / old[0],
                c.y.mil() + v[1] * new[1] / old[1],
            );
        }
        let turned = (p.rotation_deg.rem_euclid(180.0) - 90.0).abs() < 45.0;
        let (x, y) = if turned {
            (new[1], new[0])
        } else {
            (new[0], new[1])
        };
        // An unchanged size keeps its exact value.
        if (x * 2.0 - p.size_x.mil()).abs() > 1e-3 {
            p.size_x = Length::from_mil(x * 2.0);
        }
        if (y * 2.0 - p.size_y.mil()).abs() > 1e-3 {
            p.size_y = Length::from_mil(y * 2.0);
        }
        let more = d.w - self.now.w;
        if self.is_pin() && more.abs() > 1e-3 {
            for l in &mut p.stack {
                l.size_x = Length::from_mil(l.size_x.mil() + more);
                l.size_y = Length::from_mil(l.size_y.mil() + more);
            }
        }
        p
    }

    /// Where via `i` goes in design `d`.
    fn via_at(&self, board: &Board, i: usize, side: f64, d: &Design) -> P {
        let mut q = mil(board.geometry.vias[i].at);
        let o = 1 - self.axis;
        // The column keeps its shape: all move by the same distance.
        q[o] += side * self.shift(d);
        q
    }

    /// How far design `d` moves the vias out from the pad's middle.
    fn shift(&self, d: &Design) -> f64 {
        (d.via - self.now.via) + (d.w - self.now.w) / 2.0
    }

    fn moves_vias(&self, d: &Design) -> bool {
        self.has_vias() && self.shift(d).abs() > 1e-3
    }

    /// Sets `via` so that the vias stay where they are at `d`'s width.
    pub fn leave_vias(&self, d: &mut Design) {
        d.via = self.now.via - (d.w - self.now.w) / 2.0;
    }

    /// Whether the changed copper keeps its clearances (or at least the
    /// distance it has now, where that is less than the rule).
    pub fn fits(&self, board: &Board, d: &Design) -> Result<(), String> {
        let g = &board.geometry;
        let rule = |n: Option<u32>| crate::pour::pour_gaps(board, n).smd.max(3.0);
        let own = self.pads();
        let rings: Vec<[Vec<P>; 2]> = (own.iter())
            .map(|&i| [outline_of(&g.pads[i]), outline_of(&self.sized(board, i, d))])
            .collect();
        if let [a, b] = &rings[..] {
            let gap = rule(Some(self.net)).min(ring_ring(&a[0], &b[0]));
            if ring_ring(&a[1], &b[1]) < gap - 0.01 {
                return Err("the two pads come too near to each other".into());
            }
        }
        if let Kind::Pin { bore_r, .. } = self.kind {
            if d.w / 2.0 > bore_r - 5.0 {
                return Err("the pad reaches the connector's body".into());
            }
            if d.w < g.pads[self.pad].hole.mil() + 8.0 {
                return Err("no copper is left round the hole".into());
            }
        }
        for (&i, [old, new]) in own.iter().zip(&rings) {
            self.keeps_clear(board, d, i, old, new)?;
        }
        Ok(())
    }

    /// Pad `me` of `fits`, its outline now and in design `d`.
    fn keeps_clear(
        &self,
        board: &Board,
        d: &Design,
        me: usize,
        old: &Vec<P>,
        new: &Vec<P>,
    ) -> Result<(), String> {
        let g = &board.geometry;
        let own = self.pads();
        let net = g.pads[me].net;
        let name = |n: Option<u32>| {
            n.and_then(|n| board.nets.get(n as usize))
                .map_or("copper with no net".to_string(), |n| n.name.clone())
        };
        let rule = |n: Option<u32>| crate::pour::pour_gaps(board, n).smd.max(3.0);
        // A pin has copper on every layer.
        let on = |l: &LayerRef| match l {
            LayerRef::Copper(l) => self.is_pin() || *l == self.layer,
            _ => false,
        };
        let gap = rule(net);
        let check = |dist: &dyn Fn(&[P]) -> f64, n: Option<u32>| -> Result<(), String> {
            let need = gap.min(dist(old));
            if dist(new) < need - 0.01 {
                return Err(format!("the pad comes too near to {}", name(n)));
            }
            Ok(())
        };
        if new != old {
            let other = |n: Option<u32>| n != net;
            for (i, p) in g.pads.iter().enumerate() {
                let here = on(&p.layer) || p.layer == LayerRef::AllCopper;
                if own.contains(&i) || !here || !other(p.net) {
                    continue;
                }
                let r = ring_of(p);
                check(&|a| ring_ring(a, &r), p.net)?;
            }
            for t in g
                .tracks
                .iter()
                .filter(|t| on(&t.layer) && other(t.net) && !t.text)
            {
                let (a, b, w) = (mil(t.start), mil(t.end), t.width.mil() / 2.0);
                check(&|r| (seg_ring(a, b, r) - w).max(0.0), t.net)?;
            }
            for f in
                (g.polygons.iter()).filter(|f| on(&f.layer) && f.pour.is_none() && other(f.net))
            {
                let r: Vec<P> = f.outline.iter().map(|&q| mil(q)).collect();
                if r.len() >= 3 {
                    check(&|a| ring_ring(a, &r), f.net)?;
                }
            }
        }
        // Vias: where they stand or move to, against the pad and against
        // every other net's copper on their layers.
        let moved = |i: usize| self.vias.iter().find(|v| v.0 == i);
        for (i, v) in g.vias.iter().enumerate() {
            if v.net == net {
                continue;
            }
            let r = v.diameter.mil() / 2.0;
            let at0 = mil(v.at);
            let shift = moved(i).filter(|_| self.moves_vias(d));
            let at = shift.map_or(at0, |m| self.via_at(board, i, m.1, d));
            let layers = v.from_layer.min(v.to_layer)..=v.from_layer.max(v.to_layer);
            if self.is_pin() || layers.contains(&self.layer) {
                let need = gap.min((seg_ring(at0, at0, old) - r).max(0.0));
                if seg_ring(at, at, new) - r < need - 0.01 {
                    return Err(format!(
                        "the pad comes too near to a via of {}",
                        name(v.net)
                    ));
                }
            }
            if shift.is_none() {
                continue;
            }
            let gap = rule(v.net);
            let bad = |n: Option<u32>| Err(format!("a ground via comes too near to {}", name(n)));
            for t in g.tracks.iter().filter(|t| t.net != v.net && !t.text) {
                if matches!(t.layer, LayerRef::Copper(l) if layers.contains(&l))
                    && crate::fdtd::seg_dist(at, mil(t.start), mil(t.end)) - t.width.mil() / 2.0 - r
                        < gap - 0.01
                {
                    return bad(t.net);
                }
            }
            for (k, p) in g.pads.iter().enumerate() {
                if !own.contains(&k)
                    && p.net != v.net
                    && layers.clone().any(|l| on_layer(p, l))
                    && seg_ring(at, at, &ring_of(p)) - r < gap - 0.01
                {
                    return bad(p.net);
                }
            }
            for (k, u) in g.vias.iter().enumerate() {
                let q = mil(u.at);
                let e = (q[0] - at[0]).hypot(q[1] - at[1]);
                let need = if u.net == v.net {
                    (u.hole.mil() + v.hole.mil()) / 2.0 + 6.0
                } else {
                    u.diameter.mil() / 2.0 + r + gap
                };
                if k != i && moved(k).is_none() && e < need {
                    return bad(u.net);
                }
            }
            let o = &g.outline;
            if o.len() >= 3 {
                let ring: Vec<P> = o.iter().map(|&q| mil(q)).collect();
                let edge = (0..ring.len())
                    .map(|k| crate::fdtd::seg_dist(at, ring[k], ring[(k + 1) % ring.len()]))
                    .fold(f64::MAX, f64::min);
                if !crate::route::inside(at, &ring) || edge < r + 8.0 {
                    return Err("a ground via comes too near to the board's edge".into());
                }
            }
        }
        Ok(())
    }

    /// The edits that make design `d` of the board, without pouring again
    /// (`pour::repour_after` does that).
    pub fn edits(&self, board: &Board, d: &Design) -> Result<Vec<Edit>, String> {
        self.fits(board, d)?;
        let g = &board.geometry;
        let mut out = Vec::new();
        let new = self.span(d);
        let c = self.centre(board);
        let reach = |h: P, m: f64| {
            [
                c[0] - h[0] - m,
                c[1] - h[1] - m,
                c[0] + h[0] + m,
                c[1] + h[1] + m,
            ]
        };
        let old = self.span(&self.now);
        if (new[0] - old[0]).abs() > 1e-3 || (new[1] - old[1]).abs() > 1e-3 {
            let before = Prims::of(board);
            let mut after = before.clone();
            for i in self.pads() {
                after.pads[i] = self.sized(board, i, d);
            }
            out.push(Edit::Parts {
                before: Box::new(before),
                after: Box::new(after),
                area: Some(reach([new[0].max(old[0]), new[1].max(old[1])], 5.0)),
            });
        }
        if self.moves_vias(d) {
            for &(i, side) in &self.vias {
                let via = g.vias[i].clone();
                let q = self.via_at(board, i, side, d);
                let mut to = via.clone();
                to.at = Point::mil(q[0], q[1]);
                out.push(Edit::RemoveVia { index: i, via });
                out.push(Edit::InsertVia { index: i, via: to });
            }
        }
        // The cut-out: the old one out, the new one in.
        let own = self.own_cutouts(board);
        let hv = [new[0] + d.void, new[1] + d.void];
        let n = self.layers_cut(d);
        let ring: Vec<Point> = (self.opening(board, d).iter())
            .map(|q| Point::mil(q[0], q[1]))
            .collect();
        let fresh: Vec<Polygon> = self.under[..n]
            .iter()
            .map(|&l| Polygon {
                layer: LayerRef::Copper(l),
                net: None,
                outline: ring.clone(),
                holes: Vec::new(),
                pour: None,
                component: None,
                teardrop: false,
            })
            .collect();
        let same = own.len() == n
            && fresh.iter().all(|f| {
                own.iter().any(|&i| {
                    let (a, b) = (bounds(&g.cutouts[i]), bounds(f));
                    g.cutouts[i].layer == f.layer && (0..4).all(|k| (a[k] - b[k]).abs() < 0.01)
                })
            });
        if !same {
            // The shapes as they are once the pad has changed: its edit
            // leaves them alone.
            let before = Shapes::of(board);
            let mut after = before.clone();
            let mut k = 0;
            after.cutouts.retain(|_| {
                k += 1;
                !own.contains(&(k - 1))
            });
            after.cutouts.extend(fresh.iter().cloned());
            // Copper drawn as fixed areas is not poured again: cut here.
            for f in &fresh {
                after.polygons = after.polygons.into_iter().flat_map(|p| cut(p, f)).collect();
            }
            let h = [hv[0].max(old[0]), hv[1].max(old[1])];
            let more = own
                .iter()
                .map(|&i| bounds(&g.cutouts[i]))
                .fold(reach(h, 5.0), |a, b| {
                    [
                        a[0].min(b[0]),
                        a[1].min(b[1]),
                        a[2].max(b[2]),
                        a[3].max(b[3]),
                    ]
                });
            out.push(Edit::Shapes {
                before: Box::new(before),
                after: Box::new(after),
                area: Some(more),
            });
        }
        Ok(out)
    }

    /// The board with design `d`, poured again.
    pub fn board_with(&self, board: &Board, d: &Design) -> Result<Board, String> {
        let edits = self.edits(board, d)?;
        let mut b = board.clone();
        apply_all(&mut b, &edits);
        if let Some(e) = crate::pour::repour_after(&b, &edits) {
            e.apply(&mut b);
        }
        Ok(b)
    }

    /// Other nets' tracks that run over or under the cut-out and lose the
    /// ground beside them.
    pub fn warnings(&self, board: &Board, d: &Design) -> Vec<String> {
        let n = self.layers_cut(d);
        if n == 0 {
            return Vec::new();
        }
        let ring = self.opening(board, d);
        let ours = |n: Option<u32>| self.pads().iter().any(|&i| board.geometry.pads[i].net == n);
        let mut nets: std::collections::BTreeSet<String> = Default::default();
        for t in &board.geometry.tracks {
            let LayerRef::Copper(l) = t.layer else {
                continue;
            };
            // On a layer beside one that is cut, but not the pad's own.
            let by = self.under[..n].iter().any(|&u| u.abs_diff(l) <= 1);
            if l != self.layer && by && !ours(t.net) && !t.text {
                let e = seg_ring(mil(t.start), mil(t.end), &ring) - t.width.mil() / 2.0;
                if e <= 0.0 {
                    let name = t.net.and_then(|n| board.nets.get(n as usize));
                    nets.insert(name.map_or("a track with no net".into(), |n| n.name.clone()));
                }
            }
        }
        if nets.is_empty() {
            return Vec::new();
        }
        vec![format!(
            "the cut-out takes the ground from beside {}: check their impedance and coupling",
            nets.into_iter().collect::<Vec<_>>().join(", ")
        )]
    }

    /// The port strip on side `s` of the pad: its corners (board mil) and
    /// the gap it spans, where ground copper faces the pad squarely.
    fn side_port(&self, board: &Board, s: (usize, bool), ground: &[bool]) -> Option<(P, P, f64)> {
        let g = &board.geometry;
        let p = &g.pads[self.pad];
        let (c, h) = (mil(p.at), half(p)?);
        let (a, o) = (s.0, 1 - s.0);
        let sg = if s.1 { 1.0 } else { -1.0 };
        let is_gnd = |n: Option<u32>| n.is_some_and(|n| ground.get(n as usize) == Some(&true));
        // Everything on the layer near it, and whether it is ground.
        let mut rings: Vec<(Vec<P>, bool)> = Vec::new();
        for (i, q) in g.pads.iter().enumerate() {
            if i != self.pad && on_layer(q, self.layer) {
                rings.push((ring_of(q), is_gnd(q.net)));
            }
        }
        for f in &g.polygons {
            if f.layer == LayerRef::Copper(self.layer) && f.net != Some(self.net) {
                for r in std::iter::once(&f.outline).chain(&f.holes) {
                    rings.push((r.iter().map(|&q| mil(q)).collect(), is_gnd(f.net)));
                }
            }
        }
        for t in &g.tracks {
            if t.layer == LayerRef::Copper(self.layer) && t.net != Some(self.net) && !t.text {
                let (x, y, w) = (mil(t.start), mil(t.end), t.width.mil() / 2.0);
                let n = (y[0] - x[0]).hypot(y[1] - x[1]).max(1e-9);
                let u = [-(y[1] - x[1]) / n * w, (y[0] - x[0]) / n * w];
                rings.push((
                    vec![
                        [x[0] + u[0], x[1] + u[1]],
                        [x[0] - u[0], x[1] - u[1]],
                        [y[0] - u[0], y[1] - u[1]],
                        [y[0] + u[0], y[1] + u[1]],
                    ],
                    is_gnd(t.net),
                ));
            }
        }
        let edge = c[a] + sg * h[a];
        // How far ground is along a strip `wid` to each side of the pad's
        // middle: rays out of its side must all meet it at one distance.
        let reach = |wid: f64| -> Option<f64> {
            let mut dist: Option<f64> = None;
            for k in -4..=4 {
                let at = c[o] + 0.98 * wid * f64::from(k) / 4.0 + 1e-4;
                let hit = rings
                    .iter()
                    .flat_map(|(r, gnd)| {
                        (0..r.len()).map(move |i| (r[i], r[(i + 1) % r.len()], *gnd))
                    })
                    .filter_map(|(p, q, gnd)| {
                        if (p[o] > at) == (q[o] > at) {
                            return None;
                        }
                        let x = p[a] + (q[a] - p[a]) * (at - p[o]) / (q[o] - p[o]);
                        let d = sg * (x - edge);
                        (d > 0.01).then_some((d, gnd))
                    })
                    .min_by(|x, y| x.0.total_cmp(&y.0))?;
                if !hit.1 || hit.0 > VIA_REACH || dist.is_some_and(|d| (d - hit.0).abs() > 0.2) {
                    return None;
                }
                dist = Some(dist.map_or(hit.0, |d| d.max(hit.0)));
            }
            dist
        };
        // The whole side where it can be: its edges are the pad's own, so
        // the mesh needs no lines of its own for it (a strip of 0.3 the
        // width took twice the tetrahedra).
        let (wid, gap) = [1.0, 0.6, 0.3]
            .iter()
            .find_map(|k| reach(k * h[o]).map(|g| (k * h[o], g)))?;
        let (mut lo, mut hi) = ([0.0; 2], [0.0; 2]);
        lo[o] = c[o] - wid;
        hi[o] = c[o] + wid;
        lo[a] = edge.min(edge + sg * gap);
        hi[a] = edge.max(edge + sg * gap);
        Some((lo, hi, gap))
    }

    /// The cut-out about the pad of a board (as it is), with the line's
    /// wave port first and the connector's lumped port last.
    pub fn model(&self, board: &Board) -> Result<(Model, Vec<Part>), String> {
        let nets: Vec<u32> = match self.kind {
            Kind::Pair { other, .. } => vec![self.net, other],
            _ => vec![self.net],
        };
        let (mut m, parts, _) =
            crate::cutout::model(board, self.win, true, 1.0, &nets).map_err(|e| {
                if e.contains("nothing to drive") {
                    NO_LINE.to_string()
                } else {
                    e
                }
            })?;
        let pins = m.lumped.len() - parts.len();
        if !m.ports.iter().any(|p| !p.passive) {
            return Err(NO_LINE.into());
        }
        match self.kind {
            Kind::Single => {}
            Kind::Pair { .. } => {
                let driven: Vec<&Port> = m.ports.iter().filter(|p| !p.passive).collect();
                if driven.len() != 1 || !matches!(driven[0].mode, Mode::Diff { .. }) {
                    return Err(
                        "the pair's two lines do not run side by side where they leave the pads"
                            .into(),
                    );
                }
                if pins != 1 {
                    return Err("the pair's two pads do not face each other".into());
                }
                return Ok((m, parts));
            }
            Kind::Pin { .. } => {
                m.lumped.truncate(parts.len());
                self.stand_coax(board, &mut m);
                return Ok((m, parts));
            }
        }
        // Copper poured again can differ from the file's: another side then.
        let ground = crate::cutout::ground_nets(board);
        let port = (self.port.iter()).find_map(|&s| {
            self.side_port(board, s, &ground)
                .map(|(lo, hi, _)| (s, lo, hi))
        });
        if let Some((s, lo, hi)) = port {
            m.lumped.truncate(parts.len());
            let st = crate::fdtd::stack(&board.stackup);
            let xy = |p: P| [(p[0] - self.win[0]) * MIL, (p[1] - self.win[1]) * MIL];
            m.lumped.push(Lumped {
                film: false,
                name: "connector".into(),
                axis: 2,
                z: -st.sheet[self.layer as usize] * MIL,
                lo: xy(lo),
                hi: xy(hi),
                dir: s.0,
                r: 50.0,
            });
        } else if pins == 0 {
            return Err(
                "no ground copper or ground pad faces the pad: nowhere for the connector's port"
                    .into(),
            );
        }
        Ok((m, parts))
    }

    /// The connector's coax on the board: its body with PTFE and the pin in
    /// it, the pin down through the hole, and a matched port at its mouth.
    fn stand_coax(&self, board: &Board, m: &mut Model) {
        let Kind::Pin {
            on_top,
            pin_r,
            bore_r,
            body,
        } = self.kind
        else {
            return;
        };
        let st = crate::fdtd::stack(&board.stackup);
        let (top, bottom) = (-st.sheet[0] * MIL, -st.sheet[st.sheet.len() - 1] * MIL);
        let q = self.centre(board);
        let c = [(q[0] - self.win[0]) * MIL, (q[1] - self.win[1]) * MIL];
        // The connector's side is as long as its coax; the pin's tail has
        // air round it on the other.
        let (from, to, tail) = if on_top {
            m.hi[2] = top + COAX * MIL;
            m.lo[2] = m.lo[2].min(bottom - 2.5 * TAIL * MIL);
            (top, m.hi[2], bottom - TAIL * MIL)
        } else {
            m.lo[2] = bottom - COAX * MIL;
            m.hi[2] = m.hi[2].max(top + 2.5 * TAIL * MIL);
            (m.lo[2], bottom, top + TAIL * MIL)
        };
        let b = body * MIL;
        m.solids.push(Solid {
            shape: Shape::Box {
                lo: [c[0] - b, c[1] - b, from],
                hi: [c[0] + b, c[1] + b, to],
            },
            fill: Fill::Pec { net: 0 },
        });
        let rod = |r: f64, lo: f64, hi: f64, fill: Fill| Solid {
            shape: Shape::Cyl {
                axis: 2,
                c,
                r: r * MIL,
                lo,
                hi,
            },
            fill,
        };
        let ptfe = Fill::Dielectric {
            er: PTFE,
            tand: 0.0003,
        };
        let net = self.net + 1;
        m.solids.push(rod(bore_r, from, to, ptfe));
        m.solids
            .push(rod(pin_r, from.min(tail), to.max(tail), Fill::Pec { net }));
        let half = (bore_r + 10.0) * MIL;
        m.ports.push(Port {
            name: "connector".into(),
            axis: 2,
            high: on_top,
            lo: [c[0] - half, c[1] - half],
            hi: [c[0] + half, c[1] + half],
            mode: Mode::Tem { signal: net },
            deembed: 0.0,
            passive: true,
        });
    }

    /// The points to solve for the band `all`: four, more once the way
    /// through the window and back passes half a wave. They sit where a
    /// polynomial over -f to f errs least (see `between`); the lowest
    /// frequencies, which need a matrix factor of their own, are not solved.
    fn few(&self, all: &[f64]) -> Vec<f64> {
        let [x0, y0, x1, y1] = self.win;
        let hi = all[all.len() - 1];
        // In a dielectric of about 4: half the speed of light.
        let turns = 2.0 * (x1 - x0).max(y1 - y0) * MIL * hi * 1e9 / 1.5e8;
        let n = 4 + (4.0 * (turns - 0.5)).max(0.0).ceil() as usize;
        if n >= all.len() {
            return all.to_vec();
        }
        let at = |k: usize| ((2 * k + 1) as f64 * std::f64::consts::PI / (4 * n) as f64).cos();
        (0..n).rev().map(|k| hi * at(k) / at(0)).collect()
    }

    /// Solves a board's cut-out over `sweep` (GHz): S11 in dB seen from
    /// the line, the other end matched (50 ohm, a pair 100).
    pub fn s11(
        &self,
        board: &Board,
        setup: &Setup,
        progress: impl FnMut(&str) -> bool,
    ) -> Result<Vec<(f64, f64)>, String> {
        let (m, parts) = self.model(board)?;
        let loads: Vec<_> = parts
            .iter()
            .map(|p| planar::parse_load(&p.designator, &p.value))
            .collect();
        let mut setup = setup.clone();
        let ohms = self.ohms();
        setup.z_ref = Some(ohms);
        setup.loads = (parts.iter().zip(&loads))
            .filter_map(|(p, l)| l.map(|l| (p.port, l.gamma(setup.f_adapt, ohms))))
            .collect();
        // The window is a small part of a wave, so S11 is smooth: a few
        // points solved give the rest (all 14 took four times the passes).
        let want = std::mem::take(&mut setup.sweep);
        setup.sweep = self.few(&want);
        if setup.sweep.len() < want.len() {
            // Just these: the solver's own interpolation takes 14 at least.
            setup.interp_tol = 0.0;
        }
        let sol = fem3d::solve(&m, &setup, progress)?;
        let s = planar::with_loads(&sol, &parts, &loads);
        let got: Vec<(f64, _)> = sol.f.iter().copied().zip(s.iter().map(|s| s[0])).collect();
        Ok(want
            .iter()
            .map(|&f| (f, 20.0 * between(&got, f).abs().max(1e-9).log10()))
            .collect())
    }
}

/// The polynomial through `pts` (GHz, S) and their mirror images (S at -f
/// is the conjugate of S at f), at `f`.
fn between(pts: &[(f64, C)], f: f64) -> C {
    if let Some(p) = pts.iter().find(|p| (p.0 - f).abs() < 1e-9) {
        return p.1;
    }
    let all: Vec<(f64, C)> = (pts.iter().filter(|p| p.0 > 0.0))
        .flat_map(|p| [*p, (-p.0, C::new(p.1.re, -p.1.im))])
        .collect();
    let mut out = C::new(0.0, 0.0);
    for (i, a) in all.iter().enumerate() {
        let k: f64 = (all.iter().enumerate())
            .filter(|(j, _)| *j != i)
            .map(|(_, b)| (f - b.0) / (a.0 - b.0))
            .product();
        out = C::new(out.re + k * a.1.re, out.im + k * a.1.im);
    }
    out
}

/// The other pad of a pair: its partner net's nearest surface pad on the
/// same part and layer.
fn mate_of(board: &Board, pad: usize, net: u32) -> Option<(usize, u32)> {
    let other = crate::cutout::partner(board, net)?;
    let g = &board.geometry;
    let p = &g.pads[pad];
    let c = mil(p.at);
    (g.pads.iter().enumerate())
        .filter(|(_, q)| {
            q.net == Some(other)
                && q.component == p.component
                && q.layer == p.layer
                && q.hole.0 == 0
        })
        .map(|(i, q)| (i, (mil(q.at)[0] - c[0]).hypot(mil(q.at)[1] - c[1])))
        .filter(|x| x.1 <= PAIR_REACH)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| (i, other))
}

/// Half the distance between a pair's pads, which lie side by side along
/// `o`.
fn pair_spread(p: &Pad, q: &Pad, o: usize) -> Result<f64, String> {
    let (a, b) = (half(p), half(q));
    let same = |a: P, b: P| (a[0] - b[0]).abs() < 0.5 && (a[1] - b[1]).abs() < 0.5;
    if !matches!((a, b), (Some(a), Some(b)) if same(a, b)) {
        return Err("the pair's two pads are not alike".into());
    }
    let d = [mil(q.at)[0] - mil(p.at)[0], mil(q.at)[1] - mil(p.at)[1]];
    if d[1 - o].abs() > 1.0 || d[o].abs() < 1.0 {
        return Err("the pair's two pads are not side by side across their lines".into());
    }
    Ok(d[o].abs() / 2.0)
}

/// A coaxial connector's pin: ground pins of its part stand round it.
fn pin_of(board: &Board, pad: usize, line: u8, nl: usize, ground: &[bool]) -> Result<Kind, String> {
    let g = &board.geometry;
    let p = &g.pads[pad];
    let (x, y, hole) = (p.size_x.mil(), p.size_y.mil(), p.hole.mil());
    if (x - y).abs() > 0.5 || !p.outline.is_empty() || p.fab.slot.0 > 0 {
        return Err("the pin's pad is not round or square".into());
    }
    let c = mil(p.at);
    let posts: Vec<P> = (g.pads.iter())
        .filter(|q| {
            q.hole.0 > 0
                && q.component == p.component
                && q.net.is_some_and(|n| ground.get(n as usize) == Some(&true))
        })
        .map(|q| [mil(q.at)[0] - c[0], mil(q.at)[1] - c[1]])
        .filter(|q| q[0].hypot(q[1]) < 300.0)
        .collect();
    if posts.len() < 2 {
        return Err(
            "no ground pins stand round it: of through-hole pins only a coaxial connector's can \
             be optimised"
                .into(),
        );
    }
    let side = p.component.and_then(|c| board.components.get(c as usize));
    let on_top = match side {
        Some(c) => c.side == Side::Top,
        None => line as usize == nl - 1,
    };
    if (on_top && line == 0) || (!on_top && line as usize == nl - 1) {
        return Err(
            "its line runs under the connector's body, which would short it: route it on another \
             layer"
                .into(),
        );
    }
    // The pin is a little thinner than its hole; PTFE round it for 50 ohm.
    let pin_r = (hole - 10.0).max(0.6 * hole) / 2.0;
    let bore_r = pin_r * (50.0 * PTFE.sqrt() / 59.96).exp();
    let far = (posts.iter().flatten()).fold(0.0, |a: f64, v| a.max(v.abs()));
    Ok(Kind::Pin {
        on_top,
        pin_r,
        bore_r,
        body: (far + 25.0).max(bore_r + 40.0),
    })
}

fn bounds(p: &Polygon) -> [f64; 4] {
    p.outline
        .iter()
        .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, q| {
            let q = mil(*q);
            [
                b[0].min(q[0]),
                b[1].min(q[1]),
                b[2].max(q[0]),
                b[3].max(q[1]),
            ]
        })
}

/// A fixed copper area less the cut-out `f` on its layer.
fn cut(p: Polygon, f: &Polygon) -> Vec<Polygon> {
    let (a, b) = (bounds(&p), bounds(f));
    if p.pour.is_some()
        || p.component.is_some()
        || p.layer != f.layer
        || p.outline.len() < 3
        || a[0] >= b[2]
        || b[0] >= a[2]
        || a[1] >= b[3]
        || b[1] >= a[3]
    {
        return vec![p];
    }
    let ring = |r: &[Point]| r.iter().map(|&q| mil(q)).collect::<Vec<P>>();
    let subject: Vec<Vec<P>> = std::iter::once(&p.outline)
        .chain(&p.holes)
        .map(|r| ring(r))
        .collect();
    let pts = |r: &Vec<P>| r.iter().map(|q| Point::mil(q[0], q[1])).collect::<Vec<_>>();
    subject
        .overlay(
            &vec![ring(&f.outline)],
            OverlayRule::Difference,
            FillRule::EvenOdd,
        )
        .into_iter()
        .filter(|s| !s.is_empty())
        .map(|s| Polygon {
            outline: pts(&s[0]),
            holes: s[1..].iter().map(pts).collect(),
            ..p.clone()
        })
        .collect()
}

/// One solve of a run.
#[derive(Clone, Debug)]
pub struct Trial {
    /// None: the board as drawn.
    pub design: Option<Design>,
    pub fit: Option<GoalFit>,
    pub curve: Vec<(f64, f64)>,
    /// Why it was not solved.
    pub error: Option<String>,
    pub secs: f64,
}

/// What a run searches with.
#[derive(Clone, Debug)]
pub struct Plan {
    pub goals: Vec<S11Goal>,
    pub vary: Vec<Vary>,
    pub method: Method,
    pub budget: usize,
    pub unknowns: usize,
    /// Element order. At order 1 and 150k the mesh's own error in the line
    /// put a floor of -20 to -28 dB under S11; at order 2 and 180k (factored
    /// whole, and quick for it) of -30.
    pub order: usize,
    pub seed: u64,
}

impl Plan {
    /// Goals S11 <= -20 dB from `lo` to `hi` GHz over the dimensions
    /// offered.
    pub fn new(job: &PadJob, board: &Board, lo: f64, hi: f64) -> Plan {
        Plan {
            goals: vec![S11Goal {
                lo,
                hi,
                db: -20.0,
                weight: 1.0,
            }],
            vary: job.offers(board),
            method: Method::Bayes,
            budget: 20,
            unknowns: 180_000,
            order: 2,
            seed: 11,
        }
    }

    fn setup(&self) -> Setup {
        let lo = self.goals.iter().map(|g| g.lo).fold(f64::MAX, f64::min);
        let hi = self.goals.iter().map(|g| g.hi).fold(f64::MIN, f64::max);
        // A pad is far smaller than a wave: S11 is smooth over the band.
        // Every goal's ends are in the sweep.
        let mut sweep: Vec<f64> = (0..13).map(|i| lo + (hi - lo) * i as f64 / 12.0).collect();
        sweep.extend(self.goals.iter().flat_map(|g| [g.lo, g.hi]));
        sweep.sort_by(f64::total_cmp);
        sweep.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        Setup {
            f_adapt: hi,
            sweep,
            z_ref: Some(50.0),
            max_unknowns: self.unknowns,
            order: self.order,
            ..Setup::default()
        }
    }
}

/// The most unknowns a solve goes to by itself (about 6 GB).
const MOST_UNKNOWNS: usize = 800_000;

/// Solves the board with `design` (as drawn: none) against `goals`. Tracks
/// too fine for the mesh raise `setup`'s unknowns, for the next ones too.
fn trial(
    board: &Board,
    job: &PadJob,
    setup: &mut Setup,
    goals: &[S11Goal],
    design: Option<Design>,
    go: &dyn Fn(&str) -> bool,
) -> Trial {
    let t0 = std::time::Instant::now();
    let r = loop {
        let r = match &design {
            Some(d) => (job.board_with(board, d)).and_then(|b| job.s11(&b, setup, |m| go(m))),
            None => job.s11(board, setup, |m| go(m)),
        };
        let coarse = matches!(&r, Err(e) if e.contains("cannot hold the driven copper"));
        if !coarse || setup.max_unknowns >= MOST_UNKNOWNS {
            break r;
        }
        setup.max_unknowns = (setup.max_unknowns * 3 / 2).min(MOST_UNKNOWNS);
        if !go(&format!(
            "the tracks here are fine: allowing {} unknowns",
            setup.max_unknowns
        )) {
            break Err("stopped".into());
        }
    };
    let (curve, error) = match r {
        Ok(c) => (c, None),
        Err(e) if e.contains("cannot hold the driven copper") => {
            let e = format!(
                "the tracks here are too fine for a mesh of {} unknowns: try a pad with less \
                 fine copper beside it",
                setup.max_unknowns
            );
            (Vec::new(), Some(e))
        }
        Err(e) => (Vec::new(), Some(e)),
    };
    Trial {
        design,
        fit: goal_fit(&curve, goals),
        curve,
        error,
        secs: t0.elapsed().as_secs_f64(),
    }
}

/// The board as drawn and with `design`, solved with `plan`'s goals and
/// mesh: one design checked, or a winner on a finer mesh.
pub fn solve_both(
    board: &Board,
    job: &PadJob,
    plan: &Plan,
    design: Design,
    go: &dyn Fn(&str) -> bool,
) -> [Trial; 2] {
    let mut setup = plan.setup();
    [None, Some(design)].map(|d| trial(board, job, &mut setup, &plan.goals, d, go))
}

/// The result of a run: the board as drawn first, then every trial.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub drawn: Option<GoalFit>,
    /// The best design found, and its fit; none when nothing beat the
    /// board as drawn.
    pub best: Option<(Design, GoalFit)>,
}

/// Runs `plan`: the board as drawn is solved first, then up to its budget
/// of designs. `on` sees every trial; `go` is told how the solve gets on
/// and says whether to carry on.
pub fn run(
    board: &Board,
    job: &PadJob,
    plan: &Plan,
    go: &dyn Fn(&str) -> bool,
    on: &mut dyn FnMut(&Trial),
) -> Result<Outcome, String> {
    let vary: Vec<&Vary> = plan.vary.iter().filter(|v| v.on && v.hi > v.lo).collect();
    if vary.is_empty() {
        return Err("nothing to vary: tick a dimension with room between its limits".into());
    }
    if plan.goals.iter().any(|g| g.hi <= g.lo || g.lo <= 0.0) {
        return Err("a goal's band must run upwards from above 0 GHz".into());
    }
    let mut setup = plan.setup();
    let mut solve = |design: Option<Design>| -> Trial {
        let t = trial(board, job, &mut setup, &plan.goals, design, go);
        if go("") || t.error.is_none() {
            on(&t);
        }
        t
    };
    let first = solve(None);
    if let Some(e) = first.error {
        return Err(e);
    }
    let drawn = first.fit;
    let space = Space {
        names: vary.iter().map(|v| v.key.to_string()).collect(),
        lo: vary.iter().map(|v| v.lo).collect(),
        hi: vary.iter().map(|v| v.hi).collect(),
        step: vary.iter().map(|v| v.step).collect(),
    };
    let mut start: Vec<f64> = (space.names.iter())
        .map(|k| job.now.get(k).unwrap_or(0.0))
        .collect();
    // Start from the usual cure for a wide pad, not again from the board
    // as drawn: the first ground layer cut to the pad's edges.
    if let (true, Some(i)) = (job.is_pin(), space.names.iter().position(|k| k == "void")) {
        // A pin's planes opened half way.
        if start[i] < space.lo[i] {
            start[i] = ((space.lo[i] + space.hi[i]) / 2.0).round();
        }
    }
    if let Some(i) = space.names.iter().position(|k| k == "depth") {
        if start[i] < 1.0 {
            start[i] = 1.0f64.clamp(space.lo[i], space.hi[i]);
        }
    }
    // Without `depth` ticked, a cut-out ticked goes through one layer.
    let mut base = job.now;
    if base.depth < 1.0 && !space.names.iter().any(|k| k == "depth") {
        base.depth = f64::from(space.names.iter().any(|k| k == "void"));
    }
    let mut best: Option<(Design, GoalFit)> = None;
    let mut worst = drawn.as_ref().map_or(0.0, |f| f.value()).min(-1.0);
    let mut objective = |p: &[f64]| -> Option<f64> {
        if !go("") {
            return None;
        }
        let mut d = base;
        for (k, v) in space.names.iter().zip(p) {
            d.set(k, *v);
        }
        if !space.names.iter().any(|k| k == "via") {
            job.leave_vias(&mut d);
        }
        let t = solve(Some(d));
        if !go("") && t.error.is_some() {
            return None;
        }
        let Some(f) = t.fit else {
            // Cannot be made: a little worse than the worst, so the model
            // of the search is not bent out of shape.
            return Some(1.2 * worst);
        };
        let v = f.value();
        worst = worst.min(v);
        if best.as_ref().is_none_or(|b| v > b.1.value()) {
            best = Some((d, f));
        }
        Some(v)
    };
    let known: [Eval; 0] = [];
    optimize::run(
        plan.method,
        &space,
        Some(&start),
        &known,
        plan.budget,
        plan.seed,
        &mut objective,
    );
    let best = best.filter(|b| drawn.as_ref().is_none_or(|d| b.1.value() > d.value()));
    Ok(Outcome { drawn, best })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Net, Pour, Track, Via};

    /// A 60 mil square pad on a 4-layer board, a 14 mil line leaving it to
    /// the right, ground poured round it and under it, vias beside it.
    pub(super) fn board() -> Board {
        let mut b = Board {
            stackup: crate::stackfile::parse(
                "TOP, copper, 1.4mil\nP1, dielectric, 8mil, 3.66, 0.004\nL2, copper, 1.4mil\nP2, dielectric, 30mil, 4.2, 0.02\nL3, copper, 1.4mil\nP3, dielectric, 8mil, 3.66, 0.004\nBOTTOM, copper, 1.4mil\n",
            )
            .expect("stack-up"),
            ..Default::default()
        };
        for name in ["GND", "RF", "OTHER"] {
            b.nets.push(Net {
                name: name.into(),
                ..Default::default()
            });
        }
        let g = &mut b.geometry;
        for l in 0..4 {
            g.pours.push(Pour {
                layer: LayerRef::Copper(l),
                net: Some(0),
                outline: vec![
                    Point::mil(-300.0, -300.0),
                    Point::mil(400.0, -300.0),
                    Point::mil(400.0, 300.0),
                    Point::mil(-300.0, 300.0),
                ],
                remove_dead: false,
                order: i32::from(l),
                min_island: 0.0,
                kicad: false,
                min_width: 0.0,
                connect: None,
                hatch: None,
                shelved: false,
            });
        }
        g.pads.push(Pad {
            layer: LayerRef::Copper(0),
            net: Some(1),
            component: None,
            name: "1".into(),
            at: Point::mil(0.0, 0.0),
            size_x: Length::from_mil(60.0),
            size_y: Length::from_mil(60.0),
            hole: Length(0),
            shape: crate::PadShape::Rect,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        });
        g.tracks.push(Track {
            layer: LayerRef::Copper(0),
            net: Some(1),
            start: Point::mil(0.0, 0.0),
            end: Point::mil(390.0, 0.0),
            width: Length::from_mil(14.0),
            component: None,
            text: false,
        });
        for (x, y) in [(-15.0, 55.0), (15.0, 55.0), (-15.0, -55.0), (15.0, -55.0)] {
            g.vias.push(Via {
                net: Some(0),
                from_layer: 0,
                to_layer: 3,
                at: Point::mil(x, y),
                diameter: Length::from_mil(20.0),
                hole: Length::from_mil(10.0),
                rings: Vec::new(),
                fab: Default::default(),
            });
        }
        crate::pour::pour_missing(&mut b);
        b
    }

    fn copper_at(b: &Board, l: u8, p: P) -> bool {
        b.geometry.polygons.iter().any(|f| {
            let r = |r: &Vec<Point>| r.iter().map(|&q| mil(q)).collect::<Vec<P>>();
            f.layer == LayerRef::Copper(l)
                && crate::route::inside(p, &r(&f.outline))
                && !f.holes.iter().any(|h| crate::route::inside(p, &r(h)))
        })
    }

    #[test]
    fn a_design_becomes_edits_and_undoes() {
        let b = board();
        let job = PadJob::new(&b, 0).expect("job");
        assert_eq!((job.axis, job.up), (0, true));
        assert_eq!((job.now.w, job.now.l, job.now.depth), (60.0, 60.0, 0.0));
        assert!((job.now.via - 25.0).abs() < 1e-6, "{:?}", job.now);
        // The port is opposite the line, across the pour's gap.
        assert_eq!(job.port[0], (0, false));
        assert!(copper_at(&b, 1, [0.0, 0.0]));
        let d = Design {
            w: 50.0,
            l: 60.0,
            void: 10.0,
            depth: 2.0,
            via: 30.0,
        };
        let c = job.board_with(&b, &d).expect("board");
        // Cut on L2 and L3, 35 mil across the line and 40 along; not on L4.
        for l in [1, 2] {
            assert!(!copper_at(&c, l, [38.0, 0.0]) && copper_at(&c, l, [42.0, 0.0]));
            assert!(!copper_at(&c, l, [0.0, 33.0]) && copper_at(&c, l, [0.0, 37.0]));
        }
        assert!(copper_at(&c, 3, [0.0, 0.0]));
        assert!((c.geometry.pads[0].size_y.mil() - 50.0).abs() < 1e-3);
        assert!((c.geometry.vias[0].at.y.mil() - 55.0).abs() < 1e-3);
        // Seen again it is what was made; made again it changes nothing.
        let again = PadJob::new(&c, 0).expect("job");
        for k in Design::KEYS {
            let (x, y) = (again.now.get(k).unwrap(), d.get(k).unwrap());
            assert!((x - y).abs() < 0.01, "{k} {x} {y}");
        }
        assert!(again.edits(&c, &again.now).expect("edits").is_empty());
        // A shallower one takes the deeper cut-out back.
        let s = again
            .board_with(&c, &Design { depth: 1.0, ..d })
            .expect("board");
        assert!(!copper_at(&s, 1, [0.0, 0.0]) && copper_at(&s, 2, [0.0, 0.0]));
        assert_eq!(s.geometry.cutouts.len(), 1);
        // And undo.
        let mut u = b.clone();
        let edits = job.edits(&b, &d).expect("edits");
        apply_all(&mut u, &edits);
        for e in edits.iter().rev() {
            e.inverse().apply(&mut u);
        }
        assert_eq!(
            format!("{:?}", u.geometry.pads),
            format!("{:?}", b.geometry.pads)
        );
        assert_eq!(
            format!("{:?}", u.geometry.vias),
            format!("{:?}", b.geometry.vias)
        );
        assert!(u.geometry.cutouts.is_empty());
    }

    #[test]
    fn neighbours_stop_a_pad_and_fixed_copper_is_cut() {
        let mut b = board();
        let t = Track {
            net: Some(2),
            start: Point::mil(-100.0, 45.0),
            end: Point::mil(100.0, 45.0),
            width: Length::from_mil(6.0),
            ..b.geometry.tracks[0].clone()
        };
        b.geometry.tracks.push(Track {
            layer: LayerRef::Copper(2),
            start: Point::mil(-100.0, 0.0),
            end: Point::mil(100.0, 0.0),
            ..t.clone()
        });
        b.geometry.tracks.push(t);
        b.geometry.vias.clear();
        // Ground drawn as fixed areas, as from Gerbers.
        for p in &mut b.geometry.polygons {
            p.pour = None;
        }
        b.geometry.pours.clear();
        let job = PadJob::new(&b, 0).expect("job");
        let mut wide = Design { w: 80.0, ..job.now };
        job.leave_vias(&mut wide);
        assert!(job.fits(&b, &wide).unwrap_err().contains("OTHER"));
        let o = job.offers(&b);
        let w = o.iter().find(|v| v.key == "w").unwrap();
        assert!(w.hi < 72.0 && w.hi >= 60.0, "{w:?}");
        assert!(!o.iter().any(|v| v.key == "via"));
        let d = Design {
            void: 5.0,
            depth: 1.0,
            ..job.now
        };
        let c = job.board_with(&b, &d).expect("board");
        assert!(!copper_at(&c, 1, [33.0, 0.0]) && copper_at(&c, 1, [37.0, 0.0]));
        assert!(job.warnings(&b, &d)[0].contains("OTHER"));
        // A ground pad, and a pad with no line, are refused.
        let mut n = board();
        n.geometry.tracks.clear();
        assert!(PadJob::new(&n, 0).unwrap_err().contains("no track"));
        n.geometry.pads[0].net = Some(0);
        assert!(PadJob::new(&n, 0).unwrap_err().contains("ground pad"));
    }

    /// The test board with a pair instead: two 40 x 60 mil pads 60 apart,
    /// 8 mil lines 8 apart leaving them to the right.
    fn pair_board() -> Board {
        let mut b = board();
        b.nets[1].name = "D_P".into();
        b.nets[2].name = "D_N".into();
        let g = &mut b.geometry;
        g.polygons.clear();
        let (pad, line) = (g.pads[0].clone(), g.tracks[0].clone());
        g.pads.clear();
        g.tracks.clear();
        for (net, s) in [(1, 1.0), (2, -1.0)] {
            g.pads.push(Pad {
                net: Some(net),
                name: net.to_string(),
                at: Point::mil(0.0, 30.0 * s),
                size_y: Length::from_mil(40.0),
                ..pad.clone()
            });
            let way = [[0.0, 30.0], [30.0, 30.0], [52.0, 8.0], [390.0, 8.0]];
            for w in way.windows(2) {
                g.tracks.push(Track {
                    net: Some(net),
                    start: Point::mil(w[0][0], w[0][1] * s),
                    end: Point::mil(w[1][0], w[1][1] * s),
                    width: Length::from_mil(8.0),
                    ..line.clone()
                });
            }
        }
        for v in &mut g.vias {
            let y = v.at.y.mil();
            v.at.y = Length::from_mil(y + 25.0 * y.signum());
        }
        crate::pour::pour_missing(&mut b);
        b
    }

    /// The test board with an SMA's pin instead, its body on top and the
    /// line on the bottom.
    fn pin_board() -> Board {
        let mut b = board();
        let g = &mut b.geometry;
        g.polygons.clear();
        g.vias.clear();
        g.tracks[0].layer = LayerRef::Copper(3);
        let p = &mut g.pads[0];
        p.layer = LayerRef::AllCopper;
        p.hole = Length::from_mil(60.0);
        p.size_x = Length::from_mil(90.0);
        p.size_y = Length::from_mil(90.0);
        p.shape = crate::PadShape::Round;
        for (x, y) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
            let mut q = g.pads[0].clone();
            q.net = Some(0);
            q.name = "2".into();
            q.at = Point::mil(100.0 * x, 100.0 * y);
            g.pads.push(q);
        }
        crate::pour::pour_missing(&mut b);
        b
    }

    #[test]
    fn a_few_points_give_the_whole_curve() {
        // Two reflections a third of a turn apart at the top.
        let s = |f: f64| {
            let p = -2.0 * std::f64::consts::PI * f / 18.0;
            C::new(0.1 + 0.3 * p.cos(), 0.3 * p.sin())
        };
        let job = PadJob::new(&board(), 0).unwrap();
        let all: Vec<f64> = (0..13).map(|i| 0.1 + 5.9 * f64::from(i) / 12.0).collect();
        let few = job.few(&all);
        assert!(
            few.len() < 8 && (few[few.len() - 1] - 6.0).abs() < 1e-9,
            "{few:?}"
        );
        let got: Vec<_> = few.iter().map(|&f| (f, s(f))).collect();
        for f in all {
            let (a, b) = (between(&got, f), s(f));
            assert!((a.re - b.re).hypot(a.im - b.im) < 1e-3, "{f}");
        }
    }

    #[test]
    fn a_pair_changes_together_over_one_cutout() {
        let b = pair_board();
        let job = PadJob::new(&b, 1).expect("job");
        assert!(job.is_pair() && job.ohms() == 100.0);
        assert_eq!((job.now.w, job.now.l, job.pads()), (40.0, 60.0, vec![1, 0]));
        assert!((job.now.via - 30.0).abs() < 1e-6, "{:?}", job.now);
        let (m, _) = job.model(&b).expect("model");
        let driven: Vec<_> = m.ports.iter().filter(|p| !p.passive).collect();
        assert!(driven.len() == 1 && matches!(driven[0].mode, Mode::Diff { .. }));
        assert_eq!(m.lumped.last().map(|l| (l.r, l.dir)), Some((100.0, 1)));
        let mut d = Design {
            w: 34.0,
            void: 6.0,
            depth: 1.0,
            ..job.now
        };
        job.leave_vias(&mut d);
        let c = job.board_with(&b, &d).expect("board");
        for p in &c.geometry.pads {
            assert!((p.size_y.mil() - 34.0).abs() < 1e-3);
        }
        // One opening: 30 + 17 + 6 across the lines, 36 along them.
        assert_eq!(c.geometry.cutouts.len(), 1);
        assert!(!copper_at(&c, 1, [0.0, 0.0]) && !copper_at(&c, 1, [34.0, 51.0]));
        assert!(copper_at(&c, 1, [0.0, 55.0]) && copper_at(&c, 1, [39.0, 0.0]));
        assert_eq!(
            format!("{:?}", c.geometry.vias),
            format!("{:?}", b.geometry.vias)
        );
        let again = PadJob::new(&c, 0).expect("job");
        for k in job.keys() {
            let (x, y) = (again.now.get(k).unwrap(), d.get(k).unwrap());
            assert!((x - y).abs() < 0.01, "{k} {x} {y}");
        }
        // They stop before they touch.
        let e = job.fits(&b, &Design { w: 58.0, ..job.now });
        assert!(e.unwrap_err().contains("each other"));
        // Lines that run apart are two single ones.
        let mut far = pair_board();
        far.geometry.tracks.retain(|t| t.end.x.mil() < 31.0);
        for t in &mut far.geometry.tracks {
            t.end.x = Length::from_mil(390.0);
        }
        far.geometry.polygons.clear();
        crate::pour::pour_missing(&mut far);
        assert!(!PadJob::new(&far, 0).expect("job").is_pair());
    }

    #[test]
    fn a_coax_pin_opens_every_plane() {
        let b = pin_board();
        let job = PadJob::new(&b, 0).expect("job");
        assert!(job.is_pin() && job.layer == 3);
        assert_eq!(job.keys(), ["w", "void"]);
        let (m, _) = job.model(&b).expect("model");
        // The line is driven; the coax's mouth, on top, is matched.
        assert_eq!(m.ports.iter().filter(|p| !p.passive).count(), 1);
        let mouth = m.ports.last().expect("a port");
        assert!(mouth.passive && mouth.axis == 2 && mouth.high && m.lumped.is_empty());
        let o = job.offers(&b);
        let void = o.iter().find(|v| v.key == "void").expect("void");
        // As far as the ground pins' holes, 141 - 30 away.
        assert!((void.hi - 61.5).abs() < 1.0, "{void:?}");
        let d = Design {
            w: 80.0,
            void: 30.0,
            ..job.now
        };
        let c = job.board_with(&b, &d).expect("board");
        assert_eq!(c.geometry.cutouts.len(), 3);
        for l in 0..3 {
            assert!(!copper_at(&c, l, [69.0, 0.0]) && copper_at(&c, l, [72.0, 0.0]));
        }
        assert!(copper_at(&c, 3, [-60.0, 0.0]));
        let again = PadJob::new(&c, 0).expect("job");
        assert!((again.now.void - 30.0).abs() < 0.01, "{:?}", again.now);
        // A line on the connector's own side would run into its body.
        let mut same = pin_board();
        same.geometry.tracks[0].layer = LayerRef::Copper(0);
        same.components.push(crate::Component {
            designator: "J1".into(),
            footprint: "SMA".into(),
            library_ref: None,
            x: Length(0),
            y: Length(0),
            rotation_deg: 0.0,
            side: Side::Top,
            sheet: None,
            params: Default::default(),
            locked: false,
        });
        for p in &mut same.geometry.pads {
            p.component = Some(0);
        }
        assert!(PadJob::new(&same, 0).unwrap_err().contains("body"));
        // And a header's pin is not a coax.
        let mut lone = pin_board();
        lone.geometry.pads.truncate(1);
        assert!(PadJob::new(&lone, 0).unwrap_err().contains("coaxial"));
    }

    /// Debug: S11 of the pair and the pin as drawn and opened, at two sizes
    /// of mesh. `PAD=pair|pin W=.. VOID=.. DOF=..`
    #[test]
    #[ignore]
    fn debug_pair_and_pin() {
        let var = |k: &str, d: f64| {
            std::env::var(k)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(d)
        };
        let pin = std::env::var("PAD").is_ok_and(|v| v == "pin");
        let b = if pin { pin_board() } else { pair_board() };
        let job = PadJob::new(&b, 0).expect("job");
        let mut d = Design {
            w: var("W", job.now.w),
            void: var("VOID", 0.0),
            depth: var("DEPTH", 1.0),
            ..job.now
        };
        job.leave_vias(&mut d);
        let mut plan = Plan::new(&job, &b, 1.0, 6.0);
        plan.unknowns = var("DOF", 90_000.0) as usize;
        let ts = solve_both(&b, &job, &plan, d, &|m| {
            eprintln!("{m}");
            true
        });
        for t in ts {
            println!("{:?} {:.0} s {:?}", t.design, t.secs, t.error);
            println!("{:.2?}", t.curve);
        }
    }
}
