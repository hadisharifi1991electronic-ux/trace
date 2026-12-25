//! Shorter ways for return currents: where a via between two planes, or a
//! capacitor between planes of two nets, brings the current back to its
//! track (see `returns`).

use crate::returns::{far, Break, Copper, Hop, Leg, Map, CAP, VIA};
use crate::route::P;
use crate::stitch::{Placed, Spotter};
use crate::{Board, Side};

/// Between the spots tried, mil.
const GRID: f64 = 10.0;
/// How far from the track a spot is looked for, mil.
const ROUND: f64 = 300.0;
/// The room of a small capacitor (0402) with its vias: its radius, mil.
const PART: f64 = 38.0;
/// A way longer than this (mil) is no cure where there was none.
const ENOUGH: f64 = 600.0;

/// What brings a return current back, and its way then.
#[derive(Clone, Debug)]
pub struct Fix {
    /// The net of the new vias.
    pub net: u32,
    /// Where to put them; none for a capacitor.
    pub vias: Vec<P>,
    /// A free spot for a capacitor between the two planes' nets.
    pub cap: Option<(P, Side)>,
    pub way: Vec<Leg>,
    /// The way's length, mil.
    pub long: f64,
}

pub struct Fixer<'a> {
    board: &'a Board,
    map: &'a Map,
    spots: Spotter,
    parts: Vec<Option<(Side, Vec<P>)>>,
    /// The silkscreen's strokes: ends and half width.
    silk: Vec<(P, P, f64)>,
    /// The vias taken so far.
    new: Vec<(P, f64, Hop)>,
    last: u8,
}

impl<'a> Fixer<'a> {
    pub fn new(board: &'a Board, map: &'a Map) -> Fixer<'a> {
        let last = board.stackup.copper_layers().count().max(1) as u8 - 1;
        Fixer {
            board,
            map,
            spots: Spotter::new(board),
            parts: crate::drc::part_outlines(board),
            silk: (crate::drc::silk_strokes(board, last + 1).into_iter())
                .map(|s| (s.1, s.2, s.3))
                .collect(),
            new: Vec::new(),
            last,
        }
    }

    fn via(&self, at: P, net: u32) -> (P, f64, Hop) {
        let hop = Hop {
            from: Some(net),
            to: Some(net),
            layers: (0, self.last),
            out: at,
            cost: VIA,
            cap: None,
        };
        (at, self.spots.via.pad / 2.0 + 12.0, hop)
    }

    /// The way with `more`, if it is well shorter than now.
    fn better(&self, b: &Break, more: &[(P, f64, Hop)]) -> Option<(Vec<Leg>, f64)> {
        let ([a, z], all) = (&b.on, [&self.new[..], more].concat());
        let (legs, ..) = self.map.way(self.board, (a, b.from), (z, b.to), &all)?;
        let one = |l: &Leg| -> f64 { l.1.windows(2).map(|w| far(w[0], w[1])).sum() };
        let long = legs.iter().map(one).sum();
        let good = b.way.is_none() && long < ENOUGH
            || b.way.is_some() && long < 0.8 * b.long && long + 30.0 < b.long;
        good.then_some((legs, long))
    }

    /// Places round `mid`, the nearest to both ends first.
    fn round(&self, b: &Break, ends: &[P], reach: f64) -> Vec<P> {
        let mid = ends
            .iter()
            .fold([0.0; 2], |m, p| [m[0] + p[0], m[1] + p[1]]);
        let mid = mid.map(|v| v / ends.len() as f64);
        // A spot further off than half of the way now is no gain.
        let far_off = match b.way {
            Some(_) => reach.min(b.long / 2.0),
            None => reach,
        };
        let k = (far_off / GRID).ceil() as i32;
        let mut out: Vec<(f64, P)> = (-k..=k)
            .flat_map(|i| (-k..=k).map(move |j| (i, j)))
            .map(|(i, j)| [mid[0] + i as f64 * GRID, mid[1] + j as f64 * GRID])
            .map(|p| (ends.iter().map(|&e| far(e, p)).sum(), p))
            .filter(|s| far(s.1, mid) <= far_off)
            .collect();
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.into_iter().map(|s| s.1).collect()
    }

    fn at(&self, c: Copper, p: P) -> bool {
        self.map.planes.at(c.0 as usize, p) == Some(c.1)
    }

    /// The first few spots for a via of `net` between two planes.
    fn spots(&self, spots: Vec<P>, net: u32, on: impl Fn(P) -> bool, n: usize) -> Vec<P> {
        let mut out: Vec<P> = Vec::new();
        for p in spots {
            if out.iter().all(|q| far(*q, p) > 2.5 * GRID)
                && on(p)
                && self.spots.fits(p, net)
                && self.off_silk(p)
            {
                out.push(p);
                if out.len() == n {
                    break;
                }
            }
        }
        out
    }

    /// Whether a via at `p` keeps off the silkscreen, which it would cut.
    fn off_silk(&self, p: P) -> bool {
        let r = self.spots.via.pad / 2.0 + 6.0;
        (self.silk.iter()).all(|s| crate::route::point_seg(p, s.0, s.1) > r + s.2)
    }

    /// What would bring this one back, if anything does.
    pub fn fix(&self, b: &Break) -> Option<Fix> {
        let [from, to] = &b.on;
        let best = |all: Vec<Fix>| all.into_iter().min_by(|a, b| a.long.total_cmp(&b.long));
        // Planes of one net on two layers: a via between them.
        let mut found = Vec::new();
        for (x, y) in from.iter().flat_map(|x| to.iter().map(move |y| (*x, *y))) {
            let (Some(net), true) = (x.1, x.1 == y.1 && x.0 != y.0) else {
                continue;
            };
            let both = |p: P| self.at(x, p) && self.at(y, p);
            let round = self.round(b, &[b.from, b.to], ROUND);
            for p in self.spots(round, net, both, 4) {
                if let Some((way, long)) = self.better(b, &[self.via(p, net)]) {
                    found.push(Fix {
                        net,
                        vias: vec![p],
                        cap: None,
                        way,
                        long,
                    });
                }
            }
        }
        if !found.is_empty() {
            return best(found);
        }
        // A gap that another plane of the net runs past: down on one side
        // of it and up on the other.
        for x in from.iter().filter(|x| to.contains(x)) {
            let Some(net) = x.1 else { continue };
            for l in (0..=self.last).filter(|&l| l != x.0 && self.map.planes.is_plane(l as usize)) {
                let both = |p: P| self.at(*x, p) && self.at((l, x.1), p);
                let side = |e: P| {
                    let round = self.round(b, &[e], ROUND / 2.0);
                    self.spots(round, net, both, 2)
                };
                for p in side(b.from) {
                    for q in side(b.to) {
                        let pair = [self.via(p, net), self.via(q, net)];
                        if far(p, q) < 45.0 {
                            continue;
                        }
                        if let Some((way, long)) = self.better(b, &pair) {
                            found.push(Fix {
                                net,
                                vias: vec![p, q],
                                cap: None,
                                way,
                                long,
                            });
                        }
                    }
                }
            }
        }
        if !found.is_empty() {
            return best(found);
        }
        // Planes of two nets: a capacitor between them.
        for (x, y) in from.iter().flat_map(|x| to.iter().map(move |y| (*x, *y))) {
            let (Some(net), true) = (x.1, x.1 != y.1 && y.1.is_some()) else {
                continue;
            };
            let mut some: Vec<(P, Side)> = Vec::new();
            for p in self.round(b, &[b.from, b.to], ROUND) {
                let near = some.iter().any(|s| far(s.0, p) < PART);
                if near || !self.at(x, p) || !self.at(y, p) {
                    continue;
                }
                some.extend(self.room(p).map(|side| (p, side)));
                if some.len() == 3 {
                    break;
                }
            }
            for (p, side) in some {
                let hop = Hop {
                    from: x.1,
                    to: y.1,
                    layers: (0, self.last),
                    out: p,
                    cost: CAP,
                    cap: Some(u32::MAX),
                };
                if let Some((way, long)) = self.better(b, &[(p, 30.0, hop)]) {
                    found.push(Fix {
                        net,
                        vias: Vec::new(),
                        cap: Some((p, side)),
                        way,
                        long,
                    });
                }
            }
        }
        best(found)
    }

    /// The side with room for a small capacitor at `p`.
    fn room(&self, p: P) -> Option<Side> {
        let r = PART;
        let me = [[-r, -r], [r, -r], [r, r], [-r, r]].map(|d| [p[0] + d[0], p[1] + d[1]]);
        [(Side::Top, 0), (Side::Bottom, self.last)]
            .into_iter()
            .find(|(side, l)| {
                self.spots.free(p, *l, PART)
                    && (self.parts.iter().flatten())
                        .filter(|o| o.0 == *side)
                        .filter(|o| (o.1.iter()).any(|q| far(*q, p) < 3000.0))
                        .all(|o| crate::drc::outline_gap(&me, &o.1) > 5.0)
            })
            .map(|s| s.0)
    }

    /// Vias for all of `breaks` that vias help, each counted with those
    /// before it, and how many of the breaks they help.
    pub fn all(mut self, breaks: &[&Break]) -> (Placed, usize) {
        let mut helped = 0;
        for b in breaks {
            if !self.new.is_empty() && self.better(b, &[]).is_some() {
                helped += 1;
                continue;
            }
            let Some(f) = self.fix(b).filter(|f| !f.vias.is_empty()) else {
                continue;
            };
            let mut all = true;
            for &p in &f.vias {
                all &= self.spots.take(p, f.net);
                if all {
                    self.new.push(self.via(p, f.net));
                }
            }
            helped += usize::from(all);
        }
        (self.spots.placed, helped)
    }
}

/// The fix of each of `breaks`, on all cores but one.
pub fn fixes(board: &Board, map: &Map, breaks: &[&Break]) -> Vec<Option<Fix>> {
    let fixer = Fixer::new(board, map);
    let some = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let look = || {
        let mut out = Vec::new();
        loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(b) = breaks.get(i) else { break out };
            out.extend(fixer.fix(b).map(|f| (i, f)));
        }
    };
    let mut out = vec![None; breaks.len()];
    std::thread::scope(|s| {
        let jobs: Vec<_> = (1..some.max(2)).map(|_| s.spawn(look)).collect();
        for (i, f) in jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()) {
            out[i] = Some(f);
        }
    });
    out
}

/// The vias of one fix.
pub fn place(board: &Board, fix: &Fix) -> Option<Placed> {
    let mut s = Spotter::new(board);
    (fix.vias.iter().all(|&p| s.take(p, fix.net))).then_some(s.placed)
}
