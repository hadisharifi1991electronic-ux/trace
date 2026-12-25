//! Where the return current of a net flows.
//!
//! At the speeds that matter the return current of a track runs in the
//! plane nearest to it, right under it. It has to leave that way where the
//! plane has a gap, and where the track changes to a layer that looks at
//! another plane: then it looks for the shortest way through the planes,
//! round the gap, down a via that joins two planes of one net, or through a
//! capacitor from a plane of one net to one of another. The loop between
//! that way and the track is what radiates and couples.
//!
//! Planes are the copper layers that fill a good part of the board, as for
//! the return path check (`drc_si`).

use crate::drc::si::{plane_refs, Planes};
use crate::impedance::{layer_geometry, LayerGeometry};
use crate::route::{point_seg, pt, P};
use crate::{Board, LayerRef};
use std::collections::{BinaryHeap, HashMap};

/// Between looks along a track and between cells of the search, mil.
const STEP: f64 = 5.0;
/// Shorter breaks are no break: the clear ring of a via is as large.
const SHORT: f64 = 20.0;
/// Copper further than this (mil) past a track's own via is its clearance.
const OWN: f64 = 15.0;
/// How far on (mil) the same plane may come back after a gap.
const AHEAD: f64 = 400.0;
/// For how long (mil) one of two planes may be gone with nothing lost.
const SHARE: f64 = 80.0;
/// The longest way looked for, mil.
pub const REACH: f64 = 2000.0;
/// What a via and a capacitor count for, mil of plane.
pub(crate) const VIA: f64 = 20.0;
pub(crate) const CAP: f64 = 60.0;

/// A line on a copper layer.
pub type Leg = (u8, Vec<P>);

#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    /// The plane stops under the track.
    Gap,
    /// The track went to another layer.
    Change,
}

/// Where the return current cannot stay under the track.
#[derive(Clone, Debug)]
pub struct Break {
    pub why: Why,
    /// Where the current leaves the track and where it is back.
    pub from: P,
    pub to: P,
    /// The nets of the plane it leaves and of the one it goes on in.
    pub nets: [String; 2],
    /// Its way between them; none when there is none within `REACH`.
    pub way: Option<Vec<Leg>>,
    /// The way's length, mil.
    pub long: f64,
    pub vias: usize,
    /// Capacitors it goes through.
    pub caps: Vec<String>,
    /// The planes it leaves and those it goes on in.
    pub(crate) on: [Vec<Copper>; 2],
}

impl Break {
    /// In words; `len` writes a length.
    pub fn words(&self, len: &dyn Fn(f64) -> String) -> String {
        let mut at = match self.why {
            Why::Gap => "gap in the plane",
            Why::Change => "layer change",
        }
        .to_string();
        if self.nets[0] != self.nets[1] {
            at += &format!(" from {} to {}", self.nets[0], self.nets[1]);
        }
        if self.way.is_none() {
            return format!("{at}: no way through the planes near here");
        }
        let mut by = Vec::new();
        match self.vias {
            0 => {}
            1 => by.push("1 via".to_string()),
            n => by.push(format!("{n} vias")),
        }
        by.extend(self.caps.iter().cloned());
        let by = match by.is_empty() {
            true => String::new(),
            false => format!(" by {}", by.join(", ")),
        };
        format!("{at}: the current goes {} round{by}", len(self.long))
    }

    /// How much further than straight on the current goes, mil.
    pub fn extra(&self) -> f64 {
        let straight = (self.from[0] - self.to[0]).hypot(self.from[1] - self.to[1]);
        (self.long - straight).max(0.0)
    }
}

/// The return current of one net.
#[derive(Clone, Debug, Default)]
pub struct Return {
    /// Where it runs under the track.
    pub under: Vec<Leg>,
    pub breaks: Vec<Break>,
}

/// A way from plane to plane.
#[derive(Clone, Copy)]
pub(crate) struct Hop {
    /// The net and layers it starts from, and those it goes to.
    pub from: Option<u32>,
    pub to: Option<u32>,
    pub layers: (u8, u8),
    /// The place it comes out.
    pub out: P,
    pub cost: f64,
    pub cap: Option<u32>,
}

type Cell = (u8, i32, i32);
/// The cell come from, and the capacitor come through.
type Came = (Cell, Option<u32>);

fn cell(l: u8, p: P) -> Cell {
    let q = |v: f64| (v / STEP).round() as i32;
    (l, q(p[0]), q(p[1]))
}

fn place(c: Cell) -> P {
    [c.1 as f64 * STEP, c.2 as f64 * STEP]
}

pub(crate) fn far(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Every place on the board where a return current leaves its track, with
/// the net: those without a way first, then the longest ways round.
/// `done` counts the nets looked at; it stops when `stop` is set.
pub fn worst(
    board: &Board,
    map: &Map,
    done: &std::sync::atomic::AtomicUsize,
    stop: &std::sync::atomic::AtomicBool,
) -> Vec<(u32, Break)> {
    use std::sync::atomic::Ordering::Relaxed;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let some = std::thread::available_parallelism().map_or(1, |n| n.get());
    let look = || {
        let mut out = Vec::new();
        while !stop.load(Relaxed) {
            let n = next.fetch_add(1, Relaxed);
            if n >= board.nets.len() {
                break;
            }
            let r = map.of(board, n as u32).unwrap_or_default();
            out.extend(r.breaks.into_iter().map(|b| (n as u32, b)));
            done.fetch_add(1, Relaxed);
        }
        out
    };
    let mut out: Vec<(u32, Break)> = std::thread::scope(|s| {
        // One is left for the app itself.
        let jobs: Vec<_> = (1..some.max(2)).map(|_| s.spawn(look)).collect();
        (jobs.into_iter())
            .flat_map(|j| j.join().unwrap_or_default())
            .collect()
    });
    out.sort_by(|a, b| {
        (a.1.way.is_some().cmp(&b.1.way.is_some()))
            .then(b.1.extra().total_cmp(&a.1.extra()))
            .then(a.0.cmp(&b.0))
    });
    out
}

/// The planes of a board and the ways between them.
pub struct Map {
    pub(crate) planes: Planes,
    geo: Vec<LayerGeometry>,
    hops: HashMap<(i32, i32), Vec<Hop>>,
    nets: Vec<Option<u32>>,
}

/// The planes a track may return in, and where it was last over them. The
/// current shares itself out between the planes, so one of them may go for a
/// little while: `off` is for how long each has been gone, mil.
#[derive(Clone, Default)]
struct State {
    on: Vec<Copper>,
    off: Vec<(Copper, f64)>,
    last: Option<(P, u8)>,
}

/// A plane's copper: its layer and net.
pub(crate) type Copper = (u8, Option<u32>);

/// A look at the track: the place and its layer.
type Look = (P, u8);

impl Map {
    pub fn new(board: &Board) -> Map {
        let planes = Planes::new(board);
        let g = &board.geometry;
        let mut nets: Vec<Option<u32>> = Vec::new();
        for p in g.polygons.iter().filter(|p| !p.teardrop) {
            if let LayerRef::Copper(l) = p.layer {
                if planes.is_plane(l as usize) && !nets.contains(&p.net) {
                    nets.push(p.net);
                }
            }
        }
        let mut hops: HashMap<(i32, i32), Vec<Hop>> = HashMap::new();
        let mut add = |at: P, r: f64, hop: Hop| {
            let k = (r / STEP).ceil() as i32;
            let c = cell(0, at);
            for i in -k..=k {
                for j in -k..=k {
                    let at_cell = place((0, c.1 + i, c.2 + j));
                    if far(at_cell, at) <= r.max(STEP) {
                        hops.entry((c.1 + i, c.2 + j)).or_default().push(hop);
                    }
                }
            }
        };
        let last = planes.layers.len().saturating_sub(1) as u8;
        for v in g
            .vias
            .iter()
            .filter(|v| v.net.is_some() && nets.contains(&v.net))
        {
            let hop = Hop {
                from: v.net,
                to: v.net,
                layers: (v.from_layer, v.to_layer),
                out: pt(v.at),
                cost: VIA,
                cap: None,
            };
            // Some way out, past the gap of a thermal relief.
            add(pt(v.at), v.diameter.mil() / 2.0 + 12.0, hop);
        }
        let mut caps: HashMap<u32, Vec<&crate::Pad>> = HashMap::new();
        for p in &g.pads {
            if p.hole.0 > 0 && p.net.is_some() && nets.contains(&p.net) {
                let hop = Hop {
                    from: p.net,
                    to: p.net,
                    layers: (0, last),
                    out: pt(p.at),
                    cost: VIA,
                    cap: None,
                };
                let r = p.size_x.mil().max(p.size_y.mil()) / 2.0 + 12.0;
                add(pt(p.at), r, hop);
            }
            let c = p.component.filter(|&c| {
                (board.components.get(c as usize)).is_some_and(|c| is_cap(&c.designator))
            });
            if let Some(c) = c {
                caps.entry(c).or_default().push(p);
            }
        }
        for (c, pads) in caps {
            let [a, b] = pads[..] else { continue };
            let planes = |p: &crate::Pad| p.net.is_some() && nets.contains(&p.net);
            if a.net == b.net || !planes(a) || !planes(b) {
                continue;
            }
            for (a, b) in [(a, b), (b, a)] {
                let hop = Hop {
                    from: a.net,
                    to: b.net,
                    layers: (0, last),
                    out: pt(b.at),
                    cost: CAP,
                    cap: Some(c),
                };
                // Its own via is some way from the pad.
                add(pt(a.at), 30.0, hop);
            }
        }
        Map {
            planes,
            geo: layer_geometry(&board.stackup),
            hops,
            nets,
        }
    }

    /// Whether the board has a plane at all.
    pub fn any(&self) -> bool {
        !self.nets.is_empty()
    }

    /// The return current of `net`. None for the net of a plane, and on a
    /// board without planes.
    pub fn of(&self, board: &Board, net: u32) -> Option<Return> {
        if !self.any() || self.nets.contains(&Some(net)) {
            return None;
        }
        let mut refs: HashMap<u8, Vec<(usize, f64)>> = HashMap::new();
        let mut out = Return::default();
        let tree = Tree::new(board, net);
        let mut used = vec![false; tree.edges.len()];
        for start in tree.starts() {
            let mut todo = vec![(start, State::default())];
            while let Some((node, state)) = todo.pop() {
                for &e in &tree.at[node] {
                    if used[e] {
                        continue;
                    }
                    let (looks, end) = tree.chain(node, e, &mut used);
                    let mut s = state.clone();
                    self.walk(board, &looks, &mut s, &mut refs, &mut out);
                    todo.push((end, s));
                }
            }
        }
        Some(out)
    }

    /// The planes over or under `q` that carry the return of layer `l`.
    fn cover(&self, refs: &[(usize, f64)], q: P) -> Vec<Copper> {
        let on = |r: &(usize, f64)| Some((r.0 as u8, self.planes.at(r.0, q)?));
        let near = refs.first().map_or(0.0, |r| 3.0 * r.1);
        let close: Vec<Copper> = refs.iter().filter(|r| r.1 <= near).filter_map(on).collect();
        if !close.is_empty() {
            return close;
        }
        // Cut out on purpose, the next one takes over.
        refs.iter().find_map(on).into_iter().collect()
    }

    fn walk(
        &self,
        board: &Board,
        looks: &[Look],
        s: &mut State,
        refs: &mut HashMap<u8, Vec<(usize, f64)>>,
        out: &mut Return,
    ) {
        let covers: Vec<Vec<Copper>> = (looks.iter())
            .map(|&(q, l)| {
                let r = refs
                    .entry(l)
                    .or_insert_with(|| plane_refs(&self.planes, &self.geo, l as usize));
                self.cover(r, q)
            })
            .collect();
        let both = |a: &[Copper], b: &[Copper]| -> Vec<Copper> {
            a.iter().copied().filter(|x| b.contains(x)).collect()
        };
        let mut run: Vec<P> = Vec::new();
        let flush = |run: &mut Vec<P>, on: &[Copper], out: &mut Return| {
            if run.len() > 1 {
                if let Some(&l) = on.first() {
                    out.under.push((l.0, straight(run)));
                }
            }
            run.clear();
        };
        let mut i = 0;
        while i < looks.len() {
            let (q, l) = looks[i];
            if s.on.is_empty() {
                // The first plane it meets.
                if !covers[i].is_empty() {
                    s.on.clone_from(&covers[i]);
                    s.last = Some((q, l));
                    run.push(q);
                }
                i += 1;
                continue;
            }
            let (from, was) = s.last.unwrap_or((q, l));
            let still = both(&s.on, &covers[i]);
            if !still.is_empty() {
                let step = far(q, from);
                let off = |k: Copper| (s.off.iter().find(|o| o.0 == k)).map_or(0.0, |o| o.1);
                s.off = (s.on.iter().filter(|k| !still.contains(k)))
                    .map(|&k| (k, off(k) + step))
                    .filter(|o| o.1 < SHARE && l == was)
                    .collect();
                s.on = (still.iter().copied())
                    .chain(s.off.iter().map(|o| o.0))
                    .collect();
                s.last = Some((q, l));
                run.push(q);
                i += 1;
                continue;
            }
            // Left: where is the same plane back, else where is another?
            let mut gone = 0.0;
            let (mut back, mut other) = (None, None);
            for j in i..looks.len() {
                gone += if j > i {
                    far(looks[j].0, looks[j - 1].0)
                } else {
                    0.0
                };
                if gone > AHEAD || looks[j].1 != was {
                    // On another layer another plane will do.
                    if other.is_none() {
                        other = (j..looks.len()).find(|&j| !covers[j].is_empty());
                    }
                    break;
                }
                if !both(&s.on, &covers[j]).is_empty() {
                    back = Some(j);
                    break;
                }
                if other.is_none() && !covers[j].is_empty() {
                    other = Some(j);
                }
            }
            let Some(j) = back.or(other) else {
                break;
            };
            let (to, now) = looks[j];
            let next = match back {
                Some(_) => both(&s.on, &covers[j]),
                None => covers[j].clone(),
            };
            let round = far(from, to);
            if back.is_none() || round > SHORT {
                flush(&mut run, &s.on, out);
                let found = self.way(board, (&s.on, from), (&next, to), &[]);
                let mut b = Break {
                    why: if now == was { Why::Gap } else { Why::Change },
                    from,
                    to,
                    nets: [&s.on, &next].map(|on| {
                        let n = on.first().and_then(|c| c.1);
                        let n = n.and_then(|n| board.nets.get(n as usize));
                        n.map_or("no net".into(), |n| n.name.clone())
                    }),
                    way: None,
                    long: 0.0,
                    vias: 0,
                    caps: Vec::new(),
                    on: [s.on.clone(), next.clone()],
                };
                if let Some((legs, vias, caps)) = found {
                    let long = |l: &Leg| -> f64 { l.1.windows(2).map(|w| far(w[0], w[1])).sum() };
                    b.long = legs.iter().map(long).sum();
                    (b.way, b.vias, b.caps) = (Some(legs), vias, caps);
                }
                // A plane's via right next to the track's own is no detour.
                if b.way.is_none() || b.extra() > SHORT || b.why == Why::Gap || !b.caps.is_empty() {
                    out.breaks.push(b);
                } else {
                    out.under.extend(b.way.unwrap_or_default());
                }
            }
            s.on = next;
            s.off.clear();
            s.last = Some((to, now));
            run.push(to);
            i = j + 1;
        }
        flush(&mut run, &s.on, out);
    }

    /// The shortest way through the planes from one place to another, with
    /// the vias and the capacitors on it.
    pub(crate) fn way(
        &self,
        board: &Board,
        (a, from): (&[Copper], P),
        (b, to): (&[Copper], P),
        more: &[(P, f64, Hop)],
    ) -> Option<(Vec<Leg>, usize, Vec<String>)> {
        // Off a clear ring, the plane begins a little further on.
        let near = |on: &[Copper], p: P| -> Vec<Cell> {
            for r in 0..8i32 {
                let mut out = Vec::new();
                for &(l, n) in on {
                    let c = cell(l, p);
                    for i in -r..=r {
                        for j in -r..=r {
                            let c = (l, c.1 + i, c.2 + j);
                            let edge = i.abs().max(j.abs()) == r;
                            if edge && self.planes.at(l as usize, place(c)) == Some(n) {
                                out.push(c);
                            }
                        }
                    }
                }
                if !out.is_empty() {
                    return out;
                }
            }
            Vec::new()
        };
        let ends = near(b, to);
        let first = near(a, from);
        if ends.is_empty() || first.is_empty() {
            return None;
        }
        let mut best: HashMap<Cell, (f64, Option<Came>)> = HashMap::new();
        let mut heap = BinaryHeap::new();
        let key = |f: f64| std::cmp::Reverse((f * 100.0) as i64);
        for c in first {
            let g = far(place(c), from);
            best.insert(c, (g, None));
            heap.push((key(g + far(place(c), to)), c));
        }
        let mut end = None;
        while let Some((std::cmp::Reverse(f), c)) = heap.pop() {
            let g = best[&c].0;
            if (g + far(place(c), to)) * 100.0 + 1.0 < f as f64 {
                continue;
            }
            if ends.contains(&c) {
                end = Some(c);
                break;
            }
            if f as f64 > 100.0 * REACH || best.len() > 600_000 {
                break;
            }
            let here = place(c);
            let Some(whose) = self.planes.at(c.0 as usize, here) else {
                continue;
            };
            let mut go = |to_cell: Cell, cost: f64, cap: Option<u32>| {
                let g = g + cost;
                if best.get(&to_cell).is_none_or(|b| g < b.0 - 1e-9) {
                    best.insert(to_cell, (g, Some((c, cap))));
                    heap.push((key(g + far(place(to_cell), to)), to_cell));
                }
            };
            for i in -1..=1 {
                for j in -1..=1 {
                    let n = (c.0, c.1 + i, c.2 + j);
                    if (i, j) == (0, 0) {
                        continue;
                    }
                    let q = place(n);
                    let mid = [(q[0] + here[0]) / 2.0, (q[1] + here[1]) / 2.0];
                    let on = |p| self.planes.at(c.0 as usize, p) == Some(whose);
                    if on(q) && on(mid) {
                        go(n, far(q, here), None);
                    }
                }
            }
            let new = (more.iter())
                .filter(|m| far(m.0, here) <= m.1)
                .map(|m| &m.2);
            for h in (self.hops.get(&(c.1, c.2)).into_iter().flatten()).chain(new) {
                let within = (h.layers.0..=h.layers.1).contains(&c.0);
                if h.from != whose || !within {
                    continue;
                }
                for l in h.layers.0..=h.layers.1 {
                    if !self.planes.is_plane(l as usize) || (l == c.0 && h.cap.is_none()) {
                        continue;
                    }
                    // Out where the plane is, near the via or the pad.
                    let k = if h.cap.is_some() { h.out } else { here };
                    let there = near(&[(l, h.to)], k).into_iter().next();
                    if let Some(n) = there {
                        go(n, h.cost + far(place(n), here), h.cap);
                    }
                }
            }
        }
        // Back from the end.
        let mut c = end?;
        let mut legs: Vec<Leg> = vec![(c.0, vec![to, place(c)])];
        let (mut vias, mut caps) = (0, Vec::new());
        while let Some((p, cap)) = best[&c].1 {
            if p.0 != c.0 || cap.is_some() {
                match cap {
                    Some(k) => caps
                        .extend((board.components.get(k as usize)).map(|c| c.designator.clone())),
                    None => vias += 1,
                }
                legs.push((p.0, vec![place(c)]));
            }
            if let Some(l) = legs.last_mut() {
                l.1.push(place(p));
            }
            c = p;
        }
        if let Some(l) = legs.last_mut() {
            l.1.push(from);
        }
        legs.reverse();
        caps.reverse();
        for l in &mut legs {
            l.1.reverse();
            l.1 = self.pull(l.0, &l.1);
        }
        Some((legs, vias, caps))
    }

    /// The same way without the steps of the grid.
    fn pull(&self, l: u8, pts: &[P]) -> Vec<P> {
        let mut out = vec![pts[0]];
        let mut i = 0;
        while i + 1 < pts.len() {
            let sees = |a: P, b: P| {
                let n = (far(a, b) / 3.0).ceil().max(1.0) as usize;
                (0..=n).all(|k| {
                    let t = k as f64 / n as f64;
                    let q = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                    self.planes.at(l as usize, q).is_some()
                })
            };
            let j = (i + 2..pts.len())
                .rev()
                .find(|&j| sees(pts[i], pts[j]))
                .unwrap_or(i + 1);
            out.push(pts[j]);
            i = j;
        }
        out
    }
}

fn is_cap(designator: &str) -> bool {
    let mut c = designator.chars();
    matches!(c.next(), Some('C' | 'c')) && c.next().is_some_and(|d| d.is_ascii_digit())
}

/// Without the points that lie on the line between their neighbours.
fn straight(pts: &[P]) -> Vec<P> {
    let mut out: Vec<P> = Vec::new();
    for &p in pts {
        if let [.., a, b] = out[..] {
            if point_seg(b, a, p) < 0.05 {
                out.pop();
            }
        }
        out.push(p);
    }
    out
}

/// The net's copper as places joined by tracks, vias and pads.
struct Tree {
    /// Where a node is and, for a via or a through hole, how far round it
    /// planes are cleared.
    nodes: Vec<(P, f64, bool)>,
    /// The two nodes and the layer; none within a via or a pad.
    edges: Vec<(usize, usize, Option<u8>)>,
    at: Vec<Vec<usize>>,
}

impl Tree {
    fn new(board: &Board, net: u32) -> Tree {
        let g = &board.geometry;
        let mut bits: Vec<(u8, P, P, f64)> = Vec::new();
        for t in g.tracks.iter().filter(|t| t.net == Some(net) && !t.text) {
            if let LayerRef::Copper(l) = t.layer {
                bits.push((l, pt(t.start), pt(t.end), t.width.mil()));
            }
        }
        for a in g.arcs.iter().filter(|a| a.net == Some(net)) {
            let LayerRef::Copper(l) = a.layer else {
                continue;
            };
            let turn = (a.end_deg - a.start_deg).rem_euclid(360.0);
            let turn = if turn < 1e-9 { 360.0 } else { turn };
            let n = (turn / 10.0).ceil().max(1.0) as usize;
            let at = |i: usize| {
                let (s, c) = (a.start_deg + turn * i as f64 / n as f64)
                    .to_radians()
                    .sin_cos();
                let r = a.radius.mil();
                [a.center.x.mil() + r * c, a.center.y.mil() + r * s]
            };
            bits.extend((0..n).map(|i| (l, at(i), at(i + 1), a.width.mil())));
        }
        // Cut where another one ends on them.
        let ends: Vec<(u8, P)> = bits.iter().flat_map(|b| [(b.0, b.1), (b.0, b.2)]).collect();
        let mut cut: Vec<(u8, P, P, f64)> = Vec::new();
        for &(l, a, b, w) in &bits {
            let mut on: Vec<(f64, P)> = (ends.iter())
                .filter(|(k, p)| {
                    *k == l
                        && far(*p, a) > 1.0
                        && far(*p, b) > 1.0
                        && point_seg(*p, a, b) < (w / 2.0).max(0.5)
                })
                .map(|(_, p)| (far(*p, a), *p))
                .collect();
            on.sort_by(|x, y| x.0.total_cmp(&y.0));
            let mut from = a;
            for (_, p) in on {
                if far(from, p) > 1.0 {
                    cut.push((l, from, p, w));
                    from = p;
                }
            }
            cut.push((l, from, b, w));
        }
        let mut t = Tree {
            nodes: Vec::new(),
            edges: Vec::new(),
            at: Vec::new(),
        };
        let mut on: Vec<(u8, P, usize)> = Vec::new();
        for &(l, a, b, _) in &cut {
            let mut ends = [0; 2];
            for (k, p) in [a, b].into_iter().enumerate() {
                let known = on.iter().find(|o| o.0 == l && far(o.1, p) < 1.0);
                ends[k] = match known.map(|o| o.2) {
                    Some(n) => n,
                    None => {
                        let n = t.node((p, 0.0, false));
                        on.push((l, p, n));
                        n
                    }
                };
            }
            if ends[0] != ends[1] {
                t.edge(ends[0], ends[1], Some(l));
            }
        }
        for v in g.vias.iter().filter(|v| v.net == Some(net)) {
            let r = v.diameter.mil() / 2.0;
            let n = t.node((pt(v.at), r + OWN, false));
            for o in &on {
                if (v.from_layer..=v.to_layer).contains(&o.0) && far(o.1, pt(v.at)) <= r {
                    t.edge(n, o.2, None);
                }
            }
        }
        for p in g.pads.iter().filter(|p| p.net == Some(net)) {
            let (x, y) = (p.size_x.mil(), p.size_y.mil());
            let through = p.hole.0 > 0;
            let clear = if through { x.max(y) / 2.0 + OWN } else { 0.0 };
            let n = t.node((pt(p.at), clear, true));
            let (s, c) = p.rotation_deg.to_radians().sin_cos();
            for o in &on {
                let d = [o.1[0] - p.at.x.mil(), o.1[1] - p.at.y.mil()];
                let (u, v) = (d[0] * c + d[1] * s, d[1] * c - d[0] * s);
                let layer = through || p.layer == LayerRef::Copper(o.0);
                if layer && u.abs() <= x / 2.0 + 1.0 && v.abs() <= y / 2.0 + 1.0 {
                    t.edge(n, o.2, None);
                }
            }
        }
        t
    }

    fn node(&mut self, n: (P, f64, bool)) -> usize {
        self.nodes.push(n);
        self.at.push(Vec::new());
        self.nodes.len() - 1
    }

    fn edge(&mut self, a: usize, b: usize, l: Option<u8>) {
        self.at[a].push(self.edges.len());
        self.at[b].push(self.edges.len());
        self.edges.push((a, b, l));
    }

    /// Where to begin: pads first, then ends, then anywhere.
    fn starts(&self) -> Vec<usize> {
        let mut all: Vec<usize> = (0..self.nodes.len()).collect();
        all.sort_by_key(|&n| (!self.nodes[n].2, self.at[n].len() != 1));
        all
    }

    /// The looks along the track from `node` over edge `e` to the next pad,
    /// end or fork, away from the net's own vias.
    fn chain(&self, node: usize, e: usize, used: &mut [bool]) -> (Vec<Look>, usize) {
        let mut looks = Vec::new();
        let (mut node, mut e) = (node, e);
        loop {
            used[e] = true;
            let (a, b, l) = self.edges[e];
            let next = if a == node { b } else { a };
            if let Some(l) = l {
                let (p, q) = (self.nodes[node].0, self.nodes[next].0);
                let n = (far(p, q) / STEP).ceil().max(1.0) as usize;
                for k in 0..=n {
                    let t = k as f64 / n as f64;
                    let x = [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];
                    looks.push((x, l));
                }
            }
            node = next;
            let more: Vec<usize> = (self.at[node].iter().copied())
                .filter(|&e| !used[e])
                .collect();
            if more.len() != 1 || self.at[node].len() != 2 {
                break;
            }
            e = more[0];
        }
        let clear: Vec<&(P, f64, bool)> = self.nodes.iter().filter(|n| n.1 > 0.0).collect();
        looks.retain(|(q, _)| clear.iter().all(|c| far(c.0, *q) > c.1));
        (looks, node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LayerKind, Length, Net, Point, Polygon, StackLayer, Track, Via};

    fn plane(net: u32, layer: u8, x: [f64; 2], hole: Option<[f64; 4]>) -> Polygon {
        let ring = |b: [f64; 4]| {
            vec![
                Point::mil(b[0], b[1]),
                Point::mil(b[2], b[1]),
                Point::mil(b[2], b[3]),
                Point::mil(b[0], b[3]),
            ]
        };
        Polygon {
            layer: LayerRef::Copper(layer),
            net: Some(net),
            outline: ring([x[0], 0.0, x[1], 1000.0]),
            holes: hole.map(ring).into_iter().collect(),
            pour: None,
            component: None,
            teardrop: false,
        }
    }

    fn track(layer: u8, x: [f64; 2]) -> Track {
        Track {
            component: None,
            layer: LayerRef::Copper(layer),
            net: Some(1),
            start: Point::mil(x[0], 500.0),
            end: Point::mil(x[1], 500.0),
            width: Length::from_mil(6.0),
            text: false,
        }
    }

    fn via(net: u32, x: f64, y: f64) -> Via {
        Via {
            net: Some(net),
            from_layer: 0,
            to_layer: 3,
            at: Point::mil(x, y),
            diameter: Length::from_mil(20.0),
            hole: Length::from_mil(10.0),
            rings: Vec::new(),
            fab: Default::default(),
        }
    }

    /// Four layers with planes on the inner two: a track on top.
    fn board() -> Board {
        let mut b = Board::default();
        for n in ["GND", "SIG", "VCC"] {
            b.nets.push(Net {
                name: n.into(),
                ..Default::default()
            });
        }
        b.stackup = stack();
        let at = |x, y| Point::mil(x, y);
        b.geometry.outline = vec![
            at(0.0, 0.0),
            at(2000.0, 0.0),
            at(2000.0, 1000.0),
            at(0.0, 1000.0),
        ];
        b
    }

    fn stack() -> crate::Stackup {
        let mut s = crate::Stackup::default();
        for k in 0..7 {
            let copper = k % 2 == 0;
            s.layers.push(StackLayer {
                name: format!("{k}"),
                altium_id: None,
                kind: match copper {
                    true => LayerKind::Copper,
                    false => LayerKind::Dielectric,
                },
                thickness: Length::from_mil(match (copper, k) {
                    (true, _) => 1.4,
                    (_, 3) => 40.0,
                    _ => 5.0,
                }),
                dielectric_constant: Some(4.0),
                loss_tangent: None,
                roughness_um: None,
                material: None,
                spec_ghz: None,
                etch_factor: None,
            });
        }
        s
    }

    #[test]
    fn the_current_stays_under_the_track_or_goes_round_a_slot() {
        let mut b = board();
        b.geometry.polygons = vec![plane(0, 1, [0.0, 2000.0], None)];
        b.geometry.tracks = vec![track(0, [100.0, 1900.0])];
        let r = Map::new(&b).of(&b, 1).unwrap();
        assert!(r.breaks.is_empty(), "{:?}", r.breaks);
        assert_eq!(r.under.len(), 1);
        assert_eq!((r.under[0].0, r.under[0].1.len()), (1, 2));
        // A slot 40 wide that ends 200 above the track and far below it.
        b.geometry.polygons[0] = plane(0, 1, [0.0, 2000.0], Some([980.0, 50.0, 1020.0, 700.0]));
        let r = Map::new(&b).of(&b, 1).unwrap();
        assert_eq!(r.breaks.len(), 1);
        let k = &r.breaks[0];
        assert_eq!((&k.why, k.vias), (&Why::Gap, 0));
        assert!((k.long - 440.0).abs() < 30.0, "{}", k.long);
        // Cut right through, and nothing else to go by.
        b.geometry.polygons = vec![
            plane(0, 1, [0.0, 980.0], None),
            plane(0, 1, [1020.0, 2000.0], None),
        ];
        let r = Map::new(&b).of(&b, 1).unwrap();
        assert!(r.breaks.len() == 1 && r.breaks[0].way.is_none());
    }

    #[test]
    fn a_layer_change_goes_by_the_nearest_via_between_the_planes() {
        let mut b = board();
        b.geometry.polygons = vec![
            plane(0, 1, [0.0, 2000.0], None),
            plane(0, 2, [0.0, 2000.0], None),
        ];
        b.geometry.tracks = vec![track(0, [100.0, 1000.0]), track(3, [1000.0, 1900.0])];
        b.geometry.vias = vec![via(1, 1000.0, 500.0)];
        let r = Map::new(&b).of(&b, 1).unwrap();
        assert!(
            r.breaks.len() == 1 && r.breaks[0].way.is_none(),
            "{:?}",
            r.breaks
        );
        assert_eq!(r.breaks[0].why, Why::Change);
        b.geometry.vias.push(via(0, 1000.0, 800.0));
        let r = Map::new(&b).of(&b, 1).unwrap();
        let k = &r.breaks[0];
        assert_eq!((k.vias, k.way.as_ref().map(Vec::len)), (1, Some(2)));
        assert!((k.long - 580.0).abs() < 50.0, "{}", k.long);
        // One close by is no detour.
        b.geometry.vias.push(via(0, 1000.0, 535.0));
        assert!(Map::new(&b).of(&b, 1).unwrap().breaks.is_empty());
        // The other plane of another net: only through a capacitor.
        b.geometry.polygons[1].net = Some(2);
        let r = Map::new(&b).of(&b, 1).unwrap();
        assert!(r.breaks[0].way.is_none());
        assert_eq!(r.breaks[0].nets, ["GND", "VCC"]);
    }

    #[test]
    fn a_via_or_a_capacitor_brings_the_current_back() {
        use crate::returnfix::{place, Fixer};
        let mut b = board();
        b.geometry.polygons = vec![
            plane(0, 1, [0.0, 2000.0], None),
            plane(0, 2, [0.0, 2000.0], None),
        ];
        b.geometry.tracks = vec![track(0, [100.0, 1000.0]), track(3, [1000.0, 1900.0])];
        b.geometry.vias = vec![via(1, 1000.0, 500.0), via(0, 1000.0, 900.0)];
        let map = Map::new(&b);
        let k = map.of(&b, 1).unwrap().breaks.remove(0);
        let fixer = Fixer::new(&b, &map);
        let f = fixer.fix(&k).unwrap();
        assert!(f.vias.len() == 1 && f.long < 150.0, "{f:?}");
        assert!(far(f.vias[0], [1000.0, 500.0]) < 60.0, "{f:?}");
        // Two like it need the via only once.
        let (placed, helped) = fixer.all(&[&k, &k]);
        assert_eq!((placed.vias.len(), helped), (1, 2));
        // On the board it does what was said.
        let mut with = b.clone();
        for e in place(&b, &f).unwrap().edits(&b) {
            e.apply(&mut with);
        }
        let left = Map::new(&with).of(&with, 1).unwrap().breaks;
        assert!(left.iter().all(|k| k.long < 150.0), "{left:?}");
        // Planes of two nets: a capacitor, on the top.
        b.geometry.polygons[1].net = Some(2);
        let map = Map::new(&b);
        let k = map.of(&b, 1).unwrap().breaks.remove(0);
        let f = Fixer::new(&b, &map).fix(&k).unwrap();
        assert!(f.vias.is_empty() && f.cap.is_some(), "{f:?}");
        // A slot, with the net on another layer: a via on each side.
        let slot = Some([980.0, 50.0, 1020.0, 950.0]);
        b.geometry.polygons = vec![
            plane(0, 1, [0.0, 2000.0], slot),
            plane(0, 2, [0.0, 2000.0], None),
        ];
        b.geometry.tracks = vec![track(0, [100.0, 1900.0])];
        b.geometry.vias.clear();
        let map = Map::new(&b);
        let k = map.of(&b, 1).unwrap().breaks.remove(0);
        let f = Fixer::new(&b, &map).fix(&k).unwrap();
        assert!(f.vias.len() == 2 && f.long < 250.0, "{f:?}");
    }
}
