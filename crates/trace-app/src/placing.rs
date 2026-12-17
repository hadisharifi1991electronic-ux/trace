//! Moving a part with the mouse, as in Altium: press on it and drag;
//! Space turns it 90°, L flips it to the other side, Escape puts it back.
//! Tracks that end on its pads stay where they are, as Altium's Move
//! leaves them, and a thin ratsnest line joins each pad to where its
//! connection now ends; with Ctrl held the tracks follow instead
//! (Altium's Drag): each keeps its direction from its far end and turns
//! 45° or 90° onto the pad.

use std::collections::HashMap;
use trace_core::edit::Edit;
use trace_core::place::{Move, Placement};
use trace_core::{Board, LayerRef, Length, Point, Side, Track};

type P = [f64; 2];

fn xy(p: Point) -> P {
    [p.x.mil(), p.y.mil()]
}

pub struct Moving {
    pub index: usize,
    pub from: Placement,
    pub to: Placement,
    /// The point of the part under the cursor, in the part's own frame:
    /// it stays under the cursor as the part turns and flips.
    grab: P,
    /// Board tracks with an end on one of the part's pads: track, whether
    /// it is the start, and the pad.
    pub ends: Vec<(usize, bool, usize)>,
    /// Copper of each of the part's nets outside it, for the ratsnest.
    targets: HashMap<u32, Vec<P>>,
    /// A part just placed from a library: it follows the cursor without a
    /// button held, a click drops it and Escape takes it away again.
    pub floating: bool,
    /// Stretch the tracks on its pads to follow (Ctrl held), else leave
    /// them and show the connections as ratsnest.
    pub stretch: bool,
    /// What the part must keep from other parts (ComponentClearance), and
    /// each of its pads' copper clearance, for the halo drawn while it
    /// moves.
    pub room: Option<trace_core::drc::PartRoom>,
    pub pad_gap: HashMap<usize, f64>,
}

/// Where a track from `far` that ran to `was` turns to reach `to`: along
/// its old direction from `far`, then 45° or 90° off it onto `to` (the
/// shortest such path). None when the old direction is not a multiple of
/// 45° or no such path goes forward on both legs.
pub fn knee(far: P, was: P, to: P) -> Option<P> {
    let (dx, dy) = (was[0] - far[0], was[1] - far[1]);
    let len = dx.hypot(dy);
    if len < 1e-6 {
        return None;
    }
    let ang = dy.atan2(dx).to_degrees();
    if ((ang / 45.0).round() * 45.0 - ang).abs() > 0.5 {
        return None;
    }
    let d = [dx / len, dy / len];
    let v = [to[0] - far[0], to[1] - far[1]];
    let cross = |a: P, b: P| a[0] * b[1] - a[1] * b[0];
    let mut best: Option<(f64, P)> = None;
    for turn in [45.0f64, -45.0, 90.0, -90.0] {
        let (c, s) = (turn.to_radians().cos(), turn.to_radians().sin());
        let e = [d[0] * c - d[1] * s, d[0] * s + d[1] * c];
        let det = cross(d, e);
        let a = cross(v, e) / det;
        let b = cross(d, v) / det;
        if a < -1e-6 || b < -1e-6 {
            continue;
        }
        if best.is_none_or(|(l, _)| a + b < l) {
            best = Some((a + b, [far[0] + a * d[0], far[1] + a * d[1]]));
        }
    }
    best.map(|(_, k)| k)
}

/// The nearest point of a `step` mil grid (the board origin on it).
pub fn on_grid(p: P, step: f64) -> P {
    if step <= 0.0 {
        return p;
    }
    [(p[0] / step).round() * step, (p[1] / step).round() * step]
}

/// Whether pad `p` has copper on copper layer `l`.
fn on_layer(p: &trace_core::Pad, l: u8) -> bool {
    match p.layer {
        LayerRef::AllCopper => p.stack.is_empty() || p.stack.iter().any(|s| s.layer == l),
        LayerRef::Copper(i) => i == l,
        _ => false,
    }
}

impl Moving {
    pub fn start(board: &Board, index: usize, cursor: P) -> Option<Moving> {
        let from = Placement::of(board, index)?;
        let me = Some(index as u32);
        let g = &board.geometry;
        let pads: Vec<usize> = (0..g.pads.len())
            .filter(|&i| g.pads[i].component == me)
            .collect();
        let mut ends = Vec::new();
        for (ti, t) in g.tracks.iter().enumerate() {
            let LayerRef::Copper(l) = t.layer else {
                continue;
            };
            if t.component.is_some() {
                continue;
            }
            for (start, e) in [(true, t.start), (false, t.end)] {
                let e = xy(e);
                if let Some(&pi) = pads.iter().find(|&&pi| {
                    let p = &g.pads[pi];
                    let c = xy(p.at);
                    p.net == t.net && on_layer(p, l) && (c[0] - e[0]).hypot(c[1] - e[1]) < 0.5
                }) {
                    ends.push((ti, start, pi));
                }
            }
        }
        let nets: Vec<u32> = pads.iter().filter_map(|&i| g.pads[i].net).collect();
        let mut targets: HashMap<u32, Vec<P>> = HashMap::new();
        let mut add = |net: Option<u32>, p: P| {
            if let Some(n) = net.filter(|n| nets.contains(n)) {
                targets.entry(n).or_default().push(p);
            }
        };
        for p in g.pads.iter().filter(|p| p.component != me) {
            add(p.net, xy(p.at));
        }
        for v in &g.vias {
            add(v.net, xy(v.at));
        }
        // Poured copper: points along its edge, so the line meets the
        // pour where it is nearest, as Altium draws it.
        for poly in g.polygons.iter().filter(|q| q.component != me) {
            let o = &poly.outline;
            for (i, a) in o.iter().enumerate() {
                let b = o[(i + 1) % o.len()];
                let (pa, pb) = (xy(*a), xy(b));
                let n = ((pb[0] - pa[0]).hypot(pb[1] - pa[1]) / 10.0)
                    .ceil()
                    .clamp(1.0, 50.0) as usize;
                for k in 0..n {
                    let f = k as f64 / n as f64;
                    add(
                        poly.net,
                        [pa[0] + (pb[0] - pa[0]) * f, pa[1] + (pb[1] - pa[1]) * f],
                    );
                }
            }
        }
        for (ti, t) in g.tracks.iter().enumerate() {
            if !ends.iter().any(|e| e.0 == ti) {
                add(t.net, xy(t.start));
                add(t.net, xy(t.end));
            }
        }
        // Each pad's clearance: its net's Clearance rule, else the board's.
        let resolver = trace_core::rules::Resolver::new(board);
        let fallback = trace_core::route::board_clearance(board);
        let pad_gap = pads
            .iter()
            .map(|&i| {
                let c = g.pads[i]
                    .net
                    .and_then(|n| resolver.clearance(n))
                    .map_or(fallback, |c| c.0);
                (i, c)
            })
            .collect();
        Some(Moving {
            index,
            from,
            to: from,
            grab: from.to_local(cursor),
            ends,
            targets,
            floating: false,
            stretch: false,
            room: trace_core::drc::part_room(board, index),
            pad_gap,
        })
    }

    /// Keeps the grabbed point under the cursor.
    pub fn follow(&mut self, cursor: P) {
        let frame = Placement {
            x: Length(0),
            y: Length(0),
            ..self.to
        };
        let d = frame.to_board(self.grab);
        self.to.x = Length::from_mil(cursor[0] - d[0]);
        self.to.y = Length::from_mil(cursor[1] - d[1]);
    }

    /// Puts the part's origin on the snap grid (`step` mil; 0 leaves it).
    pub fn snap_to(&mut self, step: f64) {
        if step > 0.0 {
            let [x, y] = on_grid([self.to.x.mil(), self.to.y.mil()], step);
            self.to.x = Length::from_mil(x);
            self.to.y = Length::from_mil(y);
        }
    }

    /// Turns the part 90° counter-clockwise about the cursor.
    pub fn rotate(&mut self, cursor: P) {
        self.to.rotation_deg = (self.to.rotation_deg + 90.0).rem_euclid(360.0);
        self.follow(cursor);
    }

    /// Flips the part to the other side of the board, about the cursor,
    /// mirrored left to right (a flip top to bottom and a half turn).
    pub fn flip(&mut self, cursor: P) {
        self.to.side = match self.to.side {
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
        };
        self.to.rotation_deg = (self.to.rotation_deg + 180.0).rem_euclid(360.0);
        self.follow(cursor);
    }

    pub fn moved(&self) -> bool {
        self.to != self.from
    }

    pub fn transform(&self, board: &Board) -> Move {
        Move::new(board, self.from, self.to)
    }

    /// The tracks that stretch to stay on the part's pads, as they would
    /// be: index and new track. A pad that changes layer (a surface pad
    /// flipped to the other side) leaves its track where it is.
    pub fn stretched(&self, board: &Board) -> Vec<(usize, Track)> {
        self.dragged(board).0
    }

    /// The tracks on the part's pads as they follow it: each changed track
    /// (index, new track) and the new tracks for the bends. A track with
    /// one end on the part keeps its direction from its far end and turns
    /// 45° or 90° onto the pad (Altium's Drag), so no long diagonal; one
    /// whose direction is not a multiple of 45°, or that would have to
    /// double back, stretches straight.
    pub fn dragged(&self, board: &Board) -> (Vec<(usize, Track)>, Vec<Track>) {
        if !self.stretch {
            return (Vec::new(), Vec::new());
        }
        let m = self.transform(board);
        let g = &board.geometry;
        let mut out: Vec<(usize, Track)> = Vec::new();
        for &(ti, start, pi) in &self.ends {
            let (t, p) = (&g.tracks[ti], &g.pads[pi]);
            let LayerRef::Copper(l) = t.layer else {
                continue;
            };
            let mut moved = p.clone();
            moved.layer = m.layer(&p.layer);
            for s in &mut moved.stack {
                s.layer = m.copper(s.layer);
            }
            if !on_layer(&moved, l) {
                continue;
            }
            let at = m.point(p.at);
            // Both ends of one track can sit on the part.
            let i = match out.iter().position(|(i, _)| *i == ti) {
                Some(i) => i,
                None => {
                    out.push((ti, t.clone()));
                    out.len() - 1
                }
            };
            if start {
                out[i].1.start = at;
            } else {
                out[i].1.end = at;
            }
        }
        // Tracks with one end on the part: a bend instead of a diagonal.
        let mut bends = Vec::new();
        for (ti, new) in out.iter_mut() {
            let ends: Vec<bool> = self
                .ends
                .iter()
                .filter(|e| e.0 == *ti)
                .map(|e| e.1)
                .collect();
            let [start] = ends[..] else { continue };
            let old = &g.tracks[*ti];
            let (far, was, to) = if start {
                (xy(old.end), xy(old.start), xy(new.start))
            } else {
                (xy(old.start), xy(old.end), xy(new.end))
            };
            let Some(k) = knee(far, was, to) else {
                continue;
            };
            let kp = Point::mil(k[0], k[1]);
            // No bend needed: already straight on, or the knee at the far
            // end (the straight line is itself at 45° or 90°).
            if (k[0] - to[0]).hypot(k[1] - to[1]) < 0.01
                || (k[0] - far[0]).hypot(k[1] - far[1]) < 0.01
            {
                continue;
            }
            let mut b = new.clone();
            if start {
                new.start = kp;
                b.end = kp;
            } else {
                new.end = kp;
                b.start = kp;
            }
            bends.push(b);
        }
        (out, bends)
    }

    /// From each of the part's pads that no track reaches, a line to the
    /// nearest copper of its net, where the pad will be.
    pub fn ratsnest(&self, board: &Board) -> Vec<(P, P)> {
        let m = self.transform(board);
        let g = &board.geometry;
        let me = Some(self.index as u32);
        let mut out = Vec::new();
        for (pi, p) in g.pads.iter().enumerate() {
            if p.component != me {
                continue;
            }
            // A pad whose tracks stay behind: a line to where they end.
            if let Some(&(ti, start, _)) = self.ends.iter().find(|e| e.2 == pi) {
                if !self.stretch {
                    let t = &g.tracks[ti];
                    let end = if start { t.start } else { t.end };
                    out.push((m.xy(xy(p.at)), xy(end)));
                }
                continue;
            }
            let Some(list) = p.net.and_then(|n| self.targets.get(&n)) else {
                continue;
            };
            let at = m.xy(xy(p.at));
            let near = list.iter().min_by(|a, b| {
                let da = (a[0] - at[0]).hypot(a[1] - at[1]);
                let db = (b[0] - at[0]).hypot(b[1] - at[1]);
                da.total_cmp(&db)
            });
            if let Some(&q) = near {
                out.push((at, q));
            }
        }
        out
    }

    /// The edits that place the part where it is now, with the tracks
    /// that follow it.
    pub fn edits(&self, board: &Board) -> Vec<Edit> {
        let mut out = vec![Edit::PlaceComponent {
            index: self.index,
            from: self.from,
            to: self.to,
        }];
        let (changed, bends) = self.dragged(board);
        for (i, t) in changed {
            out.push(Edit::RemoveTrack {
                index: i,
                track: board.geometry.tracks[i].clone(),
            });
            out.push(Edit::InsertTrack { index: i, track: t });
        }
        let n = board.geometry.tracks.len();
        for (k, t) in bends.into_iter().enumerate() {
            out.push(Edit::InsertTrack {
                index: n + k,
                track: t,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_core::*;

    fn pt(x: f64, y: f64) -> Point {
        Point {
            x: Length::from_mil(x),
            y: Length::from_mil(y),
        }
    }

    #[test]
    fn a_track_on_a_moved_pad_stretches_and_undo_puts_it_back() {
        let mut b = Board::default();
        b.stackup.layers.push(StackLayer {
            name: "Top".into(),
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
        b.components.push(Component {
            designator: "R1".into(),
            footprint: String::new(),
            library_ref: None,
            x: Length::from_mil(0.0),
            y: Length::from_mil(0.0),
            rotation_deg: 0.0,
            side: Side::Top,
            sheet: None,
            params: Default::default(),
        });
        b.geometry.pads.push(Pad {
            layer: LayerRef::Copper(0),
            net: Some(0),
            component: Some(0),
            name: "1".into(),
            at: pt(10.0, 0.0),
            size_x: Length::from_mil(10.0),
            size_y: Length::from_mil(10.0),
            hole: Length(0),
            shape: PadShape::Rect,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        });
        b.geometry.tracks.push(Track {
            layer: LayerRef::Copper(0),
            net: Some(0),
            start: pt(10.0, 0.0),
            end: pt(200.0, 0.0),
            width: Length::from_mil(6.0),
            component: None,
            text: false,
        });
        let mut m = Moving::start(&b, 0, [0.0, 0.0]).unwrap();
        assert_eq!(m.ends, vec![(0, true, 0)]);
        m.follow([50.0, 20.0]);
        // Without Ctrl the track stays, and a line shows the connection.
        assert!(m.stretched(&b).is_empty());
        assert_eq!(m.ratsnest(&b), vec![([60.0, 20.0], [10.0, 0.0])]);
        m.stretch = true;
        let mut h = trace_core::edit::History::default();
        let edits = m.edits(&b);
        h.apply(&mut b, "Moved R1", edits);
        // The track keeps running along x from its far end, then turns 45°
        // onto the pad: no long diagonal.
        let t = &b.geometry.tracks[0];
        assert_eq!((t.start, t.end), (pt(80.0, 0.0), pt(200.0, 0.0)));
        let k = &b.geometry.tracks[1];
        assert_eq!((k.start, k.end), (pt(60.0, 20.0), pt(80.0, 0.0)));
        assert_eq!(b.geometry.pads[0].at, pt(60.0, 20.0));
        h.undo(&mut b);
        assert_eq!(b.geometry.tracks.len(), 1);
        assert_eq!(b.geometry.tracks[0].start, pt(10.0, 0.0));
        assert_eq!(b.geometry.pads[0].at, pt(10.0, 0.0));
        // On a 5 mil snap grid the part's origin lands on the grid.
        let mut m = Moving::start(&b, 0, [0.0, 0.0]).unwrap();
        m.follow([52.6, 18.1]);
        m.snap_to(5.0);
        assert_eq!((m.to.x.mil(), m.to.y.mil()), (55.0, 20.0));
        m.snap_to(0.0);
        assert_eq!((m.to.x.mil(), m.to.y.mil()), (55.0, 20.0));
        assert_eq!(on_grid([-7.4, 2.4], 5.0), [-5.0, 0.0]);
        // Bends: straight on, 45° off, 90° off, and doubling back (none).
        let r = |k: Option<P>| k.map(|k| [(k[0] * 1e6).round() / 1e6, (k[1] * 1e6).round() / 1e6]);
        assert_eq!(
            r(knee([0.0, 0.0], [10.0, 0.0], [50.0, 0.0])),
            Some([50.0, 0.0])
        );
        assert_eq!(
            r(knee([0.0, 0.0], [10.0, 0.0], [50.0, 10.0])),
            Some([40.0, 0.0])
        );
        assert_eq!(
            r(knee([0.0, 0.0], [10.0, 0.0], [5.0, 30.0])),
            Some([5.0, 0.0])
        );
        assert_eq!(knee([0.0, 0.0], [10.0, 0.0], [-20.0, 0.0]), None);
        assert_eq!(knee([0.0, 0.0], [10.0, 3.0], [50.0, 10.0]), None);
        assert_eq!(on_grid([-7.4, 2.4], 0.0), [-7.4, 2.4]);
    }
}
