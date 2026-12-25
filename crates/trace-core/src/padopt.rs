//! Optimising a connector's signal pad on the board: its width and length,
//! the ground cut-out under it and how near its ground vias stand, against
//! S11 goals. Each trial makes the change on a copy of the board as real
//! edits (pad size, pour cutouts, moved vias), pours the copper again and
//! solves the cut-out about the pad with the 3D FEM. What wins can be put
//! on the board with the same edits.
//!
//! The connector itself is not modelled: it is a 50 ohm lumped port from
//! the pad to the ground copper beside it. S11 is seen from the line.

use crate::antenna::{goal_fit, GoalFit, S11Goal};
use crate::edit::{apply_all, Edit, Prims, Shapes};
use crate::fem3d::{self, Lumped, Model, Setup};
use crate::geometry::{LayerRef, Pad};
use crate::optimize::{self, Eval, Method, Space};
use crate::planar::{self, Part};
use crate::{Board, Length, Point, Polygon};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;

type P = [f64; 2];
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
    /// Copper layers under the pad, nearest first.
    under: Vec<u8>,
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
        if p.hole.0 > 0 {
            return Err(
                "only surface pads for now: a through-hole pin needs its connector's own model"
                    .into(),
            );
        }
        let LayerRef::Copper(layer) = p.layer else {
            return Err("the pad is not on a copper layer".into());
        };
        let top = layer == 0;
        if !top && layer as usize != nl - 1 {
            return Err("the pad is not on an outer layer".into());
        }
        let ground = crate::cutout::ground_nets(board);
        let net = p.net.ok_or("the pad has no net")?;
        if ground.get(net as usize) == Some(&true) {
            return Err("that is a ground pad: pick the signal pad".into());
        }
        let h = half(p).ok_or("the pad is turned by an angle other than 90 degrees")?;
        let c = mil(p.at);
        // The line: the track ending on the pad that runs furthest from it.
        let far = |q: P| ((q[0] - c[0]).abs() - h[0]).max((q[1] - c[1]).abs() - h[1]);
        let mut ends: Vec<P> = Vec::new();
        for t in g
            .tracks
            .iter()
            .filter(|t| t.net == Some(net) && t.layer == p.layer && !t.text)
        {
            let (a, b) = (mil(t.start), mil(t.end));
            for (a, b) in [(a, b), (b, a)] {
                if far(a) <= 1.0 && far(b) > 1.0 {
                    ends.push(b);
                }
            }
        }
        let d = ends
            .into_iter()
            .max_by(|a, b| far(*a).total_cmp(&far(*b)))
            .map(|q| [q[0] - c[0], q[1] - c[1]])
            .ok_or("no track leaves the pad on its own layer")?;
        // The side of the pad it leaves by.
        let axis = usize::from(d[1].abs() * h[0] > d[0].abs() * h[1]);
        let up = d[axis] > 0.0;
        let o = 1 - axis;
        let first = if top {
            st.sheet[1] - st.sheet[0]
        } else {
            st.sheet[nl - 1] - st.sheet[nl - 2]
        };
        let m = (6.0 * first).clamp(60.0, 120.0);
        let win = [
            c[0] - h[0] - m,
            c[1] - h[1] - m,
            c[0] + h[0] + m,
            c[1] + h[1] + m,
        ];
        let deepest = 3.min(nl.saturating_sub(2).max(1));
        let under: Vec<u8> = (1..=deepest)
            .map(|k| if top { k as u8 } else { (nl - 1 - k) as u8 })
            .collect();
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
        for side in [-1.0, 1.0] {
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
                w: 2.0 * h[o],
                l: 2.0 * h[axis],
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
        };
        // A cut-out an earlier run made.
        let old = job.own_cutouts(board);
        if let Some(b) = old.first().map(|&i| bounds(&g.cutouts[i])) {
            job.now.void = ((b[2] - b[0]) / 2.0 - h[0]).max(-h[0].min(h[1]));
            job.now.depth = old.len() as f64;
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
                lo: r((0.6 * n.via).max(8.0)),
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

    fn halves(&self, d: &Design) -> P {
        if self.axis == 0 {
            [d.l / 2.0, d.w / 2.0]
        } else {
            [d.w / 2.0, d.l / 2.0]
        }
    }

    /// Pour cutouts centred on the pad, square to it, under it.
    fn own_cutouts(&self, board: &Board) -> Vec<usize> {
        let c = mil(board.geometry.pads[self.pad].at);
        (board.geometry.cutouts.iter().enumerate())
            .filter(|(_, q)| {
                let b = bounds(q);
                q.outline.len() == 4
                    && matches!(q.layer, LayerRef::Copper(l) if self.under.contains(&l))
                    && ((b[0] + b[2]) / 2.0 - c[0]).abs() < 0.1
                    && ((b[1] + b[3]) / 2.0 - c[1]).abs() < 0.1
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn sized(&self, board: &Board, d: &Design) -> Pad {
        let mut p = board.geometry.pads[self.pad].clone();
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
        let name = |n: Option<u32>| {
            n.and_then(|n| board.nets.get(n as usize))
                .map_or("copper with no net".to_string(), |n| n.name.clone())
        };
        let rule = |n: Option<u32>| crate::pour::pour_gaps(board, n).smd.max(3.0);
        let old = ring_of(&g.pads[self.pad]);
        let new = ring_of(&self.sized(board, d));
        let gap = rule(Some(self.net));
        let check = |dist: &dyn Fn(&[P]) -> f64, n: Option<u32>| -> Result<(), String> {
            let need = gap.min(dist(&old));
            if dist(&new) < need - 0.01 {
                return Err(format!("the pad comes too near to {}", name(n)));
            }
            Ok(())
        };
        if new != old {
            let other = |n: Option<u32>| n != Some(self.net);
            for p in g
                .pads
                .iter()
                .filter(|p| on_layer(p, self.layer) && other(p.net))
            {
                let r = ring_of(p);
                check(&|a| ring_ring(a, &r), p.net)?;
            }
            for t in g
                .tracks
                .iter()
                .filter(|t| t.layer == LayerRef::Copper(self.layer) && other(t.net) && !t.text)
            {
                let (a, b, w) = (mil(t.start), mil(t.end), t.width.mil() / 2.0);
                check(&|r| (seg_ring(a, b, r) - w).max(0.0), t.net)?;
            }
            for f in g.polygons.iter().filter(|f| {
                f.layer == LayerRef::Copper(self.layer) && f.pour.is_none() && other(f.net)
            }) {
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
            if v.net == Some(self.net) {
                continue;
            }
            let r = v.diameter.mil() / 2.0;
            let at0 = mil(v.at);
            let shift = moved(i).filter(|_| self.moves_vias(d));
            let at = shift.map_or(at0, |m| self.via_at(board, i, m.1, d));
            let layers = v.from_layer.min(v.to_layer)..=v.from_layer.max(v.to_layer);
            if layers.contains(&self.layer) {
                let need = gap.min((seg_ring(at0, at0, &old) - r).max(0.0));
                if seg_ring(at, at, &new) - r < need - 0.01 {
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
                if k != self.pad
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
        let new = self.halves(d);
        let c = mil(g.pads[self.pad].at);
        let reach = |h: P, m: f64| {
            [
                c[0] - h[0] - m,
                c[1] - h[1] - m,
                c[0] + h[0] + m,
                c[1] + h[1] + m,
            ]
        };
        let old = self.halves(&self.now);
        if (new[0] - old[0]).abs() > 1e-3 || (new[1] - old[1]).abs() > 1e-3 {
            let before = Prims::of(board);
            let mut after = before.clone();
            after.pads[self.pad] = self.sized(board, d);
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
        let n = if hv[0] > 0.5 && hv[1] > 0.5 {
            (d.depth.max(0.0) as usize).min(self.under.len())
        } else {
            0
        };
        let ring: Vec<Point> = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .iter()
            .map(|(u, v)| Point::mil(c[0] + u * hv[0], c[1] + v * hv[1]))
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
        let n = (d.depth as usize).min(self.under.len());
        if n == 0 {
            return Vec::new();
        }
        let (c, h) = (mil(board.geometry.pads[self.pad].at), self.halves(d));
        let hv = [h[0] + d.void, h[1] + d.void];
        if hv[0] <= 0.5 || hv[1] <= 0.5 {
            return Vec::new();
        }
        let ring =
            crate::shape::rect_ring([c[0] - hv[0], c[1] - hv[1]], [c[0] + hv[0], c[1] + hv[1]]);
        let mut nets: std::collections::BTreeSet<String> = Default::default();
        for t in &board.geometry.tracks {
            let LayerRef::Copper(l) = t.layer else {
                continue;
            };
            // On a layer beside one that is cut, but not the pad's own.
            let by = self.under[..n].iter().any(|&u| u.abs_diff(l) <= 1);
            if l != self.layer && by && t.net != Some(self.net) && !t.text {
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
        let (mut m, parts, _) = crate::cutout::model(board, self.win, true, 1.0, &[self.net])
            .map_err(|e| {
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

    /// Solves a board's cut-out over `sweep` (GHz): S11 in dB seen from
    /// the line, the other end in 50 ohm.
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
        setup.loads = (parts.iter().zip(&loads))
            .filter_map(|(p, l)| l.map(|l| (p.port, l.gamma(setup.f_adapt, 50.0))))
            .collect();
        let sol = fem3d::solve(&m, &setup, progress)?;
        let s = planar::with_loads(&sol, &parts, &loads);
        Ok(sol
            .f
            .iter()
            .zip(&s)
            .map(|(f, s)| (*f, 20.0 * s[0].abs().max(1e-9).log10()))
            .collect())
    }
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

/// Solves the board with `design` (as drawn: none) against `goals`.
fn trial(
    board: &Board,
    job: &PadJob,
    setup: &Setup,
    goals: &[S11Goal],
    design: Option<Design>,
    go: &dyn Fn(&str) -> bool,
) -> Trial {
    let t0 = std::time::Instant::now();
    let r = match &design {
        Some(d) => (job.board_with(board, d)).and_then(|b| job.s11(&b, setup, |m| go(m))),
        None => job.s11(board, setup, |m| go(m)),
    };
    let (curve, error) = match r {
        Ok(c) => (c, None),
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
    let setup = plan.setup();
    [None, Some(design)].map(|d| trial(board, job, &setup, &plan.goals, d, go))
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
    let setup = plan.setup();
    let mut solve = |design: Option<Design>| -> Trial {
        let t = trial(board, job, &setup, &plan.goals, design, go);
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
}
