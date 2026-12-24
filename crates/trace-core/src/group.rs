//! Copper that goes along with a group of parts (or a selection with parts
//! in it) as it moves and turns. Free copper that joins only the group's
//! own pads, such as its inner tracks and its fanout, goes as it is. A
//! track that runs on to something else keeps that end and stretches to
//! the pad, with a bend rather than a long diagonal.

use crate::edit::Edit;
use crate::select::{self, Carry, Sel};
use crate::{Board, LayerRef, Length, Pad, Point, Track};
use std::collections::{BTreeMap, HashMap, HashSet};

type P = [f64; 2];

fn xy(p: Point) -> P {
    [p.x.mil(), p.y.mil()]
}

fn far(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Ends closer than this (mil) are joined.
const JOIN: f64 = 0.1;
/// Copper that reaches further out of the group than this (mil), or than a
/// quarter of its size, is not the group's own.
const REACH: f64 = 100.0;
/// A poured net with more pins than this is taken as a plane.
pub const PLANE_PINS: usize = 60;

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

/// The track with one end now at `to`, and the new track of its bend if it
/// needs one.
pub fn stretch(old: &Track, start: bool, to: Point) -> (Track, Option<Track>) {
    let mut new = old.clone();
    *(if start { &mut new.start } else { &mut new.end }) = to;
    let (fixed, was) = if start {
        (xy(old.end), xy(old.start))
    } else {
        (xy(old.start), xy(old.end))
    };
    let to = xy(to);
    // No bend needed: already straight on, or the knee at the far end (the
    // straight line is itself at 45° or 90°).
    let k = knee(fixed, was, to).filter(|k| far(*k, to) >= 0.01 && far(*k, fixed) >= 0.01);
    let Some(k) = k.map(|k| Point::mil(k[0], k[1])) else {
        return (new, None);
    };
    let mut b = new.clone();
    if start {
        (new.start, b.end) = (k, k);
    } else {
        (new.end, b.start) = (k, k);
    }
    (new, Some(b))
}

/// Whether pad `p` has copper on copper layer `l`.
pub fn on_layer(p: &Pad, l: u8) -> bool {
    match p.layer {
        LayerRef::AllCopper => p.stack.is_empty() || p.stack.iter().any(|s| s.layer == l),
        LayerRef::Copper(i) => i == l,
        _ => false,
    }
}

/// Whether `e` is on the pad: many tracks end off its middle.
pub fn on_pad(p: &Pad, e: P) -> bool {
    let c = xy(p.at);
    let (sin, cos) = p.rotation_deg.to_radians().sin_cos();
    let d = [e[0] - c[0], e[1] - c[1]];
    let u = (d[0] * cos + d[1] * sin).abs();
    let v = (d[1] * cos - d[0] * sin).abs();
    let half = |s: Length| (s.mil() / 2.0).max(0.5);
    u < half(p.size_x) && v < half(p.size_y)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Id {
    Track(usize),
    Arc(usize),
    Via(usize),
}

/// A piece of free copper.
struct Item {
    id: Id,
    net: Option<u32>,
    layers: (u8, u8),
    /// Its ends, or a via's middle.
    ends: Vec<P>,
    /// Half its width, or a via's radius.
    half: f64,
    /// The circle an arc is on.
    round: Option<(P, f64)>,
}

impl Item {
    fn has(&self, p: P) -> bool {
        if self.ends.iter().any(|e| far(*e, p) < JOIN) {
            return true;
        }
        if let Some((c, r)) = self.round {
            return (far(c, p) - r).abs() < self.half;
        }
        let d = match self.ends[..] {
            [a, b] => crate::route::point_seg(p, a, b),
            _ => far(self.ends[0], p),
        };
        d < self.half
    }

    fn meets(&self, o: &Item) -> bool {
        self.net == o.net && self.layers.0 <= o.layers.1 && o.layers.0 <= self.layers.1
    }

    fn on(&self, p: &Pad) -> bool {
        p.net == self.net && (self.layers.0..=self.layers.1).any(|l| on_layer(p, l))
    }
}

fn copper(board: &Board) -> Vec<Item> {
    let g = &board.geometry;
    let mut out = Vec::new();
    for (i, t) in g.tracks.iter().enumerate() {
        if let (LayerRef::Copper(l), None, false) = (&t.layer, t.component, t.text) {
            out.push(Item {
                id: Id::Track(i),
                net: t.net,
                layers: (*l, *l),
                ends: vec![xy(t.start), xy(t.end)],
                half: t.width.mil() / 2.0,
                round: None,
            });
        }
    }
    for (i, a) in g.arcs.iter().enumerate() {
        if let (LayerRef::Copper(l), None) = (&a.layer, a.component) {
            let (c, r) = (xy(a.center), a.radius.mil());
            let at = |d: f64| {
                let (s, k) = d.to_radians().sin_cos();
                [c[0] + r * k, c[1] + r * s]
            };
            out.push(Item {
                id: Id::Arc(i),
                net: a.net,
                layers: (*l, *l),
                ends: vec![at(a.start_deg), at(a.end_deg)],
                half: a.width.mil() / 2.0,
                round: Some((c, r)),
            });
        }
    }
    for (i, v) in g.vias.iter().enumerate() {
        out.push(Item {
            id: Id::Via(i),
            net: v.net,
            layers: (v.from_layer, v.to_layer),
            ends: vec![xy(v.at)],
            half: v.diameter.mil() / 2.0,
            round: None,
        });
    }
    out
}

/// A pad of the group.
#[derive(Clone, Debug)]
struct Pin {
    at: P,
    /// The first end on it of copper that was not picked.
    end: Option<P>,
    /// Whether tracks that follow keep it joined.
    follows: bool,
    /// Whether copper that was picked too does.
    kept: bool,
}

/// A group of parts on its way, and the copper on it.
#[derive(Clone, Debug, Default)]
pub struct Group {
    /// What was picked, less its locked parts.
    pub sel: Sel,
    /// The same with the copper that is the group's own.
    pub all: Sel,
    /// Tracks that run on to something else: track, and whether it is the
    /// start that is on the group.
    pub ends: Vec<(usize, bool)>,
    /// Each net's pads in the group.
    pads: BTreeMap<u32, Vec<Pin>>,
    /// Each such net's copper elsewhere.
    others: HashMap<u32, Vec<P>>,
}

impl Group {
    pub fn new(board: &Board, sel: &Sel) -> Group {
        let g = &board.geometry;
        let sel = select::unlocked(board, sel);
        let mine = |i: usize| {
            let c = g.pads[i].component.map(|c| c as usize);
            sel.pads.contains(&i) || c.is_some_and(|c| sel.parts.contains(&c))
        };
        let taken = |id: Id| match id {
            Id::Track(i) => sel.tracks.contains(&i),
            Id::Arc(i) => sel.arcs.contains(&i),
            Id::Via(i) => sel.vias.contains(&i),
        };
        let (own, rest): (Vec<usize>, Vec<usize>) = (0..g.pads.len()).partition(|&i| mine(i));
        let (mut held, free): (Vec<Item>, Vec<Item>) =
            copper(board).into_iter().partition(|c| taken(c.id));
        let nets: HashSet<u32> = (own.iter().filter_map(|&i| g.pads[i].net))
            .chain(held.iter().filter_map(|c| c.net))
            .collect();
        let mut all = sel.clone();
        let mut take = |id: Id| {
            match id {
                Id::Track(i) => all.tracks.insert(i),
                Id::Arc(i) => all.arcs.insert(i),
                Id::Via(i) => all.vias.insert(i),
            };
        };
        // A via in one of its pads is part of it.
        let mut items = Vec::new();
        for c in free {
            if !c.net.is_some_and(|n| nets.contains(&n)) {
                continue;
            }
            let via = matches!(c.id, Id::Via(_));
            if via
                && own
                    .iter()
                    .any(|&i| c.on(&g.pads[i]) && on_pad(&g.pads[i], c.ends[0]))
            {
                take(c.id);
                held.push(c);
            } else {
                items.push(c);
            }
        }
        let tied: Vec<Vec<bool>> = (items.iter())
            .map(|c| {
                (c.ends.iter())
                    .map(|&e| {
                        own.iter()
                            .any(|&i| c.on(&g.pads[i]) && on_pad(&g.pads[i], e))
                            || held.iter().any(|h| c.meets(h) && h.has(e))
                    })
                    .collect()
            })
            .collect();
        // Pieces joined to each other away from the group.
        let mut of: Vec<usize> = (0..items.len()).collect();
        fn root(of: &mut [usize], mut i: usize) -> usize {
            while of[i] != i {
                of[i] = of[of[i]];
                i = of[i];
            }
            i
        }
        let mut by_net: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        for (i, c) in items.iter().enumerate() {
            by_net.entry(c.net.unwrap_or(0)).or_default().push(i);
        }
        for list in by_net.values() {
            for &i in list {
                for (&e, _) in (items[i].ends.iter().zip(&tied[i])).filter(|t| !t.1) {
                    for &j in list {
                        if i != j && items[i].meets(&items[j]) && items[j].has(e) {
                            let (a, b) = (root(&mut of, i), root(&mut of, j));
                            of[a] = b;
                        }
                    }
                }
            }
        }
        let room = sel.bounds(board).map(|b| {
            let m = REACH.max((b[2] - b[0]).max(b[3] - b[1]) / 4.0);
            [b[0] - m, b[1] - m, b[2] + m, b[3] + m]
        });
        let near = |p: P| {
            room.is_some_and(|b| p[0] >= b[0] && p[0] <= b[2] && p[1] >= b[1] && p[1] <= b[3])
        };
        let mut away = vec![false; items.len()];
        let mut joined = vec![false; items.len()];
        for (i, c) in items.iter().enumerate() {
            let r = root(&mut of, i);
            joined[r] |= tied[i].iter().any(|t| *t);
            away[r] |= c.ends.iter().any(|e| !near(*e))
                || rest.iter().any(|&p| {
                    let p = &g.pads[p];
                    c.on(p)
                        && ((c.ends.iter().zip(&tied[i])).any(|(e, t)| !t && on_pad(p, *e))
                            || c.has(xy(p.at)))
                });
        }
        let mut out = Group::default();
        // Ends on the group that are left behind even when tracks follow.
        let mut loose: Vec<(&Item, P)> = Vec::new();
        let mut whole = vec![false; items.len()];
        for (i, c) in items.iter().enumerate() {
            let r = root(&mut of, i);
            if joined[r] && !away[r] {
                take(c.id);
                whole[i] = true;
                continue;
            }
            for (k, _) in tied[i].iter().enumerate().filter(|t| *t.1) {
                match c.id {
                    Id::Track(t) => out.ends.push((t, k == 0)),
                    _ => loose.push((c, c.ends[k])),
                }
            }
        }
        // For the lines that show the connections. A plane is met wherever
        // the group goes.
        let mut pins: HashMap<u32, usize> = HashMap::new();
        for n in g.pads.iter().filter_map(|p| p.net) {
            *pins.entry(n).or_default() += 1;
        }
        let plane: HashSet<u32> = (g.polygons.iter().filter_map(|q| q.net))
            .filter(|n| pins.get(n).is_some_and(|c| *c > PLANE_PINS))
            .collect();
        for &i in &own {
            let p = &g.pads[i];
            let Some(n) = p.net.filter(|n| !plane.contains(n)) else {
                continue;
            };
            let mut stays = Vec::new();
            for &k in by_net.get(&n).into_iter().flatten() {
                let c = &items[k];
                if c.on(p) {
                    stays.extend(c.ends.iter().filter(|e| on_pad(p, **e)));
                }
            }
            let lost = |e: &P| loose.iter().any(|l| l.0.net == Some(n) && l.1 == *e);
            let follows = stays.iter().any(|e| !lost(e));
            let on = |c: &Item| c.on(p) && c.ends.iter().any(|e| on_pad(p, *e));
            (out.pads.entry(n).or_default()).push(Pin {
                at: xy(p.at),
                end: stays.first().copied(),
                follows,
                kept: held.iter().any(|c| taken(c.id) && on(c)),
            });
        }
        for (&n, list) in &by_net {
            for &i in list.iter().filter(|&&i| !whole[i]) {
                let ends = items[i].ends.iter().zip(&tied[i]);
                (out.others.entry(n).or_default()).extend(ends.filter(|t| !t.1).map(|t| *t.0));
            }
        }
        for p in rest.iter().map(|&i| &g.pads[i]) {
            if let Some(n) = p.net.filter(|n| nets.contains(n)) {
                out.others.entry(n).or_default().push(xy(p.at));
            }
        }
        out.sel = sel;
        out.all = all;
        out
    }

    /// The tracks that stretch: each changed one, and the new ones of
    /// their bends.
    pub fn stretched(&self, board: &Board, c: &Carry) -> (Vec<(usize, Track)>, Vec<Track>) {
        let to = |p: Point| {
            let q = c.xy(xy(p));
            Point::mil(q[0], q[1])
        };
        let (mut out, mut bends) = (Vec::new(), Vec::new());
        for &(i, start) in &self.ends {
            let t = &board.geometry.tracks[i];
            if self.ends.contains(&(i, !start)) {
                if start {
                    let (start, end) = (to(t.start), to(t.end));
                    out.push((
                        i,
                        Track {
                            start,
                            end,
                            ..t.clone()
                        },
                    ));
                }
                continue;
            }
            let (new, bend) = stretch(t, start, to(if start { t.start } else { t.end }));
            out.push((i, new));
            bends.extend(bend);
        }
        (out, bends)
    }

    /// The edits that take the group there, with its tracks or without.
    pub fn edits(&self, board: &Board, c: &Carry, tracks: bool) -> Vec<Edit> {
        if !tracks {
            return select::carry(board, &self.sel, *c);
        }
        let mut out = select::carry(board, &self.all, *c);
        if out.is_empty() {
            return out;
        }
        let g = &board.geometry;
        let (changed, bends) = self.stretched(board, c);
        for (index, track) in changed {
            let old = g.tracks[index].clone();
            out.push(Edit::RemoveTrack { index, track: old });
            out.push(Edit::InsertTrack { index, track });
        }
        for (k, track) in bends.into_iter().enumerate() {
            let index = g.tracks.len() + k;
            out.push(Edit::InsertTrack { index, track });
        }
        out
    }

    /// Lines for the connections that would be open, mil: from each pad to
    /// where its track ends now, or to the nearest copper of its net.
    pub fn lines(&self, c: &Carry, tracks: bool) -> Vec<(P, P)> {
        let mut out = Vec::new();
        for (n, pads) in &self.pads {
            let mut seen: Vec<P> = self.others.get(n).cloned().unwrap_or_default();
            let mut open = Vec::new();
            for p in pads {
                let at = c.xy(p.at);
                if p.kept || tracks && p.follows {
                    seen.push(at);
                } else if let Some(e) = p.end {
                    out.push((at, e));
                    seen.push(at);
                } else {
                    open.push(at);
                }
            }
            if seen.is_empty() {
                seen.extend(open.pop());
            }
            // The nearest one to what is joined, one after the other.
            let nearest = |p: P, seen: &[P]| {
                (seen.iter().map(|q| (far(p, *q), *q)))
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .unwrap_or((f64::MAX, p))
            };
            let mut near: Vec<(P, (f64, P))> =
                open.into_iter().map(|p| (p, nearest(p, &seen))).collect();
            while let Some(k) =
                (0..near.len()).min_by(|&a, &b| near[a].1 .0.total_cmp(&near[b].1 .0))
            {
                let (p, (_, q)) = near.swap_remove(k);
                out.push((p, q));
                for (o, best) in &mut near {
                    let d = far(*o, p);
                    if d < best.0 {
                        *best = (d, p);
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    fn at(x: f64, y: f64) -> Point {
        Point::mil(x, y)
    }

    fn pad(b: &mut Board, part: u32, net: u32, x: f64, y: f64) {
        b.geometry.pads.push(Pad {
            layer: LayerRef::Copper(0),
            net: Some(net),
            component: Some(part),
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
        });
    }

    fn track(b: &mut Board, net: u32, p: [f64; 4]) {
        b.geometry.tracks.push(Track {
            layer: LayerRef::Copper(0),
            net: Some(net),
            start: at(p[0], p[1]),
            end: at(p[2], p[3]),
            width: Length::from_mil(6.0),
            component: None,
            text: false,
        });
    }

    /// R1 and R2 joined by two tracks (net 0), R1 with a stub and a via
    /// (net 1), R2 routed to R3 (net 2).
    fn board() -> Board {
        let mut b = Board::default();
        for (k, x) in [0.0, 200.0, 1000.0].into_iter().enumerate() {
            b.components.push(Component {
                designator: format!("R{}", k + 1),
                footprint: String::new(),
                library_ref: None,
                x: Length::from_mil(x),
                y: Length(0),
                rotation_deg: 0.0,
                side: Side::Top,
                sheet: None,
                params: Default::default(),
                locked: false,
            });
        }
        pad(&mut b, 0, 0, 30.0, 0.0);
        pad(&mut b, 0, 1, -30.0, 0.0);
        pad(&mut b, 1, 0, 170.0, 0.0);
        pad(&mut b, 1, 2, 230.0, 0.0);
        pad(&mut b, 2, 2, 970.0, 0.0);
        track(&mut b, 0, [30.0, 0.0, 100.0, 0.0]);
        track(&mut b, 0, [100.0, 0.0, 170.0, 0.0]);
        track(&mut b, 1, [-30.0, 0.0, -80.0, 0.0]);
        track(&mut b, 2, [230.0, 0.0, 970.0, 0.0]);
        b.geometry.vias.push(Via {
            net: Some(1),
            from_layer: 0,
            to_layer: 1,
            at: at(-80.0, 0.0),
            diameter: Length::from_mil(18.0),
            hole: Length::from_mil(8.0),
            rings: Vec::new(),
            fab: Default::default(),
        });
        b
    }

    #[test]
    fn a_group_takes_its_own_copper_and_stretches_the_rest() {
        let b = board();
        let sel = Sel {
            parts: [0, 1].into(),
            ..Sel::default()
        };
        let g = Group::new(&b, &sel);
        assert_eq!(g.all.tracks, [0, 1, 2].into());
        assert_eq!(g.all.vias, [0].into());
        assert_eq!(g.ends, vec![(3, true)]);
        let c = Carry {
            about: [0.0, 0.0],
            deg: 0.0,
            by: [0.0, 100.0],
        };
        // Along its own direction from R3, then 45° up to the pad.
        let (changed, bends) = g.stretched(&b, &c);
        assert_eq!((changed.len(), bends.len()), (1, 1));
        let t = &changed[0].1;
        assert_eq!((xy(t.end), xy(t.start)), ([970.0, 0.0], [330.0, 0.0]));
        assert_eq!(xy(bends[0].start), [230.0, 100.0]);
        // With its tracks nothing is open; without them, each pad's is.
        assert!(g.lines(&c, true).is_empty());
        assert_eq!(g.lines(&c, false).len(), 4);
        // Nor is one whose track was picked with it.
        let with = Sel {
            tracks: [2].into(),
            ..sel.clone()
        };
        assert_eq!(Group::new(&b, &with).lines(&c, false).len(), 3);
        // Done, and undone.
        let edits = g.edits(&b, &c, true);
        let mut n = b.clone();
        for e in &edits {
            e.apply(&mut n);
        }
        assert_eq!(n.geometry.tracks.len(), 5);
        assert_eq!(xy(n.geometry.tracks[1].end), [170.0, 100.0]);
        assert_eq!(xy(n.geometry.vias[0].at), [-80.0, 100.0]);
    }

    #[test]
    fn copper_that_goes_on_to_another_part_is_not_the_groups_own() {
        let mut b = board();
        // The via runs on to R3: the stub stretches, the via stays.
        pad(&mut b, 2, 1, 1030.0, 0.0);
        track(&mut b, 1, [-80.0, 0.0, 1030.0, 0.0]);
        let sel = Sel {
            parts: [0, 1].into(),
            ..Sel::default()
        };
        let g = Group::new(&b, &sel);
        assert!(g.all.vias.is_empty());
        assert_eq!(g.ends, vec![(2, true), (3, true)]);
        // A locked part stays, and what joins it with it.
        b.components[1].locked = true;
        let g = Group::new(&b, &sel);
        assert_eq!(g.sel.parts, [0].into());
        assert_eq!(g.ends, vec![(0, true), (2, true)]);
    }
}
