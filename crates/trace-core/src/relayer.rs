//! Tracks put on another copper layer with their net kept whole: a via
//! goes in where copper stays behind on the old layer, and a via that then
//! joins nothing goes out. And the run of copper a track belongs to.

use crate::board::Board;
use crate::edit::Edit;
use crate::geometry::{Arc, LayerRef, Pad, Point, Via};
use crate::select::Sel;
use crate::units::Length;

type P = [f64; 2];

/// Ends this close (mil) are one point.
const NEAR: f64 = 0.5;

fn mil(p: Point) -> P {
    [p.x.mil(), p.y.mil()]
}

fn far(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn arc_ends(a: &Arc) -> [P; 2] {
    let [x, y] = mil(a.center);
    [a.start_deg, a.end_deg].map(|d| {
        let (s, c) = d.to_radians().sin_cos();
        [x + a.radius.mil() * c, y + a.radius.mil() * s]
    })
}

/// Whether `p` lies on the pad, taken as its box.
fn on_pad(pad: &Pad, p: P) -> bool {
    let c = mil(pad.at);
    let (s, k) = (-pad.rotation_deg).to_radians().sin_cos();
    let (dx, dy) = (p[0] - c[0], p[1] - c[1]);
    let (u, v) = (dx * k - dy * s, dx * s + dy * k);
    u.abs() <= pad.size_x.mil() / 2.0 + NEAR && v.abs() <= pad.size_y.mil() / 2.0 + NEAR
}

fn pad_on(pad: &Pad, l: u8) -> bool {
    pad.hole.0 > 0 || pad.layer == LayerRef::Copper(l)
}

/// How far `p` is from the line a-b.
fn off_line(p: P, a: P, b: P) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let n = d[0] * d[0] + d[1] * d[1];
    let t = if n > 0.0 {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / n).clamp(0.0, 1.0)
    } else {
        0.0
    };
    far(p, [a[0] + t * d[0], a[1] + t * d[1]])
}

/// Moves the selected tracks and arcs to copper layer `to`; vias put in
/// are `via` (diameter, hole; mil) and go through the whole board. Also
/// says how many vias went in and out. `Err` says why it cannot.
pub fn to_layer(
    board: &Board,
    sel: &Sel,
    to: u8,
    via: [f64; 2],
) -> Result<(Vec<Edit>, usize, usize), String> {
    let g = &board.geometry;
    let layers = board.stackup.copper_layers().count().max(2) as u8;
    if to >= layers {
        return Err("No such layer.".into());
    }
    let mut edits = Vec::new();
    // Ends of what moves: where, the old layer and the net.
    let mut ends: Vec<(P, u8, Option<u32>)> = Vec::new();
    for &i in &sel.tracks {
        let Some(t) = g.tracks.get(i) else { continue };
        let LayerRef::Copper(l) = t.layer else {
            continue;
        };
        if l == to || t.component.is_some() || t.text {
            continue;
        }
        ends.extend([t.start, t.end].map(|p| (mil(p), l, t.net)));
        let mut n = t.clone();
        n.layer = LayerRef::Copper(to);
        edits.push(Edit::RemoveTrack {
            index: i,
            track: t.clone(),
        });
        edits.push(Edit::InsertTrack { index: i, track: n });
    }
    for &i in &sel.arcs {
        let Some(a) = g.arcs.get(i) else { continue };
        let LayerRef::Copper(l) = a.layer else {
            continue;
        };
        if l == to || a.component.is_some() {
            continue;
        }
        ends.extend(arc_ends(a).map(|p| (p, l, a.net)));
        let mut n = a.clone();
        n.layer = LayerRef::Copper(to);
        edits.push(Edit::RemoveArc {
            index: i,
            arc: a.clone(),
        });
        edits.push(Edit::InsertArc { index: i, arc: n });
    }
    if edits.is_empty() {
        return Err("Nothing here to move to that layer.".into());
    }
    let mut after = board.clone();
    crate::edit::apply_all(&mut after, &edits);
    let h = &after.geometry;
    // Whether copper of the net is at `p` on layer `l` once moved. Pours
    // are poured again around what moved, so they count only by net.
    let copper = |p: P, l: u8, net: Option<u32>| {
        let on = LayerRef::Copper(l);
        (h.tracks.iter())
            .filter(|t| t.net == net && t.layer == on)
            .any(|t| off_line(p, mil(t.start), mil(t.end)) < NEAR)
            || (h.arcs.iter())
                .filter(|a| a.net == net && a.layer == on)
                .any(|a| arc_ends(a).iter().any(|e| far(*e, p) < NEAR))
            || (h.pads.iter()).any(|q| q.net == net && pad_on(q, l) && on_pad(q, p))
    };
    let mut added: Vec<P> = Vec::new();
    let mut gone: Vec<usize> = Vec::new();
    for (p, old, net) in ends {
        let (lo, hi) = (old.min(to), old.max(to));
        let through = (h.pads.iter())
            .any(|q| q.net == net && q.hole.0 > 0 && q.stack.is_empty() && on_pad(q, p));
        let mine: Vec<usize> = (0..h.vias.len())
            .filter(|&i| h.vias[i].net == net && far(mil(h.vias[i].at), p) < NEAR)
            .collect();
        let joined = (mine.iter()).any(|&i| {
            let v = &h.vias[i];
            v.from_layer.min(v.to_layer) <= lo && v.from_layer.max(v.to_layer) >= hi
        });
        if copper(p, old, net) && !through && !joined && !added.iter().any(|a| far(*a, p) < NEAR) {
            added.push(p);
            edits.push(Edit::InsertVia {
                index: h.vias.len() + added.len() - 1,
                via: Via {
                    net,
                    from_layer: 0,
                    to_layer: layers - 1,
                    at: Point {
                        x: Length::from_mil(p[0]),
                        y: Length::from_mil(p[1]),
                    },
                    diameter: Length::from_mil(via[0]),
                    hole: Length::from_mil(via[1]),
                    rings: Vec::new(),
                    fab: Default::default(),
                },
            });
        }
        // A via left with copper on one layer only, on a net no pour
        // carries, joins nothing any more.
        let poured =
            (h.pours.iter()).any(|q| q.net == net) || { h.polygons.iter().any(|q| q.net == net) };
        if net.is_some() && !poured && mine.len() == 1 && !gone.contains(&mine[0]) {
            let v = &h.vias[mine[0]];
            let (a, b) = (v.from_layer.min(v.to_layer), v.from_layer.max(v.to_layer));
            if (a..=b).filter(|&l| copper(p, l, net)).count() < 2 {
                gone.push(mine[0]);
            }
        }
    }
    // New vias are last, so those taken out do not shift them wrongly.
    gone.sort_unstable();
    for &i in gone.iter().rev() {
        edits.push(Edit::RemoveVia {
            index: i,
            via: h.vias[i].clone(),
        });
    }
    Ok((edits, added.len(), gone.len()))
}

/// The run the selected tracks and arcs belong to: copper of their net
/// joined end to end on their layer, up to the pads and vias it meets.
pub fn run(board: &Board, sel: &Sel) -> Sel {
    let g = &board.geometry;
    let mut out = sel.clone();
    let mut todo: Vec<(P, LayerRef, Option<u32>)> = Vec::new();
    let track = |i: usize| g.tracks.get(i).filter(|t| t.component.is_none() && !t.text);
    for t in sel.tracks.iter().filter_map(|&i| track(i)) {
        todo.extend([t.start, t.end].map(|p| (mil(p), t.layer.clone(), t.net)));
    }
    for a in sel.arcs.iter().filter_map(|&i| g.arcs.get(i)) {
        todo.extend(arc_ends(a).map(|p| (p, a.layer.clone(), a.net)));
    }
    while let Some((p, layer, net)) = todo.pop() {
        let LayerRef::Copper(l) = layer else { continue };
        let stop = (g.vias.iter()).any(|v| v.net == net && far(mil(v.at), p) < NEAR)
            || (g.pads.iter()).any(|q| q.net == net && pad_on(q, l) && on_pad(q, p));
        if stop {
            continue;
        }
        for (i, t) in g.tracks.iter().enumerate() {
            let e = [mil(t.start), mil(t.end)];
            if t.net == net
                && t.layer == layer
                && t.component.is_none()
                && !t.text
                && e.iter().any(|q| far(*q, p) < NEAR)
                && out.tracks.insert(i)
            {
                todo.extend(e.map(|q| (q, layer.clone(), net)));
            }
        }
        for (i, a) in g.arcs.iter().enumerate() {
            let e = arc_ends(a);
            if a.net == net
                && a.layer == layer
                && a.component.is_none()
                && e.iter().any(|q| far(*q, p) < NEAR)
                && out.arcs.insert(i)
            {
                todo.extend(e.map(|q| (q, layer.clone(), net)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{PadShape, Track};
    use crate::{LayerKind, StackLayer};
    use std::collections::BTreeSet;

    fn pt(p: P) -> Point {
        Point {
            x: Length::from_mil(p[0]),
            y: Length::from_mil(p[1]),
        }
    }

    /// Two surface pads joined by three tracks on the top of two layers.
    fn board() -> Board {
        let mut b = Board::default();
        for n in ["Top", "Bottom"] {
            b.stackup.layers.push(StackLayer {
                name: n.into(),
                altium_id: None,
                kind: LayerKind::Copper,
                thickness: Length(0),
                dielectric_constant: None,
                loss_tangent: None,
                roughness_um: None,
                material: None,
                spec_ghz: None,
                etch_factor: None,
            });
        }
        for x in [0.0, 300.0] {
            b.geometry.pads.push(Pad {
                layer: LayerRef::Copper(0),
                net: Some(0),
                component: None,
                name: "1".into(),
                at: pt([x, 0.0]),
                size_x: Length::from_mil(30.0),
                size_y: Length::from_mil(30.0),
                hole: Length(0),
                shape: PadShape::Rect,
                rotation_deg: 0.0,
                outline: Vec::new(),
                stack: Vec::new(),
                fab: Default::default(),
            });
        }
        for x in [0.0, 100.0, 200.0] {
            b.geometry.tracks.push(Track {
                layer: LayerRef::Copper(0),
                net: Some(0),
                start: pt([x, 0.0]),
                end: pt([x + 100.0, 0.0]),
                width: Length::from_mil(10.0),
                component: None,
                text: false,
            });
        }
        b
    }

    fn sel(tracks: &[usize]) -> Sel {
        Sel {
            tracks: tracks.iter().copied().collect(),
            ..Sel::default()
        }
    }

    fn moved(b: &Board, s: &Sel, to: u8) -> (Board, usize, usize) {
        let (e, i, o) = to_layer(b, s, to, [20.0, 10.0]).unwrap();
        let mut c = b.clone();
        crate::edit::apply_all(&mut c, &e);
        (c, i, o)
    }

    #[test]
    fn vias_go_in_where_copper_stays_and_out_again_coming_back() {
        let b = board();
        let (c, i, o) = moved(&b, &sel(&[1]), 1);
        assert_eq!((i, o), (2, 0));
        assert_eq!(c.geometry.tracks[1].layer, LayerRef::Copper(1));
        // Its neighbour follows: the via between them goes, one comes in
        // at the pad.
        let (d, i, o) = moved(&c, &sel(&[2]), 1);
        assert_eq!((i, o, d.geometry.vias.len()), (1, 1, 2));
        let (e, i, o) = moved(&d, &sel(&[1, 2]), 0);
        assert_eq!((i, o, e.geometry.vias.len()), (0, 2, 0));
        assert!(to_layer(&b, &sel(&[1]), 0, [20.0, 10.0]).is_err());
        assert!(to_layer(&b, &sel(&[1]), 7, [20.0, 10.0]).is_err());
    }

    #[test]
    fn a_plane_keeps_the_via_and_a_pin_needs_none() {
        let mut b = board();
        b.geometry.pads[0].hole = Length::from_mil(12.0);
        let (_, i, _) = moved(&b, &sel(&[0]), 1);
        assert_eq!(i, 1);
        let (c, ..) = moved(&board(), &sel(&[1]), 1);
        let mut c = c;
        c.geometry.polygons.push(crate::geometry::Polygon {
            layer: LayerRef::Copper(0),
            net: Some(0),
            outline: Vec::new(),
            holes: Vec::new(),
            pour: None,
            component: None,
            teardrop: false,
        });
        assert_eq!(moved(&c, &sel(&[1]), 0).2, 0);
    }

    #[test]
    fn a_run_stops_at_pads_and_vias() {
        let b = board();
        assert_eq!(run(&b, &sel(&[1])).tracks, BTreeSet::from([0, 1, 2]));
        let (c, ..) = moved(&b, &sel(&[1]), 1);
        assert_eq!(run(&c, &sel(&[0])).tracks, BTreeSet::from([0]));
        // A net that touches is not followed.
        let mut b = b;
        b.geometry.tracks[2].net = Some(1);
        assert_eq!(run(&b, &sel(&[0])).tracks, BTreeSet::from([0, 1]));
    }
}
