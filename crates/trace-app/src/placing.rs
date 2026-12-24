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
    /// Arrow keys while moving (Altium): an offset (mil) from the cursor.
    pub kick: P,
    /// Each pin with a partner on another part: where it is on the part,
    /// and the pins of its net elsewhere. Planes (`PLANE_PINS`) are left
    /// out: their pins meet the pour wherever the part goes.
    mates: Vec<(P, Vec<P>)>,
    /// The connections' length where the part was picked up.
    was: f64,
    /// The parts to line up with, and the guides it is on now.
    field: crate::guides::Field,
    pub guides: Vec<crate::guides::Guide>,
}

/// A poured net with more pins than this is taken as a plane.
const PLANE_PINS: usize = 60;

/// What the part's connections make of the place it is at.
#[derive(Clone, Copy, Debug)]
pub struct Pull {
    /// Length of the connections, pin to nearest pin, now and at the start.
    pub now: f64,
    pub was: f64,
    /// Where the part's origin would make them shortest, turned as it is.
    pub best: P,
    pub best_len: f64,
    /// Quarter turns that shorten them most here, and the length then.
    pub turn: Option<(u8, f64)>,
}

/// The mate nearest to `p`, and how far it is.
fn nearest(p: P, mates: &[P]) -> (P, f64) {
    (mates.iter().map(|m| (*m, (m[0] - p[0]).hypot(m[1] - p[1]))))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((p, 0.0))
}

fn reach(at: &Placement, mates: &[(P, Vec<P>)]) -> f64 {
    (mates.iter())
        .map(|(p, m)| nearest(at.to_board(*p), m).1)
        .sum()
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
                    // Anywhere on the pad: many tracks end off its middle.
                    let (sin, cos) = p.rotation_deg.to_radians().sin_cos();
                    let d = [e[0] - c[0], e[1] - c[1]];
                    let u = (d[0] * cos + d[1] * sin).abs();
                    let v = (d[1] * cos - d[0] * sin).abs();
                    let half = |s: Length| (s.mil() / 2.0).max(0.5);
                    p.net == t.net && on_layer(p, l) && u < half(p.size_x) && v < half(p.size_y)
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
        let poured: std::collections::HashSet<u32> = (g.polygons.iter())
            .filter_map(|q| q.net)
            .filter(|&n| g.pads.iter().filter(|p| p.net == Some(n)).count() > PLANE_PINS)
            .collect();
        let mut others: HashMap<u32, Vec<P>> = HashMap::new();
        for p in g.pads.iter().filter(|p| p.component != me) {
            if let Some(n) = p.net.filter(|n| !poured.contains(n)) {
                others.entry(n).or_default().push(xy(p.at));
            }
        }
        let mates: Vec<(P, Vec<P>)> = (pads.iter())
            .filter_map(|&i| {
                let m = others.get(&g.pads[i].net?)?;
                Some((from.to_local(xy(g.pads[i].at)), m.clone()))
            })
            .collect();
        let was = reach(&from, &mates);
        let field = crate::guides::Field::new(board, index, &from);
        Some(Moving {
            index,
            field,
            guides: Vec::new(),
            mates,
            was,
            from,
            to: from,
            grab: from.to_local(cursor),
            ends,
            targets,
            floating: false,
            stretch: false,
            room: trace_core::drc::part_room(board, index),
            pad_gap,
            kick: [0.0, 0.0],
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
        self.to.x = Length::from_mil(cursor[0] + self.kick[0] - d[0]);
        self.to.y = Length::from_mil(cursor[1] + self.kick[1] - d[1]);
    }

    /// Puts the part's origin on the snap grid (`step` mil; 0 leaves it).
    pub fn snap_to(&mut self, step: f64) {
        if step > 0.0 {
            let [x, y] = on_grid([self.to.x.mil(), self.to.y.mil()], step);
            self.to.x = Length::from_mil(x);
            self.to.y = Length::from_mil(y);
        }
    }

    /// Each connected pin, with the part at `to`, and its nearest partner.
    fn pins(&self, to: &Placement) -> Vec<(P, P)> {
        (self.mates.iter())
            .map(|(p, m)| {
                let q = to.to_board(*p);
                (q, nearest(q, m).0)
            })
            .collect()
    }

    /// Puts the part on the snap grid, or, along an axis where another part
    /// or a pin is within `tol` mil, in line with that.
    pub fn line_up(&mut self, step: f64, tol: f64) {
        self.guides.clear();
        let me = |to: &Placement| {
            crate::guides::hull(self.field.corners.iter().map(|c| to.to_board(*c)))
        };
        // Moved by the arrow keys: it stays where they put it.
        let Some(area) = me(&self.to).filter(|_| self.kick == [0.0, 0.0]) else {
            return self.snap_to(step);
        };
        let d = (self.field).snap(area, self.to.side, &self.pins(&self.to), tol);
        let raw = self.to;
        self.snap_to(step);
        if let Some(d) = d[0] {
            self.to.x = Length::from_mil(raw.x.mil() + d);
        }
        if let Some(d) = d[1] {
            self.to.y = Length::from_mil(raw.y.mil() + d);
        }
        if d != [None, None] {
            let to = self.to;
            let there = self.field.corners.iter().map(|c| to.to_board(*c));
            if let Some(area) = crate::guides::hull(there) {
                self.guides = self.field.lines(area, to.side, &self.pins(&to));
            }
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

    /// How the place it is at suits its connections; None when it has
    /// none that count.
    pub fn pull(&self) -> Option<Pull> {
        if self.mates.is_empty() {
            return None;
        }
        let now = reach(&self.to, &self.mates);
        // The least total distance (Weiszfeld), with each pin's nearest
        // partner chosen again as the part goes.
        let mut at = self.to;
        let (mut best, mut best_len) = ([at.x.mil(), at.y.mil()], now);
        for _ in 0..25 {
            let (mut sx, mut sy, mut sw) = (0.0, 0.0, 0.0);
            for (p, m) in &self.mates {
                let q = at.to_board(*p);
                let (t, d) = nearest(q, m);
                let w = 1.0 / d.max(1.0);
                sx += w * (t[0] - q[0]);
                sy += w * (t[1] - q[1]);
                sw += w;
            }
            let (dx, dy) = (sx / sw, sy / sw);
            at.x = Length::from_mil(at.x.mil() + dx);
            at.y = Length::from_mil(at.y.mil() + dy);
            let l = reach(&at, &self.mates);
            if l < best_len {
                (best, best_len) = ([at.x.mil(), at.y.mil()], l);
            }
            if dx.hypot(dy) < 0.5 {
                break;
            }
        }
        // Turned about the point held, as Space turns it.
        let held = self.to.to_board(self.grab);
        let turn = (1..4u8)
            .map(|k| {
                let mut t = self.to;
                t.rotation_deg = (t.rotation_deg + 90.0 * k as f64).rem_euclid(360.0);
                let h = t.to_board(self.grab);
                t.x = Length::from_mil(t.x.mil() + held[0] - h[0]);
                t.y = Length::from_mil(t.y.mil() + held[1] - h[1]);
                (k, reach(&t, &self.mates))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|t| t.1 < 0.95 * now);
        Some(Pull {
            now,
            was: self.was,
            best,
            best_len,
            turn,
        })
    }

    pub fn moved(&self) -> bool {
        self.to != self.from
    }

    pub fn carry(&self) -> trace_core::select::Carry {
        let at = |p: &Placement| [p.x.mil(), p.y.mil()];
        let (a, b) = (at(&self.from), at(&self.to));
        trace_core::select::Carry {
            about: a,
            deg: (self.to.rotation_deg - self.from.rotation_deg).rem_euclid(360.0),
            by: [b[0] - a[0], b[1] - a[1]],
        }
    }

    pub fn transform(&self, board: &Board) -> Move {
        Move::new(board, self.from, self.to)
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
            // As far off the pad's middle as it was.
            let at = m.point(if start { t.start } else { t.end });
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
            locked: false,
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
        assert!(m.dragged(&b).0.is_empty());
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
        // A track that ends on the pad but off its middle comes along too,
        // and stays as far off; one that ends beside the pad does not.
        b.geometry.tracks[0].start = pt(13.0, 2.0);
        let mut m = Moving::start(&b, 0, [0.0, 0.0]).unwrap();
        assert_eq!(m.ends, vec![(0, true, 0)]);
        m.follow([0.0, 50.0]);
        m.stretch = true;
        let (moved, bends) = m.dragged(&b);
        let on_pad = (moved.iter().map(|t| &t.1).chain(&bends)).any(|t| t.start == pt(13.0, 52.0));
        assert!(on_pad, "{moved:?} {bends:?}");
        b.geometry.tracks[0].start = pt(17.0, 0.0);
        assert!(Moving::start(&b, 0, [0.0, 0.0]).unwrap().ends.is_empty());
        b.geometry.tracks[0].start = pt(10.0, 0.0);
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

    #[test]
    fn the_pull_points_to_the_shortest_place_and_turn() {
        let at = Placement {
            x: Length::from_mil(0.0),
            y: Length::from_mil(0.0),
            rotation_deg: 0.0,
            side: Side::Top,
        };
        // Two pins 100 mil apart whose partners lie half a turn round,
        // 500 mil to the right.
        let mates = vec![
            ([-50.0, 0.0], vec![[550.0, 0.0]]),
            ([50.0, 0.0], vec![[450.0, 0.0], [9000.0, 0.0]]),
        ];
        let m = Moving {
            index: 0,
            from: at,
            to: at,
            grab: [0.0, 0.0],
            ends: Vec::new(),
            targets: HashMap::new(),
            floating: false,
            stretch: false,
            room: None,
            pad_gap: HashMap::new(),
            field: Default::default(),
            guides: Vec::new(),
            kick: [0.0, 0.0],
            was: reach(&at, &mates),
            mates,
        };
        let p = m.pull().unwrap();
        assert_eq!(p.now, 1000.0);
        assert!(p.best_len <= 200.1, "{p:?}");
        assert!(p.best[0] > 390.0 && p.best[0] < 610.0, "{p:?}");
        // At the start a half turn changes nothing; over the partners it
        // brings both to nothing.
        assert_eq!(p.turn, None);
        let mut over = m;
        over.to.x = Length::from_mil(500.0);
        assert_eq!(over.pull().unwrap().turn.unwrap().0, 2);
    }
}
