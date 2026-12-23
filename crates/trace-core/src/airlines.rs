//! Airlines (Altium's connection lines): for each net that is not joined
//! up yet, the shortest straight lines that would join its pieces.

use crate::connectivity::{groups, Group};
use crate::{Board, Point};
use std::collections::BTreeMap;

type P = [f64; 2];

/// One connection still to be made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Airline {
    pub net: u32,
    /// Its ends (mil), each on a piece of the net's copper.
    pub ends: [P; 2],
    /// The parts whose pads it ends on.
    pub parts: [Option<u32>; 2],
    /// Those pads, by index.
    pub pads: [Option<usize>; 2],
}

/// A place on a piece of copper that a track could start from.
#[derive(Clone, Copy)]
struct Spot {
    at: P,
    part: Option<u32>,
    pad: Option<usize>,
    piece: usize,
}

fn mil(p: Point) -> P {
    [p.x.mil(), p.y.mil()]
}

/// Where a piece of copper can be joined: its pads, vias and track ends,
/// and corners of its copper areas.
fn spots(board: &Board, g: &Group, piece: usize) -> Vec<Spot> {
    let b = &board.geometry;
    let mut out: Vec<Spot> = Vec::new();
    let mut add = |at: P, pad: Option<usize>| {
        out.push(Spot {
            at,
            part: pad.and_then(|i| b.pads[i].component),
            pad,
            piece,
        })
    };
    for &i in &g.pads {
        add(mil(b.pads[i].at), Some(i));
    }
    for &i in &g.vias {
        add(mil(b.vias[i].at), None);
    }
    for &i in &g.tracks {
        let t = &b.tracks[i];
        add(mil(t.start), None);
        add(mil(t.end), None);
    }
    for &i in &g.arcs {
        let a = &b.arcs[i];
        for d in [a.start_deg, a.end_deg] {
            let (s, c) = d.to_radians().sin_cos();
            let r = a.radius.mil();
            add([a.center.x.mil() + r * c, a.center.y.mil() + r * s], None);
        }
    }
    // A pour has thousands of corners: some of them will do.
    for &i in &g.polygons {
        let ring = &b.polygons[i].outline;
        let step = ring.len().div_ceil(200).max(1);
        for q in ring.iter().step_by(step) {
            add(mil(*q), None);
        }
    }
    out
}

/// Every airline of the board, net by net.
pub fn airlines(board: &Board) -> Vec<Airline> {
    lines(board, |_| true)
}

/// The airlines between copper with pads on it: what is left to route,
/// without loose ends of track or stray vias.
pub fn open_ends(board: &Board) -> Vec<Airline> {
    lines(board, |g| !g.pads.is_empty())
}

fn lines(board: &Board, takes: impl Fn(&Group) -> bool) -> Vec<Airline> {
    let mut nets: BTreeMap<u32, Vec<Group>> = BTreeMap::new();
    for g in groups(board) {
        // A copper area on its own, reaching nothing, asks for nothing.
        let bare = g.pads.is_empty() && g.vias.is_empty();
        if !(bare && g.tracks.is_empty() && g.arcs.is_empty()) && takes(&g) {
            nets.entry(g.net).or_default().push(g);
        }
    }
    let mut out = Vec::new();
    for (net, list) in nets {
        if list.len() < 2 {
            continue;
        }
        let all: Vec<Spot> = (list.iter().enumerate())
            .flat_map(|(k, g)| spots(board, g, k))
            .collect();
        join(net, list.len(), &all, &mut out);
    }
    out
}

/// Prim's tree over the pieces: the nearest piece not joined yet is joined
/// where it comes nearest, until all are.
fn join(net: u32, pieces: usize, all: &[Spot], out: &mut Vec<Airline>) {
    // For each spot outside the tree, the nearest one in it.
    let mut near: Vec<(f64, usize)> = vec![(f64::MAX, 0); all.len()];
    let mut done = vec![false; pieces];
    let mut next = 0;
    loop {
        done[next] = true;
        let fresh = (0..all.len()).filter(|&i| all[i].piece == next);
        let mut fresh: Vec<usize> = fresh.collect();
        // By x, to look only at those that may be nearer than the best.
        fresh.sort_by(|&i, &j| all[i].at[0].total_cmp(&all[j].at[0]));
        let mut best: Option<(f64, usize)> = None;
        for (i, s) in all.iter().enumerate() {
            if done[s.piece] {
                continue;
            }
            let mid = fresh.partition_point(|&j| all[j].at[0] < s.at[0]);
            let mut look = |j: usize| {
                let q = all[j].at;
                let dx = (s.at[0] - q[0]).powi(2);
                if dx > near[i].0 {
                    return false;
                }
                let d = dx + (s.at[1] - q[1]).powi(2);
                // Of equals the first, whichever side it is found on.
                if d < near[i].0 || (d == near[i].0 && j < near[i].1) {
                    near[i] = (d, j);
                }
                true
            };
            for &j in &fresh[mid..] {
                if !look(j) {
                    break;
                }
            }
            for &j in fresh[..mid].iter().rev() {
                if !look(j) {
                    break;
                }
            }
            if near[i].0 < best.map_or(f64::MAX, |b| b.0) {
                best = Some((near[i].0, i));
            }
        }
        let Some((_, i)) = best else { return };
        let j = near[i].1;
        out.push(Airline {
            net,
            ends: [all[j].at, all[i].at],
            parts: [all[j].part, all[i].part],
            pads: [all[j].pad, all[i].pad],
        });
        next = all[i].piece;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LayerKind, LayerRef, Length, Net, Pad, StackLayer as Layer, Track};

    fn pad(net: u32, x: f64, y: f64, part: u32) -> Pad {
        Pad {
            layer: LayerRef::Copper(0),
            net: Some(net),
            component: Some(part),
            name: "1".into(),
            at: Point::mil(x, y),
            size_x: Length::from_mil(20.0),
            size_y: Length::from_mil(20.0),
            hole: Length(0),
            shape: crate::PadShape::Rect,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        }
    }

    #[test]
    fn shortest_lines_join_the_pieces() {
        let mut b = Board::default();
        b.stackup.layers = vec![Layer {
            name: "Top".into(),
            altium_id: None,
            kind: LayerKind::Copper,
            thickness: Length::from_mil(1.4),
            dielectric_constant: None,
            material: None,
            loss_tangent: None,
            roughness_um: None,
            spec_ghz: None,
            etch_factor: None,
        }];
        b.nets = vec![Net::default(), Net::default()];
        b.geometry.pads = vec![
            pad(0, 0.0, 0.0, 0),
            pad(0, 100.0, 0.0, 1),
            pad(0, 300.0, 0.0, 2),
            // Alone on its net: nothing to join.
            pad(1, 0.0, 500.0, 3),
        ];
        let a = airlines(&b);
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].ends, [[0.0, 0.0], [100.0, 0.0]]);
        assert_eq!(a[0].parts, [Some(0), Some(1)]);
        assert_eq!(a[1].ends, [[100.0, 0.0], [300.0, 0.0]]);

        // A track from the first pad: the line starts at its end.
        b.geometry.tracks.push(Track {
            layer: LayerRef::Copper(0),
            net: Some(0),
            start: Point::mil(0.0, 0.0),
            end: Point::mil(60.0, 50.0),
            width: Length::from_mil(8.0),
            component: None,
            text: false,
        });
        let a = airlines(&b);
        assert_eq!(a[0].ends, [[60.0, 50.0], [100.0, 0.0]]);

        // The rule check tells each, at the pad still to be reached.
        let v = crate::drc::check(&b, 10);
        let v: Vec<_> = (v.iter())
            .filter(|v| v.kind == crate::drc::Kind::Unrouted)
            .collect();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].at, [100.0, 0.0]);
        assert_eq!(v[0].items[0], Some(crate::drc::Item::Pad(1)));
        // A loose piece of track is not something left to route.
        let mut loose = b.clone();
        loose.geometry.pads.truncate(1);
        loose.geometry.tracks[0].start = Point::mil(500.0, 500.0);
        assert_eq!(airlines(&loose).len(), 1);
        assert!(open_ends(&loose).is_empty());

        // Joined up to the second pad: one line left.
        b.geometry.tracks[0].end = Point::mil(100.0, 0.0);
        let a = airlines(&b);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].ends, [[100.0, 0.0], [300.0, 0.0]]);
    }
}
