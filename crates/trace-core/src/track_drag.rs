//! Dragging track segments as Altium does: a single segment slides
//! sideways (across itself), and the tracks joined to its ends stretch
//! along their own direction to meet it, so the route stays connected.
//! Several selected tracks move by the drag as they are, and each track
//! joined to them stretches its joined end along. An end that sat on a
//! pad or via with no other track there gets a new joining track.

use crate::edit::Edit;
use crate::select::Sel;
use crate::{Board, LayerRef, Point, Track};

type V = [f64; 2];

/// Changed tracks by index, and new joining tracks.
pub type Dragged = (Vec<(usize, Track)>, Vec<Track>);

fn v(p: Point) -> V {
    [p.x.0 as f64, p.y.0 as f64]
}

fn pt(p: V) -> Point {
    Point {
        x: crate::Length(p[0].round() as i64),
        y: crate::Length(p[1].round() as i64),
    }
}

fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1]]
}

fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1]]
}

fn cross(a: V, b: V) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

/// Ends closer than this (nm, a tenth of a mil) are joined.
const JOIN: f64 = 2540.0;

fn near(a: V, b: V) -> bool {
    (a[0] - b[0]).hypot(a[1] - b[1]) < JOIN
}

/// Where the line through `f` toward `e` meets the line through `q`
/// along `dir`, if it does in front of `f` (the joined track keeps its
/// direction and only gets longer or shorter).
fn meet(f: V, e: V, q: V, dir: V) -> Option<V> {
    let u = sub(e, f);
    let c = cross(u, dir);
    if c.abs() < 1e-9 * u[0].hypot(u[1]).max(1.0) * dir[0].hypot(dir[1]).max(1.0) {
        return None;
    }
    let s = cross(sub(q, f), dir) / c;
    (s > 0.05).then(|| add(f, [u[0] * s, u[1] * s]))
}

fn copper(t: &Track) -> bool {
    matches!(t.layer, LayerRef::Copper(_)) && t.component.is_none() && !t.text
}

/// Whether a pad or via joins copper layer `l` at `p`.
fn pad_or_via_at(board: &Board, l: u8, p: V) -> bool {
    let g = &board.geometry;
    g.pads.iter().any(|pad| {
        matches!(pad.layer, LayerRef::AllCopper) || pad.layer == LayerRef::Copper(l)
    } && near(v(pad.at), p))
        || g.vias
            .iter()
            .any(|w| w.from_layer <= l && l <= w.to_layer && near(v(w.at), p))
}

/// The tracks after dragging the selected tracks by `d` (nm): the
/// changed tracks by index, and new joining tracks. None when the
/// selection is not tracks alone.
pub fn dragged(board: &Board, sel: &Sel, d: V) -> Option<Dragged> {
    if sel.tracks.is_empty() || sel.len() != sel.tracks.len() {
        return None;
    }
    let tracks = &board.geometry.tracks;
    if sel
        .tracks
        .iter()
        .any(|&i| tracks.get(i).is_none_or(|t| !copper(t)))
    {
        return None;
    }
    let mut new: Vec<(usize, Track)> = Vec::new();
    let mut added = Vec::new();
    let set = |i: usize, start: bool, p: V, new: &mut Vec<(usize, Track)>| {
        let k = match new.iter().position(|(j, _)| *j == i) {
            Some(k) => k,
            None => {
                new.push((i, tracks[i].clone()));
                new.len() - 1
            }
        };
        if start {
            new[k].1.start = pt(p);
        } else {
            new[k].1.end = pt(p);
        }
    };
    let single = sel.tracks.len() == 1;
    for &i in &sel.tracks {
        let t = &tracks[i];
        let (a, b) = (v(t.start), v(t.end));
        let dir = sub(b, a);
        let len = dir[0].hypot(dir[1]);
        // One segment slides only across itself.
        let off = if single && len > 0.0 {
            let n = [-dir[1] / len, dir[0] / len];
            let k = d[0] * n[0] + d[1] * n[1];
            [n[0] * k, n[1] * k]
        } else {
            d
        };
        let LayerRef::Copper(l) = t.layer else {
            continue;
        };
        for (start, e) in [(true, a), (false, b)] {
            let mut mine = add(e, off);
            // Tracks not dragged with an end here.
            let joined: Vec<(usize, bool, V)> = tracks
                .iter()
                .enumerate()
                .filter(|(j, o)| !sel.tracks.contains(j) && o.layer == t.layer && copper(o))
                .filter_map(|(j, o)| {
                    if near(v(o.start), e) {
                        Some((j, true, v(o.end)))
                    } else if near(v(o.end), e) {
                        Some((j, false, v(o.start)))
                    } else {
                        None
                    }
                })
                .collect();
            if single {
                if let Some(p) = joined.iter().find_map(|&(_, _, f)| meet(f, e, mine, dir)) {
                    mine = p;
                }
            }
            for &(j, js, f) in &joined {
                // Each joined track keeps its direction where it can.
                let p = if single {
                    meet(f, e, mine, dir)
                        .filter(|p| near(*p, mine))
                        .unwrap_or(mine)
                } else {
                    mine
                };
                set(j, js, p, &mut new);
            }
            if joined.is_empty() && (off[0] != 0.0 || off[1] != 0.0) && pad_or_via_at(board, l, e) {
                added.push(Track {
                    start: pt(e),
                    end: pt(mine),
                    ..t.clone()
                });
            }
            set(i, start, mine, &mut new);
        }
    }
    Some((new, added))
}

/// The edits for dragging the selected tracks by `dx`, `dy` mil; None
/// when the selection is not tracks alone (move it as a whole instead).
pub fn edits(board: &Board, sel: &Sel, dx: f64, dy: f64) -> Option<Vec<Edit>> {
    let nm = crate::Length::NM_PER_MIL;
    let (new, added) = dragged(board, sel, [dx * nm, dy * nm])?;
    let mut out = Vec::new();
    for (i, t) in new {
        out.push(Edit::RemoveTrack {
            index: i,
            track: board.geometry.tracks[i].clone(),
        });
        out.push(Edit::InsertTrack { index: i, track: t });
    }
    let n = board.geometry.tracks.len();
    for (k, t) in added.into_iter().enumerate() {
        out.push(Edit::InsertTrack {
            index: n + k,
            track: t,
        });
    }
    Some(out)
}

/// The edits for dragging the selected vias and pads by `dx`, `dy` mil: the
/// ends of tracks on them follow. None when anything else is selected.
pub fn vias(board: &Board, sel: &Sel, dx: f64, dy: f64) -> Option<Vec<Edit>> {
    if sel.is_empty() || sel.len() != sel.vias.len() + sel.pads.len() {
        return None;
    }
    let g = &board.geometry;
    let shift = |p: Point| Point {
        x: crate::Length::from_mil(p.x.mil() + dx),
        y: crate::Length::from_mil(p.y.mil() + dy),
    };
    // Each one's place and the copper layers it is on.
    let vias = (sel.vias.iter().filter_map(|&i| g.vias.get(i))).map(|w| {
        (
            w.at,
            w.from_layer.min(w.to_layer),
            w.from_layer.max(w.to_layer),
        )
    });
    let pads = (sel.pads.iter().filter_map(|&i| g.pads.get(i))).map(|p| match p.layer {
        LayerRef::Copper(l) if p.hole.0 == 0 => (p.at, l, l),
        _ => (p.at, 0, u8::MAX),
    });
    let moved: Vec<(Point, u8, u8)> = vias.chain(pads).collect();
    // The new place of a track's end that is on one of them.
    let follow = |t: &Track, p: Point| {
        let LayerRef::Copper(l) = t.layer else {
            return p;
        };
        (moved.iter())
            .find(|w| w.1 <= l && l <= w.2 && near(v(w.0), v(p)))
            .map_or(p, |w| shift(w.0))
    };
    let mut out = Vec::new();
    for (i, t) in g.tracks.iter().enumerate().filter(|(_, t)| copper(t)) {
        let to = Track {
            start: follow(t, t.start),
            end: follow(t, t.end),
            ..t.clone()
        };
        if to.start != t.start || to.end != t.end {
            out.push(Edit::RemoveTrack {
                index: i,
                track: t.clone(),
            });
            out.push(Edit::InsertTrack {
                index: i,
                track: to,
            });
        }
    }
    out.extend(crate::select::move_by(board, sel, dx, dy));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Length;

    fn tr(a: [f64; 2], b: [f64; 2]) -> Track {
        let p = |q: [f64; 2]| Point {
            x: Length::from_mil(q[0]),
            y: Length::from_mil(q[1]),
        };
        Track {
            layer: LayerRef::Copper(0),
            net: Some(0),
            start: p(a),
            end: p(b),
            width: Length::from_mil(10.0),
            component: None,
            text: false,
        }
    }

    fn mil(p: Point) -> [f64; 2] {
        [
            (p.x.mil() * 1000.0).round() / 1000.0,
            (p.y.mil() * 1000.0).round() / 1000.0,
        ]
    }

    #[test]
    fn a_dragged_segment_keeps_its_neighbours_joined() {
        // A 45° jog: across, down at 45°, across again.
        let mut b = Board::default();
        b.geometry.tracks = vec![
            tr([0.0, 100.0], [100.0, 100.0]),
            tr([100.0, 100.0], [200.0, 0.0]),
            tr([200.0, 0.0], [300.0, 0.0]),
        ];
        let mut sel = Sel::default();
        sel.tracks.insert(1);
        // Dragged straight right: slides across itself by the normal part.
        let e = edits(&b, &sel, 50.0, 0.0).unwrap();
        for x in &e {
            x.apply(&mut b);
        }
        let t = &b.geometry.tracks;
        // Joined ends meet the moved segment, still on their lines.
        assert_eq!(mil(t[0].end), mil(t[1].start));
        assert_eq!(mil(t[2].start), mil(t[1].end));
        assert_eq!(mil(t[0].end)[1], 100.0);
        assert_eq!(mil(t[2].start)[1], 0.0);
        // The segment still runs at 45°, its line moved 50 mil right.
        let (s, en) = (mil(t[1].start), mil(t[1].end));
        assert!((s[0] - en[0] + 100.0).abs() < 1e-6 && (s[1] - en[1] - 100.0).abs() < 1e-6);
        assert_eq!(s, [150.0, 100.0]);
        assert_eq!(b.geometry.tracks.len(), 3);
    }

    #[test]
    fn an_end_on_a_via_gets_a_joining_track() {
        let mut b = Board::default();
        b.geometry.tracks = vec![tr([0.0, 0.0], [100.0, 0.0])];
        b.geometry.vias.push(crate::Via {
            net: Some(0),
            from_layer: 0,
            to_layer: 1,
            at: Point {
                x: Length::from_mil(0.0),
                y: Length::from_mil(0.0),
            },
            diameter: Length::from_mil(20.0),
            hole: Length::from_mil(10.0),
            rings: Vec::new(),
            fab: Default::default(),
        });
        let mut sel = Sel::default();
        sel.tracks.insert(0);
        let e = edits(&b, &sel, 0.0, 30.0).unwrap();
        for x in &e {
            x.apply(&mut b);
        }
        let t = &b.geometry.tracks;
        assert_eq!(t.len(), 2);
        assert_eq!(mil(t[0].start), [0.0, 30.0]);
        assert_eq!(mil(t[1].start), [0.0, 0.0]);
        assert_eq!(mil(t[1].end), [0.0, 30.0]);
    }

    #[test]
    fn a_dragged_via_takes_its_tracks() {
        let mut b = Board::default();
        b.geometry.tracks = vec![
            tr([0.0, 0.0], [100.0, 0.0]),
            Track {
                layer: LayerRef::Copper(3),
                ..tr([100.0, 0.0], [100.0, 200.0])
            },
            tr([0.0, 50.0], [100.0, 50.0]),
        ];
        let at = b.geometry.tracks[0].end;
        b.geometry.vias.push(crate::Via {
            net: Some(0),
            from_layer: 0,
            to_layer: 1,
            at,
            diameter: Length::from_mil(20.0),
            hole: Length::from_mil(10.0),
            rings: Vec::new(),
            fab: Default::default(),
        });
        let mut sel = Sel::default();
        sel.vias.insert(0);
        for e in vias(&b, &sel, 10.0, 20.0).unwrap() {
            e.apply(&mut b);
        }
        let g = &b.geometry;
        assert_eq!(g.vias[0].at, g.tracks[0].end);
        assert_eq!(g.vias[0].at.y, Length::from_mil(20.0));
        // Not on its layers, and not at its place: they stay.
        assert_eq!(g.tracks[1].start, at);
        assert_eq!(g.tracks[2].end.y, Length::from_mil(50.0));
        sel.tracks.insert(0);
        assert!(vias(&b, &sel, 10.0, 0.0).is_none());
    }

    /// A free pad is dragged with its tracks, turned, copied and deleted.
    #[test]
    fn a_free_pad_is_edited_as_a_via_is() {
        use crate::edit::apply_all;
        use crate::select;
        let mut b = Board::default();
        b.geometry.tracks = vec![tr([0.0, 0.0], [100.0, 0.0])];
        b.geometry.pads.push(crate::Pad {
            layer: LayerRef::Copper(0),
            net: Some(0),
            component: None,
            name: "1".into(),
            at: Point::mil(100.0, 0.0),
            size_x: Length::from_mil(60.0),
            size_y: Length::from_mil(20.0),
            hole: Length(0),
            shape: crate::PadShape::Rect,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        });
        let sel = Sel::in_box(&b, [60.0, -20.0, 140.0, 20.0], false);
        assert_eq!((sel.pads.len(), sel.len()), (1, 1));
        let e = vias(&b, &sel, 0.0, 50.0).unwrap();
        apply_all(&mut b, &e);
        assert_eq!(mil(b.geometry.tracks[0].end), [100.0, 50.0]);
        assert_eq!(mil(b.geometry.pads[0].at), [100.0, 50.0]);
        let e = select::rotate(&b, &sel, 90.0, None);
        apply_all(&mut b, &e);
        assert_eq!(b.geometry.pads[0].rotation_deg, 90.0);
        let p = select::paste(&b, &select::copy(&b, &sel), [300.0, 300.0], true);
        apply_all(&mut b, &p.edits);
        assert_eq!(b.geometry.pads.len(), 2);
        assert_eq!(mil(b.geometry.pads[1].at), [300.0, 300.0]);
        let e = select::delete(&b, &p.sel);
        let back: Vec<Edit> = e.iter().rev().map(Edit::inverse).collect();
        apply_all(&mut b, &e);
        assert_eq!(b.geometry.pads.len(), 1);
        apply_all(&mut b, &back);
        assert_eq!(b.geometry.pads.len(), 2);
    }
}
