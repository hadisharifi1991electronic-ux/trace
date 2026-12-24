//! The way ahead: while a track is routed, a clear way from the cursor to
//! the far end of the connection is looked for in the background and drawn
//! as a ghost. G takes it. A pair goes as one wide track, and comes into its
//! far pads from the side that keeps its two tracks from crossing.

use crate::router::{Active, Router};
use eframe::egui;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use trace_core::autoroute::{copper_at, pair_way_on, routing_layers, way_on, Leg, PairRest, Rest};
use trace_core::route::Obstacles;
use trace_core::Board;

type P = [f64; 2];
/// Runs of points per layer, with a via between one and the next.
pub type Way = Vec<(u8, Vec<P>)>;

pub struct Found {
    /// A pair's is its centre line.
    pub way: Way,
    /// A pair with its two tracks carried on to the far pads.
    pub pair: Option<Active>,
}

/// Why no way was found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stuck {
    Blocked,
    /// There is one, but the far pads are the other way round.
    Swapped,
}

type Outcome = Result<Found, Stuck>;

/// What of the board a search needs, gathered once per net and far end.
struct Base {
    obstacles: Arc<Obstacles>,
    nets: Vec<u32>,
    /// The far end of each net.
    ends: Vec<P>,
    to_layers: Vec<u8>,
    layers: Vec<u8>,
    copper: u8,
    /// Centres and radii of the nets' vias and pads.
    own: Vec<(P, f64)>,
}

#[derive(Default)]
pub struct Ahead {
    base: Option<Base>,
    running: Option<(Rest, Receiver<Outcome>)>,
    done: Option<(Rest, Outcome)>,
}

/// Where the route stands: `None` when there is nothing to look for.
fn tip(r: &Router) -> Option<(u32, P)> {
    let a = r.active.as_ref()?;
    let idle = a.lands || a.hit.is_some() || a.shove.is_some() || a.lanes.len() > 2;
    (!idle).then_some((a.net?, a.tip()))
}

/// The far end of every net under way, given each net's own (`goal`): for
/// a pair, pads that belong together.
fn far_ends(board: &Board, nets: &[u32], goal: impl Fn(u32) -> Option<P>) -> Option<Vec<P>> {
    let to = goal(*nets.first()?)?;
    let near = |p: &P| (p[0] - to[0]).hypot(p[1] - to[1]);
    let mut out = vec![to];
    for &n in &nets[1..] {
        let pads = (board.geometry.pads.iter())
            .filter(|p| p.net == Some(n))
            .map(|p| [p.at.x.mil(), p.at.y.mil()]);
        let p = pads
            .chain(goal(n))
            .min_by(|a, b| near(a).total_cmp(&near(b)))?;
        // As far as a pair is landed by hand.
        if near(&p) > 400.0 {
            return None;
        }
        out.push(p);
    }
    Some(out)
}

impl Ahead {
    /// Looks on from the tip, when it moved and no search is running.
    /// `goal` gives the far end of a net.
    pub fn tick(
        &mut self,
        r: &mut Router,
        board: &Board,
        goal: impl Fn(u32) -> Option<P>,
        ctx: &egui::Context,
    ) {
        if let Some((rest, rx)) = self.running.take() {
            match rx.try_recv() {
                Ok(way) => self.done = Some((rest, way)),
                Err(TryRecvError::Empty) => self.running = Some((rest, rx)),
                Err(TryRecvError::Disconnected) => self.done = Some((rest, Err(Stuck::Blocked))),
            }
        }
        let nets: Vec<u32> = (r.active.iter())
            .flat_map(|a| a.lanes.iter().flatten().copied())
            .collect();
        let ends = far_ends(board, &nets, goal);
        let (Some((net, from)), Some(ends)) = (tip(r), ends) else {
            self.done = None;
            return;
        };
        if self.running.is_some() {
            return;
        }
        let obstacles = r.shared(board);
        let same =
            |b: &Base| b.nets == nets && b.ends == ends && Arc::ptr_eq(&b.obstacles, &obstacles);
        if !self.base.as_ref().is_some_and(same) {
            let copper = board.stackup.copper_layers().count().max(1) as u8;
            let mut layers = routing_layers(board);
            // A track may already run on a layer that is mostly plane.
            for l in copper_at(board, net, ends[0], &(0..copper).collect::<Vec<_>>()) {
                let track = |t: &trace_core::Track| {
                    t.net == Some(net) && t.layer == trace_core::LayerRef::Copper(l)
                };
                if !layers.contains(&l) && board.geometry.tracks.iter().any(track) {
                    layers.push(l);
                }
            }
            let g = &board.geometry;
            let ours = |n: Option<u32>| n.is_some_and(|n| nets.contains(&n));
            let vias = (g.vias.iter().filter(|v| ours(v.net)))
                .map(|v| ([v.at.x.mil(), v.at.y.mil()], v.diameter.mil() / 2.0));
            let pads = (g.pads.iter().filter(|p| ours(p.net))).map(|p| {
                let d = p.size_x.mil().hypot(p.size_y.mil());
                ([p.at.x.mil(), p.at.y.mil()], d / 2.0)
            });
            let mut to_layers = layers.clone();
            for (&n, &p) in nets.iter().zip(&ends) {
                to_layers = copper_at(board, n, p, &to_layers);
            }
            self.base = Some(Base {
                to_layers,
                layers,
                copper,
                own: vias.chain(pads).collect(),
                nets,
                ends,
                obstacles,
            });
        }
        let (Some(b), Some(a)) = (&self.base, &r.active) else {
            return;
        };
        if b.to_layers.is_empty() {
            self.done = None;
            return;
        }
        // What the nets' own rules ask, too.
        let clearance = (b.nets.iter()).fold(r.clearance, |c, &n| b.obstacles.net_gap(Some(n), c));
        // Two vias side by side take the room of the circle round them.
        let room = (a.lanes.len() == 2).then(|| a.pair_room(b.copper, r.width, r.via_d, clearance));
        let via = r.via_d + room.as_ref().map_or(0.0, |x| x.1);
        let pair = match &room {
            Some((half, _)) => {
                let (Some((side, out)), [p, q]) = (a.heading(), &b.ends[..]) else {
                    self.done = None;
                    return;
                };
                let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
                let l = dx.hypot(dy).max(1e-9);
                Some(PairRest {
                    partner: b.nets[1],
                    half: half.clone(),
                    out,
                    into: [side * dy / l, -side * dx / l],
                })
            }
            None => None,
        };
        let n = b.ends.len() as f64;
        let to = (b.ends.iter()).fold([0.0; 2], |s, p| [s[0] + p[0] / n, s[1] + p[1] / n]);
        let own = (b.own.iter()).map(|(p, d)| (*p, d + via / 2.0 + r.clearance));
        let placed = a
            .via_shapes()
            .map(|(p, d, _)| (p, (d + via) / 2.0 + r.clearance));
        let mut layers = b.layers.clone();
        if !layers.contains(&a.layer()) {
            layers.push(a.layer());
        }
        let rest = Rest {
            net,
            from,
            layer: a.layer(),
            to,
            to_layers: b.to_layers.clone(),
            layers,
            copper: b.copper,
            width: r.current_width(),
            clearance: r.clearance,
            via,
            keep: own.chain(placed).collect(),
            pair,
        };
        if self.done.as_ref().is_some_and(|d| d.0 == rest) {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (o, job, ctx) = (b.obstacles.clone(), rest.clone(), ctx.clone());
        let (ends, single) = (b.ends.clone(), r.width);
        let kind = r.through(b.copper);
        let active = room.map(|x| (a.clone(), x.1));
        std::thread::spawn(move || {
            let found = match active {
                Some((a, step)) => pair_on(&o, &job, single, clearance, |w, twist| {
                    a.carried_on(w, &ends, kind, [step, single, clearance], twist)
                }),
                None => (way_on(&o, &job))
                    .map(|way| Found { way, pair: None })
                    .ok_or(Stuck::Blocked),
            };
            let _ = tx.send(found);
            ctx.request_repaint();
        });
        self.running = Some((rest, rx));
    }

    /// The last way found, and whether it starts where the tip is now.
    pub fn shown(&self, r: &Router) -> Option<(&Found, bool)> {
        let (net, from) = tip(r)?;
        let (rest, way) = self.done.as_ref()?;
        let way = way.as_ref().ok().filter(|_| rest.net == net)?;
        Some((way, rest.from == from && self.running.is_none()))
    }

    /// Why there is no way from where the tip is now.
    pub fn stuck(&self, r: &Router) -> Option<Stuck> {
        let here = tip(r)?.1;
        let done = self.done.as_ref().filter(|d| d.0.from == here)?;
        done.1
            .as_ref()
            .err()
            .copied()
            .filter(|_| self.running.is_none())
    }

    /// The way from the tip, to be placed.
    pub fn take(&mut self, r: &Router) -> Option<Found> {
        let ready = self.shown(r).is_some_and(|s| s.1);
        self.done.take_if(|_| ready)?.1.ok()
    }
}

/// A pair's way with its tracks (`carry` lays them along a centre line);
/// where there is none, whether there would be with the far pads swapped.
fn pair_on(
    o: &Obstacles,
    job: &Rest,
    single: f64,
    clearance: f64,
    carry: impl Fn(&[Leg], Option<usize>) -> Option<Active>,
) -> Outcome {
    let lay = |w: &[Leg], twist| carry(w, twist).filter(|a| a.fits(o, single, clearance));
    let plain = pair_way_on(o, job, &|w| lay(w, None).is_some()).map(|way| Found {
        pair: lay(&way, None),
        way,
    });
    // What a way costs: its length, and 150 mil for each change of layer.
    let cost = |f: &Found| {
        let (l, vias) = size(&f.way);
        l + 150.0 * vias as f64
    };
    let direct = (job.to[0] - job.from[0]).hypot(job.to[1] - job.from[1]);
    // One that is not far out of the way is taken; a long way round to the
    // far side of the pads may lose to a swap.
    if plain
        .as_ref()
        .is_some_and(|f| size(&f.way).0 < 1.5 * direct + 100.0)
    {
        return plain.ok_or(Stuck::Blocked);
    }
    // The far pads the other way round: the tracks swap at a layer change.
    let mut other = job.clone();
    if let Some(p) = &mut other.pair {
        p.into = p.into.map(|x| -x);
    }
    let swapped = |w: &[Leg]| {
        (1..w.len()).find_map(|k| {
            slides(w, k).find_map(|way| {
                let pair = lay(&way, Some(k))?;
                Some(Found {
                    way,
                    pair: Some(pair),
                })
            })
        })
    };
    if let Some(way) = pair_way_on(o, &other, &|w| swapped(w).is_some()) {
        let swap = swapped(&way);
        let best = swap.into_iter().chain(plain);
        return (best.min_by(|a, b| cost(a).total_cmp(&cost(b)))).ok_or(Stuck::Blocked);
    }
    if let Some(f) = plain {
        return Ok(f);
    }
    Err(match pair_way_on(o, &other, &|_| true) {
        Some(_) => Stuck::Swapped,
        None => Stuck::Blocked,
    })
}

/// `way` with its layer change `k` where it is, then moved step by step
/// along the runs on either side of it, the nearest first.
fn slides(way: &[Leg], k: usize) -> impl Iterator<Item = Way> + '_ {
    let moved = move |back: bool, mut by: f64| {
        let mut w = way.to_vec();
        let (from, to) = if back { (k - 1, k) } else { (k, k - 1) };
        // The run given up, from the via on, and the one that takes it.
        let mut give = std::mem::take(&mut w[from].1);
        let mut take = std::mem::take(&mut w[to].1);
        if back {
            give.reverse();
            take.reverse();
        }
        for i in 0..give.len().saturating_sub(1) {
            let (a, b) = (give[i], give[i + 1]);
            let l = (b[0] - a[0]).hypot(b[1] - a[1]);
            if by >= l {
                by -= l;
                continue;
            }
            let t = by / l;
            let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            take.extend(give[1..=i].iter().chain([&p]));
            give.drain(..=i);
            give.insert(0, p);
            if back {
                give.reverse();
                take.reverse();
            }
            (w[from].1, w[to].1) = (give, take);
            return Some(w);
        }
        None
    };
    let steps = (1..=40).flat_map(|n| [true, false].map(|back| (back, 15.0 * n as f64)));
    std::iter::once(way.to_vec()).chain(steps.filter_map(move |(back, by)| moved(back, by)))
}

/// Its length, mil, and how many vias it has.
pub fn size(way: &Way) -> (f64, usize) {
    let run = |r: &Vec<P>| -> f64 {
        (r.windows(2))
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum()
    };
    (
        way.iter().map(|w| run(&w.1)).sum(),
        way.len().saturating_sub(1),
    )
}
