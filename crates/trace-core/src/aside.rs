//! Tracks and vias of other nets step aside for parts put down on them, as
//! they do for a route (`push`).

use crate::edit::Edit;
use crate::push::{push, Pushed, Pusher};
use crate::route::{board_clearance, Item, Obstacles, P};
use crate::{Board, LayerRef, Pad, PadShape, Point};
use std::time::{Duration, Instant};

/// Trying pads one at a time stops after this.
const LONG: Duration = Duration::from_millis(400);

/// What steps aside for a move.
#[derive(Clone, Debug, Default)]
pub struct Aside {
    /// Numbered as on the board before the move.
    pub pushed: Pushed,
    /// The edits that follow the move's own.
    pub edits: Vec<Edit>,
    /// Whether something is still too close that did not go.
    pub left: bool,
}

fn xy(p: Point) -> P {
    [p.x.mil(), p.y.mil()]
}

/// A pad as capsules: one along its middle, and its edges for the corners.
fn shapes(p: &Pad, last: u8) -> Vec<Pusher> {
    let (from, to) = match p.layer {
        LayerRef::Copper(l) => (l, l),
        LayerRef::AllCopper => (0, last),
        _ => return Vec::new(),
    };
    let c = xy(p.at);
    let (sin, cos) = p.rotation_deg.to_radians().sin_cos();
    let at = |u: f64, v: f64| [c[0] + u * cos - v * sin, c[1] + u * sin + v * cos];
    let (hx, hy) = (p.size_x.mil() / 2.0, p.size_y.mil() / 2.0);
    let r = hx.min(hy);
    let one = |a: P, b: P, r: f64| Pusher {
        from,
        to,
        a,
        b,
        r,
        nets: vec![p.net],
    };
    let mut out = vec![one(at(r - hx, r - hy), at(hx - r, hy - r), r)];
    if p.shape != PadShape::Round {
        let k = [at(-hx, -hy), at(hx, -hy), at(hx, hy), at(-hx, hy)];
        out.extend((0..4).map(|i| one(k[i], k[(i + 1) % 4], 0.0)));
    }
    out
}

/// What of `board` has to step aside when `edits` (a move of parts, with
/// the copper that goes along) are done.
pub fn aside(board: &Board, edits: &[Edit]) -> Aside {
    let mut after = board.clone();
    for e in edits {
        e.apply(&mut after);
    }
    let (old, new) = (&board.geometry, &after.geometry);
    let last = board.stackup.copper_layers().count().max(1) as u8 - 1;
    let same = |i: usize| {
        (old.pads.get(i)).is_some_and(|o| {
            let n = &new.pads[i];
            o.at == n.at && o.layer == n.layer && o.rotation_deg == n.rotation_deg
        })
    };
    let moved: Vec<usize> = (0..new.pads.len()).filter(|&i| !same(i)).collect();
    let pads: Vec<Vec<Pusher>> = moved.iter().map(|&i| shapes(&new.pads[i], last)).collect();
    // The parts' own pads may be closer to each other than the clearance:
    // they push, but are not in each other's way.
    let mut rest = after.clone();
    for &i in moved.iter().rev() {
        rest.geometry.pads.remove(i);
    }
    let obstacles = Obstacles::with_rules(&rest);
    let clearance = board_clearance(board);
    let mut all = pads.clone();
    for (i, t) in new.tracks.iter().enumerate() {
        let was = (old.tracks.get(i)).is_some_and(|o| (o.start, o.end) == (t.start, t.end));
        if let (LayerRef::Copper(l), false, false) = (&t.layer, was, t.text) {
            let half = t.width.mil() / 2.0;
            all.push(vec![Pusher::track(
                *l,
                xy(t.start),
                xy(t.end),
                half,
                &[t.net],
            )]);
        }
    }
    for (i, v) in new.vias.iter().enumerate() {
        if old.vias.get(i).is_none_or(|o| o.at != v.at) {
            let d = v.diameter.mil();
            let (a, b) = (v.from_layer, v.to_layer);
            all.push(vec![Pusher::via(xy(v.at), d, a, b, &[v.net])]);
        }
    }
    // Those too close to something that can go.
    let near = |p: &Pusher| {
        let mut hit = false;
        for l in p.from..=p.to {
            let mut see = |i: Item, _: Option<u32>, _: f64| hit |= i.movable();
            obstacles.hits(Some(l), p.a, p.b, p.r, &p.nets, clearance, &mut see);
        }
        hit
    };
    all.retain(|one| one.iter().any(near));
    if all.is_empty() {
        return Aside::default();
    }
    // The pads stay where they are put, whatever else goes.
    let keep: Vec<Pusher> = pads.into_iter().flatten().collect();
    let go = |some: &[&Vec<Pusher>]| {
        let some: Vec<Pusher> = some.iter().flat_map(|p| p.iter().cloned()).collect();
        push(&after, &obstacles, clearance, &some, &keep)
    };
    let every: Vec<&Vec<Pusher>> = all.iter().collect();
    let mut left = false;
    let pushed = go(&every).or_else(|| {
        // Not all of it can go: as much as can.
        left = true;
        let start = Instant::now();
        let (mut some, mut best) = (Vec::new(), None);
        for p in every {
            if start.elapsed() > LONG {
                break;
            }
            some.push(p);
            match go(&some) {
                Some(s) => best = Some(s),
                None => {
                    some.pop();
                }
            }
        }
        best
    });
    let pushed = pushed.unwrap_or_default();
    Aside {
        edits: pushed.edits(&after, new.tracks.len()),
        pushed,
        left,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::place::Placement;
    use crate::*;

    fn at(x: f64, y: f64) -> Point {
        Point::mil(x, y)
    }

    fn pad(part: Option<u32>, net: u32, x: f64, y: f64) -> Pad {
        Pad {
            layer: LayerRef::Copper(0),
            net: Some(net),
            component: part,
            name: "1".into(),
            at: at(x, y),
            size_x: Length::from_mil(20.0),
            size_y: Length::from_mil(20.0),
            hole: Length(0),
            shape: PadShape::Rect,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        }
    }

    #[test]
    fn a_track_steps_aside_for_a_part_and_undo_puts_it_back() {
        let mut b = Board::default();
        b.stackup.layers.push(StackLayer {
            name: "Top".into(),
            altium_id: None,
            kind: LayerKind::Copper,
            thickness: Length::from_mil(1.4),
            dielectric_constant: None,
            loss_tangent: None,
            roughness_um: None,
            material: None,
            spec_ghz: None,
            etch_factor: None,
        });
        for n in ["A", "B", "C"] {
            b.nets.push(Net {
                name: n.into(),
                ..Default::default()
            });
        }
        b.components.push(Component {
            designator: "R1".into(),
            footprint: String::new(),
            library_ref: None,
            x: Length(0),
            y: Length(0),
            rotation_deg: 0.0,
            side: Side::Top,
            sheet: None,
            params: Default::default(),
            locked: false,
        });
        // Its pads are closer to each other than the clearance.
        b.geometry.pads = vec![
            pad(Some(0), 0, -12.0, 0.0),
            pad(Some(0), 1, 12.0, 0.0),
            pad(None, 2, -300.0, 200.0),
            pad(None, 2, 300.0, 200.0),
        ];
        b.geometry.tracks.push(Track {
            layer: LayerRef::Copper(0),
            net: Some(2),
            start: at(-300.0, 200.0),
            end: at(300.0, 200.0),
            width: Length::from_mil(6.0),
            component: None,
            text: false,
        });
        let from = Placement::of(&b, 0).unwrap();
        let go = |y: f64| {
            let to = Placement {
                y: Length::from_mil(y),
                ..from
            };
            vec![Edit::PlaceComponent { index: 0, from, to }]
        };
        // Clear of it nothing goes.
        assert!(aside(&b, &go(100.0)).edits.is_empty());
        let mut edits = go(190.0);
        let a = aside(&b, &edits);
        assert!(!a.left && a.pushed.remove == [0], "{a:?}");
        edits.extend(a.edits);
        let mut h = crate::edit::History::default();
        let list = |b: &Board| format!("{:?}", b.geometry.tracks);
        let before = list(&b);
        h.apply(&mut b, "Moved R1", edits);
        let clear = board_clearance(&b);
        for t in &b.geometry.tracks {
            // The pads reach from y = 180 to 200.
            let (s, e) = (xy(t.start), xy(t.end));
            for x in [-22.0, 0.0, 22.0] {
                let d = crate::route::point_seg([x, 200.0], s, e);
                assert!(d - 3.0 > clear - 0.1, "{t:?}");
            }
        }
        // It still joins the two pads.
        let ends: Vec<Point> = (b.geometry.tracks.iter())
            .flat_map(|t| [t.start, t.end])
            .collect();
        assert!(ends.contains(&at(-300.0, 200.0)) && ends.contains(&at(300.0, 200.0)));
        h.undo(&mut b);
        assert_eq!(list(&b), before);
        // Onto the end of a track, which cannot go.
        let to = Placement {
            x: Length::from_mil(300.0),
            y: Length::from_mil(200.0),
            ..from
        };
        let a = aside(&b, &[Edit::PlaceComponent { index: 0, from, to }]);
        assert!(a.left && a.edits.is_empty(), "{a:?}");
    }
}
