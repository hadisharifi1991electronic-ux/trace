//! Interactive routing: click on copper to start, click to fix corners,
//! V for a via to the next layer, and the route ends on copper of its own
//! net or with Enter. Shift+Space cycles the corner style and Space flips
//! the bend, as in Altium. Starting on a net of a differential pair routes
//! both nets together along a centre line at the pair's width and gap.
//! Ctrl+click on several pads gathers a bus: its nets are routed side by
//! side, in the order of their pads, at the track width and the bus gap.
//! Copper of other nets keeps its clearance; a route that would break it is
//! drawn red and is not placed.

use std::sync::Arc as Shared;
use trace_core::bus;
use trace_core::edit::{Edit, History};
use trace_core::push::{self, Pushed, Pusher};
use trace_core::route::{self, Corner, Hit, Obstacles, Piece, TuneShape, ViaKind, P};
use trace_core::walk::{self, Ask};
use trace_core::{Arc, Board, LayerRef, Length, Point, Track, Via};

/// One run of track on one layer; runs are joined by vias. Each click adds
/// a group of centre-line pieces, so Backspace takes back a click at a time.
#[derive(Clone)]
struct Run {
    layer: u8,
    start: P,
    clicks: Vec<Vec<Piece>>,
    /// Pairs and buses: where each lane's track starts (pads or vias), in
    /// lane order, and where they end when vias closed the run.
    from: Option<Vec<P>>,
    to: Option<Vec<P>>,
}

impl Run {
    fn end(&self) -> P {
        self.clicks
            .iter()
            .rev()
            .find_map(|c| c.last())
            .map(|p| p.end())
            .unwrap_or(self.start)
    }
}

/// Width and gap of a pair on each copper layer, and the partner net.
#[derive(Clone)]
pub struct PairInfo {
    pub name: String,
    pub partner: Option<u32>,
    /// (width, gap) per copper layer.
    pub sizes: Vec<(f64, f64)>,
}

/// What the route does with copper of other nets in its way, cycled with
/// Shift+R as in Altium.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Finds a way round it; nothing moves.
    Walkaround,
    /// Pushes tracks and vias aside, and what they run into after them,
    /// along the route as drawn; stops at what cannot move (pads).
    Push,
    /// Goes round what cannot move, hugging it, and pushes tracks and vias
    /// aside; walks round everything when the push cannot be done.
    HugPush,
    /// Stops: the route turns red and is not placed.
    Stop,
}

impl Mode {
    pub fn next(self) -> Self {
        match self {
            Mode::Walkaround => Mode::Push,
            Mode::Push => Mode::HugPush,
            Mode::HugPush => Mode::Stop,
            Mode::Stop => Mode::Walkaround,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Mode::Walkaround => "Walkaround",
            Mode::Push => "Push obstacles",
            Mode::HugPush => "Hug and push",
            Mode::Stop => "Stop at obstacle",
        }
    }
    pub fn pushes(self) -> bool {
        matches!(self, Mode::Push | Mode::HugPush)
    }
    pub const ALL: [Mode; 4] = [Mode::Walkaround, Mode::Push, Mode::HugPush, Mode::Stop];
}

#[derive(Clone)]
pub struct Active {
    pub net: Option<u32>,
    pub pair: Option<PairInfo>,
    /// Every net routed, in lane order across the route: one, the two of a
    /// pair, or a bus.
    pub lanes: Vec<Option<u32>>,
    /// A bus: the gap between neighbouring tracks.
    pub bus_gap: Option<f64>,
    runs: Vec<Run>,
    /// Vias placed so far, with their nets and kinds.
    vias: Vec<(P, Option<u32>, ViaKind)>,
    /// How many vias each layer change placed, so Backspace takes back
    /// a whole stack.
    via_groups: Vec<usize>,
    /// Centre-line pieces from the last fixed point to the cursor.
    pub preview: Vec<Piece>,
    /// The preview ends on copper of the route's own net (for a pair: on
    /// the pair's pads, the routed net's first).
    pub lands: bool,
    landing: Option<Vec<P>>,
    pub hit: Option<Hit>,
    /// Tracks and vias the preview pushes aside, shown moved and placed
    /// with the next click.
    pub shove: Option<Pushed>,
    /// The bends that swap a pair's tracks at a change of layer.
    twist: Vec<(u8, Option<u32>, P, P)>,
}

/// A piece of copper the route will place.
pub struct Placed {
    pub layer: u8,
    pub net: Option<u32>,
    pub piece: Piece,
    pub width: f64,
    /// Part of the run still following the cursor.
    pub live: bool,
}

impl Active {
    pub fn layer(&self) -> u8 {
        self.runs.last().map(|r| r.layer).unwrap_or(0)
    }
    /// Where the route began.
    pub fn first_point(&self) -> P {
        self.runs.first().map_or([0.0; 2], |r| r.start)
    }
    /// Where the route has come to, the preview included.
    pub fn tip(&self) -> P {
        (self.preview.last()).map_or_else(|| self.last_point(), |p| p.end())
    }
    /// The last corner before the tip.
    pub fn bend(&self) -> P {
        match self.preview.as_slice() {
            [.., p, _] => p.end(),
            _ => self.last_point(),
        }
    }
    pub fn last_point(&self) -> P {
        self.runs.last().map(|r| r.end()).unwrap_or([0.0, 0.0])
    }
    pub fn via_points(&self) -> impl Iterator<Item = P> + '_ {
        self.vias.iter().map(|v| v.0)
    }
    /// Each via placed so far: centre, pad and drill diameter.
    pub fn via_shapes(&self) -> impl Iterator<Item = (P, f64, f64)> + '_ {
        self.vias.iter().map(|v| (v.0, v.2.diameter, v.2.hole))
    }
    fn fix_preview(&mut self) {
        let preview = std::mem::take(&mut self.preview);
        if !preview.is_empty() {
            self.runs.last_mut().unwrap().clicks.push(preview);
        }
    }
    fn size(&self, layer: u8, single: f64) -> (f64, f64) {
        match (&self.pair, self.bus_gap) {
            (Some(p), _) => p
                .sizes
                .get(layer as usize)
                .copied()
                .unwrap_or((single, single)),
            (None, Some(gap)) => (single, gap),
            (None, None) => (single, 0.0),
        }
    }

    /// A bus of more than two nets (whose lanes fan in at 45°).
    pub fn is_bus(&self) -> bool {
        self.lanes.len() > 2
    }

    /// Half the width of everything routed along the centre line.
    fn half_width(&self, layer: u8, single: f64) -> f64 {
        let (w, gap) = self.size(layer, single);
        (self.lanes.len().max(1) as f64 - 1.0) / 2.0 * (w + gap) + w / 2.0
    }

    /// For a pair under way: which way round its lanes go, and the way it
    /// runs at the tip.
    pub fn heading(&self) -> Option<(f64, P)> {
        let run = self.runs.last()?;
        let from = run.from.as_ref()?;
        let mut centre: Vec<Piece> = run.clicks.iter().flatten().copied().collect();
        centre.extend(self.preview.iter().copied());
        let (a, b) = (centre.iter().rev())
            .find(|p| p.length() > 1e-6)
            .and_then(|p| p.chords().last().copied())?;
        let l = (b[0] - a[0]).hypot(b[1] - a[1]);
        let side = bus::side(&centre, run.start, from);
        (l > 1e-9).then(|| (side, [(b[0] - a[0]) / l, (b[1] - a[1]) / l]))
    }

    /// Half the width of the pair on each of `n` layers, and how far apart
    /// its vias go.
    pub fn pair_room(&self, n: u8, single: f64, via: f64, clearance: f64) -> (Vec<f64>, f64) {
        let sizes = (0..n).map(|l| self.size(l, single));
        // A track is to keep off the other net's via as well.
        let step = sizes.fold(via + clearance, |s, (w, g)| {
            s.max(w + g).max(via + 2.0 * clearance - g + 0.1)
        });
        ((0..n).map(|l| self.half_width(l, single)).collect(), step)
    }

    /// The pair carried on along `way`, the centre line from the tip to
    /// midway between its far pads `ends`, with two vias `step` apart at
    /// each change of layer. At change `twist`, run straight through, the
    /// vias stand one behind the other and the tracks swap sides.
    pub fn carried_on(
        &self,
        way: &[(u8, Vec<P>)],
        ends: &[P],
        via: ViaKind,
        [step, single, clearance]: [f64; 3],
        twist: Option<usize>,
    ) -> Option<Active> {
        let (mut side, mut along) = self.heading()?;
        let mut a = self.clone();
        a.shove = None;
        a.fix_preview();
        let dir = |p: P, q: P| {
            let l = (q[0] - p[0]).hypot(q[1] - p[1]).max(1e-9);
            [(q[0] - p[0]) / l, (q[1] - p[1]) / l]
        };
        let mut skip = None;
        for (k, (layer, run)) in way.iter().enumerate() {
            let mut run = run.clone();
            if let Some(p) = skip.take() {
                run[0] = p;
            }
            // Room for the bends into a twist at the end of this run.
            let twisted = twist.filter(|t| *t == k + 1 && k + 1 < way.len());
            let swap = match twisted {
                Some(_) => {
                    let n = run.len();
                    let (from, at) = (run[n.checked_sub(2)?], run[n - 1]);
                    let next = way[k + 1].1.get(1)?;
                    let (d, o) = (dir(from, at), dir(at, *next));
                    if d[0] * o[0] + d[1] * o[1] < 0.9999 {
                        return None;
                    }
                    let layers = [*layer, way[k + 1].0];
                    let sizes = layers.map(|l| a.size(l, single));
                    let t = Twist::new(sizes, via.diameter, clearance);
                    let far = |p: P, q: P| (p[0] - q[0]).hypot(p[1] - q[1]);
                    if far(from, at) < t.reach[0] || far(at, *next) < t.reach[1] {
                        return None;
                    }
                    let on = move |x: f64, y: f64| {
                        [at[0] + d[0] * x - d[1] * y, at[1] + d[1] * x + d[0] * y]
                    };
                    let back = t.reach[0];
                    run[n - 1] = [at[0] - d[0] * back, at[1] - d[1] * back];
                    Some((t, layers, on))
                }
                None => None,
            };
            let run = &run;
            let came = along;
            if let [.., p, q] = run[..] {
                along = dir(p, q);
            }
            if k > 0 && twist != Some(k) {
                let (at, i) = (run[0], came);
                let o = dir(at, *run.get(1)?);
                // The row lies evenly across the way in and the way out.
                let d = dir([0.0; 2], [i[0] + o[0], i[1] + o[1]]);
                let spots: Vec<P> = (0..a.lanes.len())
                    .map(|j| side * bus::slot(j, a.lanes.len()) * step)
                    .map(|s| [at[0] - d[1] * s, at[1] + d[0] * s])
                    .collect();
                for (&p, &net) in spots.iter().zip(&a.lanes) {
                    a.vias.push((p, net, via));
                }
                a.via_groups.push(spots.len());
                a.runs.last_mut()?.to = Some(spots.clone());
                a.runs.push(Run {
                    layer: *layer,
                    start: at,
                    clicks: Vec::new(),
                    from: Some(spots),
                    to: None,
                });
            }
            let lines = run.windows(2).map(|w| Piece::Line(w[0], w[1])).collect();
            a.runs.last_mut()?.clicks.push(lines);
            if let Some((t, layers, on)) = swap {
                let s = side * bus::slot(0, 2).signum();
                let mut starts = Vec::new();
                for (i, l) in layers.into_iter().enumerate() {
                    let lanes = t.lanes(i, s).map(|v| v.map(|[x, y]| on(x, y)));
                    for (pts, &net) in lanes.iter().zip(&a.lanes) {
                        for w in pts.windows(2) {
                            a.twist.push((l, net, w[0], w[1]));
                        }
                    }
                    starts.push(lanes.map(|v| v[0]).to_vec());
                }
                a.runs.last_mut()?.to = Some(starts.swap_remove(0));
                for (x, &net) in [t.apart / 2.0, -t.apart / 2.0].iter().zip(&a.lanes) {
                    a.vias.push((on(*x, 0.0), net, via));
                }
                a.via_groups.push(2);
                let start = on(t.reach[1], 0.0);
                skip = Some(start);
                side = -side;
                a.runs.push(Run {
                    layer: way[k + 1].0,
                    start,
                    clicks: Vec::new(),
                    from: starts.pop(),
                    to: None,
                });
            }
        }
        a.runs.last_mut()?.to = Some(ends.to_vec());
        Some(a)
    }

    /// Whether a pair's copper keeps clear of the board's, and its two nets
    /// of each other.
    pub fn fits(&self, o: &Obstacles, single: f64, clearance: f64) -> bool {
        let all: Vec<_> = (self.layout(single).iter())
            .flat_map(|p| {
                let (l, w, n) = (p.layer, p.width / 2.0, p.net);
                (p.piece.chords().into_iter()).map(move |(a, b)| (l, a, b, w, n))
            })
            .collect();
        let near = |l: u8| clearance.min(self.size(l, single).1) - 0.1;
        all.iter().enumerate().all(|(i, &(l, a, b, r, n))| {
            let own = [n];
            let mut ok = o
                .check_pair_track(l, a, b, 2.0 * r, &self.lanes, clearance)
                .is_none();
            // The partner's pads and other copper on the board.
            o.hits(Some(l), a, b, r, &own, clearance, &mut |_, m, gap| {
                ok &= !(self.lanes.contains(&m) && gap < near(l));
            });
            ok && (all[i + 1..].iter())
                .filter(|q| q.0 == l && q.4 != n)
                .all(|q| route::seg_seg(a, b, q.1, q.2) - r - q.3 >= near(l))
                && (self.vias.iter().filter(|v| v.1 != n)).all(|v| {
                    route::point_seg(v.0, a, b) - r - v.2.diameter / 2.0 >= clearance - 0.1
                })
        }) && (self.vias.iter()).all(|(p, _, k)| {
            o.check_span_via(*p, k.diameter, &self.lanes, clearance, k.from, k.to)
                .is_none()
        })
    }

    /// Every piece of copper the route would place now, including the part
    /// that follows the cursor.
    pub fn layout(&self, single: f64) -> Vec<Placed> {
        let mut out = Vec::new();
        let last = self.runs.len() - 1;
        for (ri, run) in self.runs.iter().enumerate() {
            let live = ri == last;
            let mut centre: Vec<Piece> = run.clicks.iter().flatten().copied().collect();
            let mut to = run.to.clone();
            if live {
                centre.extend(self.preview.iter().copied());
                if to.is_none() && self.lands {
                    to = self.landing.clone();
                }
            }
            let (w, gap) = self.size(run.layer, single);
            let mut push = |net: Option<u32>, piece: Piece| {
                if piece.length() > 1e-6 {
                    out.push(Placed {
                        layer: run.layer,
                        net,
                        piece,
                        width: w,
                        live,
                    });
                }
            };
            match &run.from {
                Some(from) if self.lanes.len() >= 2 && from.len() == self.lanes.len() => {
                    if centre.is_empty() {
                        continue;
                    }
                    let n = self.lanes.len();
                    let side = bus::side(&centre, run.start, from);
                    for (i, &net) in self.lanes.iter().enumerate() {
                        let k = side * bus::slot(i, n) * (w + gap);
                        let t = to.as_ref().and_then(|t| t.get(i).copied());
                        for p in bus::lane(&centre, k, from[i], t, true) {
                            push(net, p);
                        }
                    }
                }
                _ => {
                    for p in centre {
                        push(self.net, p);
                    }
                }
            }
        }
        out.extend(self.twist.iter().map(|&(layer, net, a, b)| Placed {
            layer,
            net,
            piece: Piece::Line(a, b),
            width: self.size(layer, single).0,
            live: true,
        }));
        out
    }
}

/// How a pair's tracks swap sides where it changes layer: the vias stand in
/// line, the first net's ahead. Before them the first track passes the
/// second's via on its own side; after them the second passes the first's
/// on that same side, and comes out there.
struct Twist {
    /// Between the via centres.
    apart: f64,
    /// Per layer: the pair's pitch, and how far a track's middle keeps from
    /// the other net's via.
    sizes: [(f64, f64); 2],
    /// Per layer: from the middle to where the lanes run as ever.
    reach: [f64; 2],
}

impl Twist {
    fn new(sizes: [(f64, f64); 2], via: f64, clearance: f64) -> Twist {
        let r2 = std::f64::consts::SQRT_2;
        let sizes = sizes.map(|(w, g)| (w + g, via / 2.0 + clearance + w / 2.0 + 0.1));
        let off = sizes[0].1.max(sizes[1].1);
        let apart = (via + clearance).max(r2 * off);
        Twist {
            apart,
            sizes,
            reach: sizes.map(|(p, off)| apart / 2.0 + (r2 * off).max(p) - p / 2.0),
        }
    }

    /// Both nets' bends on the first (`i` 0) or second layer, from where
    /// their lanes end to their vias: along and across the pair. `s` is the
    /// side the first net comes in on.
    fn lanes(&self, i: usize, s: f64) -> [[P; 4]; 2] {
        let (p, off) = self.sizes[i];
        let (h, t) = (self.apart / 2.0, self.reach[i]);
        let r = off * (std::f64::consts::SQRT_2 - 1.0);
        let x = if i == 0 { 1.0 } else { -1.0 };
        let far = [[-t, p / 2.0], [-h - r, off], [h - off, off], [h, 0.0]];
        let near = [
            [-t, -p / 2.0],
            [-h - p / 2.0, -p / 2.0],
            [-h, 0.0],
            [-h, 0.0],
        ];
        let [far, near] = [far, near].map(|v| v.map(|q| [x * q[0], s * q[1]]));
        if i == 0 {
            [far, near]
        } else {
            [near, far]
        }
    }
}

/// What interactive tuning adds length to, as Altium's three tuning
/// tools: one net, both legs of a pair together, or a pair's shorter leg
/// alone to remove its skew.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TuneMode {
    #[default]
    Single,
    Pair,
    Phase,
}

impl TuneMode {
    pub const ALL: [TuneMode; 3] = [TuneMode::Single, TuneMode::Pair, TuneMode::Phase];
    pub fn label(self) -> &'static str {
        match self {
            TuneMode::Single => "Net length",
            TuneMode::Pair => "Pair length",
            TuneMode::Phase => "Pair phase (skew)",
        }
    }
    pub fn tip(self) -> &'static str {
        match self {
            TuneMode::Single => "Meanders on one net to bring it to its target length",
            TuneMode::Pair => {
                "Both legs of a differential pair meander together, at their gap, to bring \
                 the pair's mean length to its target"
            }
            TuneMode::Phase => {
                "Small bumps on the shorter leg of a pair, on the side away from its partner, \
                 to bring the skew between the legs to zero. Point near where the skew comes from"
            }
        }
    }
}

/// Length tuning settings and the meander following the cursor.
pub struct Tune {
    /// Length to reach, mil; `None` takes it from the Constraint Manager.
    pub target: Option<f64>,
    pub amp: f64,
    pub space: f64,
    /// Height of phase tuning bumps; 0 is 3 × the track width.
    pub phase_amp: f64,
    pub flip: bool,
    /// Bump run and bends (always mitered or arcs).
    pub style: TuneShape,
    pub mode: TuneMode,
    pub preview: Option<TunePreview>,
}

/// The live readout of the tuning under the cursor: a length against its
/// target (net or pair mean), or a pair's skew.
pub struct Gauge {
    /// Net or pair name.
    pub title: String,
    /// Length (or, phase tuning, |skew|) now and with the bumps placed.
    pub before: f64,
    pub after: f64,
    /// Length aimed at (0 for skew).
    pub goal: f64,
    /// How far from the goal still passes.
    pub tol: f64,
    /// Pair skew now and after (positive minus negative), and its limit.
    pub skew: Option<(f64, f64)>,
    pub max_skew: Option<f64>,
    pub phase: bool,
}

impl Gauge {
    /// How far the tuning has got: 1 at the goal.
    pub fn progress(&self) -> f64 {
        if self.phase {
            let s0 = self.before.abs().max(1e-9);
            (1.0 - self.after.abs() / s0).clamp(0.0, 1.0)
        } else if self.goal > 0.0 {
            (self.after / self.goal).clamp(0.0, 1.2)
        } else {
            0.0
        }
    }
    /// Within tolerance once the bumps are placed.
    pub fn ok(&self) -> bool {
        let len_ok = if self.phase {
            self.after.abs() <= self.tol.max(0.5)
        } else {
            (self.after - self.goal).abs() <= self.tol.max(0.5)
        };
        let skew_ok = match (self.skew, self.max_skew) {
            (Some((_, s)), Some(m)) => s.abs() <= m,
            _ => true,
        };
        len_ok && skew_ok
    }
    pub fn text(&self) -> String {
        let mut s = if self.phase {
            format!(
                "{}  skew {:.1} to {:.1} mil",
                self.title,
                self.before,
                self.after + 0.0
            )
        } else {
            format!(
                "{}  {:.1} to {:.1} / {:.1} mil",
                self.title, self.before, self.after, self.goal
            )
        };
        if !self.phase && self.tol > 0.0 {
            s.push_str(&format!(" ±{:.1}", self.tol));
        }
        if let (Some((a, b)), false) = (self.skew, self.phase) {
            s.push_str(&format!("  skew {a:.1} to {:.1}", b + 0.0));
        }
        if let Some(m) = self.max_skew {
            s.push_str(&format!(" (max {m:.1})"));
        }
        s
    }
}

pub struct TunePreview {
    pub layer: u8,
    pub net: u32,
    pub width: f64,
    /// Tracks and arcs replaced and the pieces that take their place.
    pub swaps: bus::Swaps,
    pub added: f64,
    pub length: f64,
    pub target: f64,
    pub why: String,
    pub hit: Option<Hit>,
    pub gauge: Gauge,
}

impl TunePreview {
    /// Removes the tracks and arcs and puts the bumps in their place.
    pub fn edits(&self, board: &Board) -> Vec<Edit> {
        let g = &board.geometry;
        if self.swaps.iter().any(|(o, _)| match *o {
            bus::Old::Track(i) => i >= g.tracks.len(),
            bus::Old::Arc(i) => i >= g.arcs.len(),
        }) {
            return Vec::new();
        }
        bus::swap_edits(board, &self.swaps)
    }
}

pub struct Router {
    pub tune: Tune,
    pub width: f64,
    /// Size of the through via.
    pub via_d: f64,
    pub via_hole: f64,
    /// Blind, buried and micro vias the router may use (not the through
    /// via), with their sizes.
    pub kinds: Vec<ViaKind>,
    /// The via to place at a layer change: `None` picks the narrowest
    /// via or stack that joins the two layers; `Some(i)` is `kinds[i]`,
    /// or the through via past the end of `kinds`.
    pub via_choice: Option<usize>,
    pub clearance: f64,
    pub corner: Corner,
    /// Space: which run of a corner comes first.
    pub flip: bool,
    /// Round corners as a fraction of the largest that fits (, and .).
    pub arc: f64,
    /// Route both nets of a differential pair together.
    pub pairs: bool,
    /// Gap between neighbouring tracks of a bus.
    pub bus_gap: f64,
    /// Bus starts gathered with Ctrl+click (pad or track end, net), before
    /// the bus is routed.
    pub bus: Vec<(P, u32)>,
    /// The nets of the bus placed last, for matching their lengths.
    pub last_bus: Vec<u32>,
    pub active: Option<Active>,
    pub history: History,
    pub message: Option<String>,
    obstacles: Option<Shared<Obstacles>>,
    pub mode: Mode,
    /// Edits that push tracks aside, fixed by a click before the route is
    /// placed; the app applies them as their own step.
    pub shoved: Option<Vec<Edit>>,
    /// What the last update was worked out for; the same again (the
    /// cursor still) needs no new search.
    seen: Option<String>,
    /// Each route starts at its net's width, clearance and via from the
    /// design rules (as Altium does); off keeps the sizes typed here.
    pub rule_sizes: bool,
    /// The rules the sizes of the route under way came from.
    pub rule_note: Option<String>,
    /// The width typed, and the one taken from a net's copper in its place.
    picked: Option<(f64, f64)>,
}

/// The width of `net` where a route starts at `at`, or else the width most
/// of its length has on `layer`.
fn net_width(board: &Board, net: u32, layer: u8, at: P) -> Option<f64> {
    let mut most: Vec<(f64, f64)> = Vec::new();
    for t in &board.geometry.tracks {
        if t.net != Some(net) || t.layer != trace_core::LayerRef::Copper(layer) || t.text {
            continue;
        }
        let w = t.width.mil();
        let near = |p: trace_core::Point| (p.x.mil() - at[0]).hypot(p.y.mil() - at[1]) < 0.5 * w;
        if near(t.start) || near(t.end) {
            return Some(w);
        }
        let l = (t.end.x.mil() - t.start.x.mil()).hypot(t.end.y.mil() - t.start.y.mil());
        match most.iter_mut().find(|m| (m.0 - w).abs() < 0.01) {
            Some(m) => m.1 += l,
            None => most.push((w, l)),
        }
    }
    (most.into_iter().max_by(|a, b| a.1.total_cmp(&b.1))).map(|m| m.0)
}

impl Router {
    pub fn new() -> Self {
        Router {
            tune: Tune {
                target: None,
                amp: 40.0,
                space: 0.0,
                phase_amp: 0.0,
                flip: false,
                style: TuneShape::default(),
                mode: TuneMode::Single,
                preview: None,
            },
            width: route::DEFAULT_WIDTH,
            via_d: 20.0,
            via_hole: 10.0,
            kinds: Vec::new(),
            via_choice: None,
            clearance: route::DEFAULT_CLEARANCE,
            corner: Corner::Line45,
            flip: false,
            arc: 1.0,
            pairs: true,
            bus_gap: route::DEFAULT_CLEARANCE,
            bus: Vec::new(),
            last_bus: Vec::new(),
            active: None,
            history: History::default(),
            message: None,
            obstacles: None,
            mode: Mode::Walkaround,
            shoved: None,
            seen: None,
            rule_sizes: true,
            rule_note: None,
            picked: None,
        }
    }

    /// New board: sizes from its rules and vias, empty history. The corner
    /// style is kept.
    pub fn load(&mut self, board: &Board) {
        let (corner, arc, pairs, mode, rs) = (
            self.corner,
            self.arc,
            self.pairs,
            self.mode,
            self.rule_sizes,
        );
        *self = Router::new();
        (
            self.corner,
            self.arc,
            self.pairs,
            self.mode,
            self.rule_sizes,
        ) = (corner, arc, pairs, mode, rs);
        self.width = route::board_width(board);
        self.clearance = route::board_clearance(board);
        self.bus_gap = self.clearance;
        let n = board.stackup.copper_layers().count().max(1) as u8;
        let kinds = route::via_kinds(board);
        match kinds.iter().find(|k| k.from == 0 && k.to >= n - 1) {
            Some(t) => (self.via_d, self.via_hole) = (t.diameter, t.hole),
            None => (self.via_d, self.via_hole) = route::common_via(board),
        }
        self.kinds = kinds
            .into_iter()
            .filter(|k| !(k.from == 0 && k.to >= n - 1))
            .collect();
    }

    /// Takes the width, clearance and via the design rules give `net` on
    /// `layer`, when sizes follow the rules. Returns what was taken.
    /// With no rule for its width, the route is as wide as the net already
    /// is where it starts at `at`, or else most of the net on this layer.
    pub fn take_rules(&mut self, board: &Board, net: u32, layer: u8, at: P) -> Option<String> {
        self.rule_note = None;
        // A width taken from another net's copper does not stay.
        if let Some((typed, taken)) = self.picked.take() {
            if self.width == taken {
                self.width = typed;
            }
        }
        if !self.rule_sizes {
            return None;
        }
        let s = trace_core::rules::Resolver::new(board).sizes(net, layer);
        let mut said = Vec::new();
        if let Some(([_, pref, _], name)) = &s.width {
            self.width = *pref;
            said.push(format!("width {pref:.2} mil ({name})"));
        } else if let Some(w) = net_width(board, net, layer, at) {
            self.picked = Some((self.width, w));
            self.width = w;
            said.push(format!("width {w:.2} mil (as the net is)"));
        }
        if let Some((gap, name)) = &s.clearance {
            self.clearance = *gap;
            said.push(format!("clearance {gap:.2} mil ({name})"));
        }
        if let Some(((d, h), name)) = &s.via {
            (self.via_d, self.via_hole) = (*d, *h);
            said.push(format!("via {d:.1}/{h:.1} mil ({name})"));
        }
        if said.is_empty() {
            return None;
        }
        self.obstacles = None;
        let note = format!("Sizes: {}", said.join(", "));
        self.rule_note = Some(note.clone());
        Some(note)
    }

    /// The through via on a board of `n` copper layers, at its set size.
    pub fn through(&self, n: u8) -> ViaKind {
        ViaKind {
            from: 0,
            to: n.saturating_sub(1),
            diameter: self.via_d,
            hole: self.via_hole,
        }
    }

    /// The vias a change from layer `a` to `b` places at one spot, or why
    /// none can.
    pub fn via_stack(&self, n: u8, a: u8, b: u8) -> Result<Vec<ViaKind>, String> {
        let through = self.through(n);
        match self.via_choice {
            Some(i) => {
                let k = self.kinds.get(i).copied().unwrap_or(through);
                if k.spans(a) && k.spans(b) {
                    Ok(vec![k])
                } else {
                    Err(format!(
                        "The chosen via joins L{} to L{}, not L{} to L{}: pick another via or Auto",
                        k.from + 1,
                        k.to + 1,
                        a + 1,
                        b + 1
                    ))
                }
            }
            None => {
                let mut all = self.kinds.clone();
                all.push(through);
                let chain = route::via_chain(&all, a, b);
                if chain.is_empty() {
                    Err(format!("No via joins L{} to L{}", a + 1, b + 1))
                } else {
                    Ok(chain)
                }
            }
        }
    }

    /// The board changed; obstacles are rebuilt on next use.
    pub fn board_changed(&mut self) {
        self.obstacles = None;
        self.seen = None;
    }

    pub fn obstacles(&mut self, board: &Board) -> &Obstacles {
        (self.obstacles).get_or_insert_with(|| Shared::new(Obstacles::with_rules(board)))
    }

    /// The same, to hand to a search in the background.
    pub fn shared(&mut self, board: &Board) -> Shared<Obstacles> {
        let new = || Shared::new(Obstacles::with_rules(board));
        self.obstacles.get_or_insert_with(new).clone()
    }

    /// Goes on along `way` from the tip and ends the route there. Returns
    /// the edits that place it all.
    pub fn go_on(&mut self, board: &Board, found: &crate::ahead::Found) -> Option<Vec<Edit>> {
        self.seen = None;
        if let Some(p) = &found.pair {
            self.active = Some(p.clone());
            return self.finish(board);
        }
        let way = &found.way;
        let n = board.stackup.copper_layers().count().max(1) as u8;
        let via = self.through(n);
        let a = self.active.as_mut()?;
        a.fix_preview();
        for (k, (layer, run)) in way.iter().enumerate() {
            if k > 0 {
                a.vias.push((run[0], a.net, via));
                a.via_groups.push(1);
                a.runs.push(Run {
                    layer: *layer,
                    start: run[0],
                    clicks: Vec::new(),
                    from: None,
                    to: None,
                });
            }
            let lines = run.windows(2).map(|w| Piece::Line(w[0], w[1])).collect();
            a.runs.last_mut()?.clicks.push(lines);
        }
        self.finish(board)
    }

    /// Starts a route at `at`. For a pair, `partner_pad` is where the
    /// partner's track starts.
    pub fn start(&mut self, at: P, net: Option<u32>, layer: u8, pair: Option<(PairInfo, P)>) {
        self.seen = None;
        self.message = None;
        self.bus.clear();
        let (pair, from, start) = match pair {
            Some((info, b)) => (
                Some(info),
                Some(vec![at, b]),
                [(at[0] + b[0]) / 2.0, (at[1] + b[1]) / 2.0],
            ),
            None => (None, None, at),
        };
        let lanes = match &pair {
            Some(p) => vec![net, p.partner],
            None => vec![net],
        };
        self.begin(net, pair, lanes, None, layer, start, from);
    }

    /// Adds a bus start (Ctrl+click), or takes it back when its net is
    /// already in the bus. Returns how many nets the bus has.
    pub fn pick_bus(&mut self, at: P, net: u32) -> usize {
        self.seen = None;
        match self.bus.iter().position(|b| b.1 == net) {
            Some(i) => {
                self.bus.remove(i);
            }
            None => self.bus.push((at, net)),
        }
        self.bus.len()
    }

    /// Starts routing the gathered bus on `layer`; false when fewer than
    /// two nets were gathered.
    pub fn start_bus(&mut self, layer: u8) -> bool {
        if self.bus.len() < 2 {
            return false;
        }
        self.seen = None;
        self.message = None;
        let mut starts = std::mem::take(&mut self.bus);
        bus::order(&mut starts);
        let n = starts.len() as f64;
        let start = starts
            .iter()
            .fold([0.0, 0.0], |s, (p, _)| [s[0] + p[0] / n, s[1] + p[1] / n]);
        let lanes: Vec<Option<u32>> = starts.iter().map(|s| Some(s.1)).collect();
        let from = starts.iter().map(|s| s.0).collect();
        self.begin(
            lanes[0],
            None,
            lanes,
            Some(self.bus_gap),
            layer,
            start,
            Some(from),
        );
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn begin(
        &mut self,
        net: Option<u32>,
        pair: Option<PairInfo>,
        lanes: Vec<Option<u32>>,
        bus_gap: Option<f64>,
        layer: u8,
        start: P,
        from: Option<Vec<P>>,
    ) {
        self.active = Some(Active {
            net,
            pair,
            lanes,
            bus_gap,
            runs: vec![Run {
                layer,
                start,
                clicks: Vec::new(),
                from,
                to: None,
            }],
            vias: Vec::new(),
            via_groups: Vec::new(),
            preview: Vec::new(),
            lands: false,
            landing: None,
            hit: None,
            shove: None,
            twist: Vec::new(),
        });
    }

    pub fn cancel(&mut self) {
        self.seen = None;
        self.active = None;
        self.bus.clear();
        self.message = None;
    }

    /// The width tracks are drawn and placed at on the active layer.
    pub fn current_width(&self) -> f64 {
        match &self.active {
            Some(a) => a.size(a.layer(), self.width).0,
            None => self.width,
        }
    }

    /// Follows the cursor. `snap` is copper under the cursor on the
    /// route's layer: its centre or track end, and its net. `partner_pad`
    /// finds the partner's pad next to a pad of the pair.
    pub fn update(
        &mut self,
        board: &Board,
        cursor: P,
        snap: Option<(P, Option<u32>)>,
        partner_pad: impl Fn(P, Option<u32>) -> Option<P>,
    ) {
        let (width, clearance) = (self.width, self.clearance);
        let (corner, flip, arc) = (self.corner, self.flip, self.arc);
        let Some(a) = &self.active else { return };
        let from = a.last_point();
        let lanes = a.lanes.clone();
        let clicks: usize = a.runs.iter().map(|r| r.clicks.len()).sum();
        let key = format!(
            "{cursor:?} {snap:?} {from:?} {} {} {clicks} {:?} {corner:?} {flip} {arc} {width} {clearance}",
            a.layer(),
            a.runs.len(),
            self.mode,
        );
        if self.seen.as_deref() == Some(key.as_str()) {
            return;
        }
        self.seen = Some(key);
        let mut landing = None;
        // Landing: on copper of a routed net, with every other lane's pad
        // next to it.
        let (target, lands) = match snap {
            Some((p, n)) if n.is_some() && lanes.contains(&n) => {
                if lanes.len() == 1 {
                    (p, true)
                } else {
                    let ends: Option<Vec<P>> = lanes
                        .iter()
                        .map(|&m| if m == n { Some(p) } else { partner_pad(p, m) })
                        .collect();
                    match ends {
                        Some(v) => {
                            let k = v.len() as f64;
                            let c = v
                                .iter()
                                .fold([0.0, 0.0], |s, q| [s[0] + q[0] / k, s[1] + q[1] / k]);
                            landing = Some(v);
                            (c, true)
                        }
                        None => (cursor, false),
                    }
                }
            }
            _ => (cursor, false),
        };
        let preview = route::corner_path(from, target, corner, flip, arc);
        let a = self.active.as_mut().unwrap();
        a.preview = preview;
        a.lands = lands && (target[0] - from[0]).hypot(target[1] - from[1]) > 0.01;
        a.landing = landing;
        let nets = lanes;
        let mode = self.mode;
        let mut hit = self.live_hit(board, &nets, clearance);
        let a = self.active.as_mut().unwrap();
        a.shove = None;
        if hit.is_none() || mode == Mode::Stop {
            self.active.as_mut().unwrap().hit = hit;
            return;
        }
        let layer = a.layer();
        let half = a.half_width(layer, width);
        // Push: move the tracks and vias in the way, in a chain.
        if mode.pushes() {
            let keep_preview = a.preview.clone();
            if mode == Mode::HugPush {
                // Round what cannot move, close to it; through what can.
                let obstacles = self.obstacles(board);
                let ask = Ask {
                    obstacles,
                    layer,
                    r: half,
                    nets: &nets,
                    clearance,
                    extra: &[],
                    skip: &[],
                    see_through: true,
                    deadline: None,
                };
                if let Some(path) = walk::walkaround(&ask, from, target) {
                    let pieces: Vec<Piece> =
                        path.windows(2).map(|w| Piece::Line(w[0], w[1])).collect();
                    self.active.as_mut().unwrap().preview = pieces;
                }
            }
            if let Some(s) = self.push_preview(board) {
                let a = self.active.as_mut().unwrap();
                a.shove = Some(s);
                a.hit = None;
                return;
            }
            let a = self.active.as_mut().unwrap();
            a.preview = keep_preview;
            if mode == Mode::Push {
                // Something that cannot move is in the way: stop there.
                a.hit = hit;
                return;
            }
        }
        // Walkaround: a 45° path round what is in the way.
        let obstacles = self.obstacles(board);
        let ask = Ask {
            obstacles,
            layer,
            r: half,
            nets: &nets,
            clearance,
            extra: &[],
            skip: &[],
            see_through: false,
            deadline: None,
        };
        // When there is no way round, as far as it goes: the route stops
        // short of what is in the way, as in Altium.
        if let Some((path, reached)) = walk::walk_toward(&ask, from, target) {
            let pieces: Vec<Piece> = path.windows(2).map(|w| Piece::Line(w[0], w[1])).collect();
            let a = self.active.as_mut().unwrap();
            let keep = std::mem::replace(&mut a.preview, pieces);
            let (lands, landing) = (a.lands, a.landing.clone());
            if !reached {
                a.lands = false;
                a.landing = None;
            }
            let again = self.live_hit(board, &nets, clearance);
            let a = self.active.as_mut().unwrap();
            if again.is_none() {
                hit = None;
            } else {
                a.preview = keep;
                (a.lands, a.landing) = (lands, landing);
            }
        }
        self.active.as_mut().unwrap().hit = hit;
    }

    /// The route's copper as pushers: the part following the cursor
    /// (`live`), or the part already fixed with its vias.
    fn route_copper(&self, live: bool) -> Vec<Pusher> {
        let Some(a) = &self.active else {
            return Vec::new();
        };
        let nets = a.lanes.clone();
        let mut out: Vec<Pusher> = a
            .layout(self.width)
            .into_iter()
            .filter(|p| p.live == live)
            .flat_map(|p| {
                let (l, r) = (p.layer, p.width / 2.0);
                let nets = nets.clone();
                p.piece
                    .chords()
                    .into_iter()
                    .map(move |(x, y)| Pusher::track(l, x, y, r, &nets))
            })
            .collect();
        if !live {
            out.extend(
                a.vias
                    .iter()
                    .map(|(v, _, k)| Pusher::via(*v, k.diameter, k.from, k.to, &nets)),
            );
        }
        out
    }

    /// Pushes what is in the way of the preview aside, if it all can move.
    fn push_preview(&mut self, board: &Board) -> Option<Pushed> {
        let pushers = self.route_copper(true);
        let keep = self.route_copper(false);
        let clearance = self.clearance;
        let obstacles = self.obstacles(board);
        push::push(board, obstacles, clearance, &pushers, &keep)
    }

    /// The worst clearance break of the part of the route that follows the
    /// cursor.
    /// A pair's tracks may come close to the partner's pads; a bus track
    /// keeps its clearance from the other lanes' copper.
    fn live_hit(&mut self, board: &Board, nets: &[Option<u32>], clearance: f64) -> Option<Hit> {
        let width = self.width;
        let a = self.active.as_ref()?;
        let own = a.is_bus();
        let placed: Vec<(u8, P, P, f64, Option<u32>)> = a
            .layout(width)
            .into_iter()
            .filter(|p| p.live)
            .flat_map(|p| {
                let (l, w, n) = (p.layer, p.width, p.net);
                p.piece
                    .chords()
                    .into_iter()
                    .map(move |(x, y)| (l, x, y, w, n))
            })
            .collect();
        let obstacles = self.obstacles(board);
        let mut hit: Option<Hit> = None;
        for (l, p, q, w, n) in placed {
            let skip = if own { std::slice::from_ref(&n) } else { nets };
            if let Some(h) = obstacles.check_pair_track(l, p, q, w, skip, clearance) {
                if hit.as_ref().is_none_or(|x| h.gap < x.gap) {
                    hit = Some(h);
                }
            }
        }
        hit
    }

    /// Fixes the corners up to the cursor. Returns the edits that place the
    /// route when it has reached copper of its own net.
    pub fn click(&mut self, board: &Board) -> Option<Vec<Edit>> {
        self.seen = None;
        let a = self.active.as_mut()?;
        if let Some(h) = &a.hit {
            self.message = Some(too_close(board, h, self.clearance));
            return None;
        }
        let shove = a.shove.take();
        let lands = a.lands;
        if lands {
            let landing = a.landing.clone();
            if let Some(l) = landing {
                a.runs.last_mut().unwrap().to = Some(l);
            }
        }
        a.fix_preview();
        self.message = None;
        if lands {
            let mut edits = self.finish(board)?;
            if let Some(s) = shove {
                // The pushed tracks go in after the route's own.
                let added = edits
                    .iter()
                    .filter(|e| matches!(e, Edit::InsertTrack { .. }))
                    .count();
                edits.extend(s.edits(board, board.geometry.tracks.len() + added));
            }
            return Some(edits);
        }
        if let Some(s) = shove {
            self.shoved = Some(s.edits(board, board.geometry.tracks.len()));
        }
        None
    }

    /// Places a via (a pair of vias for a pair) at the last fixed point,
    /// after fixing the preview, and carries on on `next` layer.
    pub fn via(&mut self, board: &Board, next: u8) {
        self.seen = None;
        let clearance = self.clearance;
        if self.active.as_ref().is_some_and(|a| a.layer() == next) {
            return;
        }
        let n = board.stackup.copper_layers().count().max(1) as u8;
        let cur = self.active.as_ref().map(|a| a.layer()).unwrap_or(0);
        let stack = match self.via_stack(n, cur, next) {
            Ok(s) => s,
            Err(e) => {
                self.message = Some(e);
                return;
            }
        };
        let d = stack.iter().map(|k| k.diameter).fold(0.0, f64::max);
        // What the preview pushes goes in with the via.
        let pushing = self.mode.pushes();
        let ok_preview = self.active.as_ref().is_some_and(|a| a.hit.is_none());
        let live = if ok_preview {
            self.route_copper(true)
        } else {
            Vec::new()
        };
        let mut pre_shove = None;
        if let Some(a) = self.active.as_mut().filter(|a| a.hit.is_none()) {
            pre_shove = a.shove.take();
            a.fix_preview();
        }
        let Some(a) = self.active.as_ref() else {
            return;
        };
        let at = a.last_point();
        let net = a.net;
        // Pairs and buses: one via per net in a row across the route, far
        // enough apart for the via pads and the clearance between them.
        let multi = a.lanes.len() >= 2;
        let mut spots: Vec<P> = vec![at];
        if multi {
            let run = a.runs.last().unwrap();
            let centre: Vec<Piece> = run.clicks.iter().flatten().copied().collect();
            let (Some(from), Some(last)) = (
                run.from.as_ref(),
                centre.last().and_then(|p| p.chords().last().copied()),
            ) else {
                self.message = Some("Route away from the pads before changing layer.".into());
                return;
            };
            let side = bus::side(&centre, run.start, from);
            let dir = [last.1[0] - last.0[0], last.1[1] - last.0[1]];
            let l = dir[0].hypot(dir[1]).max(1e-9);
            let n = [-dir[1] / l, dir[0] / l];
            let (w, gap) = a.size(run.layer, self.width);
            let step = (w + gap).max(d + clearance);
            let k = a.lanes.len();
            spots = (0..k)
                .map(|i| {
                    let o = side * bus::slot(i, k) * step;
                    [at[0] + n[0] * o, at[1] + n[1] * o]
                })
                .collect();
        }
        let nets = a.lanes.clone();
        let mut blocked = None;
        for &v in &spots {
            for k in &stack {
                if let Some(h) = self
                    .obstacles(board)
                    .check_span_via(v, k.diameter, &nets, clearance, k.from, k.to)
                {
                    blocked = Some(h);
                }
            }
        }
        let tracks = board.geometry.tracks.len();
        if pushing && (blocked.is_some() || pre_shove.is_some()) {
            // Push tracks and vias out of the new vias' way too.
            let mut pushers = live;
            for &v in &spots {
                for k in &stack {
                    pushers.push(Pusher::via(v, k.diameter, k.from, k.to, &nets));
                }
            }
            let keep = self.route_copper(false);
            let pushed = {
                let obstacles = self.obstacles(board);
                push::push(board, obstacles, clearance, &pushers, &keep)
            };
            match pushed {
                Some(s) => {
                    blocked = None;
                    self.shoved = Some(s.edits(board, tracks));
                }
                None => {
                    if let Some(s) = pre_shove.take() {
                        self.shoved = Some(s.edits(board, tracks));
                    }
                }
            }
        } else if let Some(s) = pre_shove.take() {
            self.shoved = Some(s.edits(board, tracks));
        }
        if let Some(h) = blocked {
            self.message = Some(format!(
                "No room for a via here: {}",
                too_close(board, &h, clearance)
            ));
            return;
        }
        let a = self.active.as_mut().unwrap();
        let (from, to) = if multi {
            for (&v, &lane) in spots.iter().zip(&nets) {
                for k in &stack {
                    a.vias.push((v, lane, *k));
                }
            }
            a.via_groups.push(stack.len() * spots.len());
            (Some(spots.clone()), Some(spots))
        } else {
            for k in &stack {
                a.vias.push((at, net, *k));
            }
            a.via_groups.push(stack.len());
            (None, None)
        };
        a.runs.last_mut().unwrap().to = to;
        a.runs.push(Run {
            layer: next,
            start: at,
            clicks: Vec::new(),
            from,
            to: None,
        });
        a.preview.clear();
        a.hit = None;
        self.message = None;
    }

    /// Takes back the last click, or the last via.
    pub fn back(&mut self) {
        self.seen = None;
        let Some(a) = self.active.as_mut() else {
            return;
        };
        let run = a.runs.last_mut().unwrap();
        if run.clicks.pop().is_some() {
            return;
        }
        if a.runs.len() > 1 {
            let lanes = a.lanes.len();
            a.runs.pop();
            let n = a.via_groups.pop().unwrap_or(lanes);
            for _ in 0..n {
                a.vias.pop();
            }
            a.runs.last_mut().unwrap().to = None;
        } else {
            self.active = None;
        }
    }

    /// Ends the route where it is and returns the edits that place it, or
    /// `None` when nothing was drawn.
    pub fn finish(&mut self, board: &Board) -> Option<Vec<Edit>> {
        let mut a = self.active.take()?;
        a.preview.clear();
        if a.is_bus() {
            self.last_bus = a.lanes.iter().flatten().copied().collect();
        }
        let point = |p: P| Point {
            x: Length::from_mil(p[0]),
            y: Length::from_mil(p[1]),
        };
        let mut edits = Vec::new();
        let mut ti = board.geometry.tracks.len();
        let mut ai = board.geometry.arcs.len();
        for placed in a.layout(self.width) {
            let layer = LayerRef::Copper(placed.layer);
            let width = Length::from_mil(placed.width);
            match placed.piece {
                Piece::Line(p, q) => {
                    edits.push(Edit::InsertTrack {
                        index: ti,
                        track: Track {
                            component: None,
                            layer,
                            net: placed.net,
                            start: point(p),
                            end: point(q),
                            width,
                            text: false,
                        },
                    });
                    ti += 1;
                }
                Piece::Arc {
                    c,
                    r,
                    start_deg,
                    end_deg,
                    ..
                } => {
                    edits.push(Edit::InsertArc {
                        index: ai,
                        arc: Arc {
                            component: None,
                            layer,
                            net: placed.net,
                            center: point(c),
                            radius: Length::from_mil(r),
                            start_deg,
                            end_deg,
                            width,
                        },
                    });
                    ai += 1;
                }
            }
        }
        for (vi, &(v, net, k)) in (board.geometry.vias.len()..).zip(a.vias.iter()) {
            edits.push(Edit::InsertVia {
                index: vi,
                via: Via {
                    net,
                    from_layer: k.from,
                    to_layer: k.to,
                    at: point(v),
                    diameter: Length::from_mil(k.diameter),
                    hole: Length::from_mil(k.hole),
                    rings: Vec::new(),
                    fab: Default::default(),
                },
            });
        }
        self.message = None;
        (!edits.is_empty()).then_some(edits)
    }
}

fn too_close(board: &Board, h: &Hit, clearance: f64) -> String {
    let name = h
        .net
        .and_then(|n| board.nets.get(n as usize))
        .map(|n| n.name.as_str())
        .unwrap_or("unconnected copper");
    if h.gap < 0.0 {
        format!("would short to {name}")
    } else {
        format!(
            "{:.1} mil from {name}, clearance is {:.1} mil",
            h.gap, clearance
        )
    }
}

/// Edits that remove every track, arc and via of a net.
pub fn unroute(board: &Board, net: u32) -> Vec<Edit> {
    trace_core::autoroute::unroute(board, net)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_core::{LayerKind, Net, Pad, PadShape, StackLayer};

    fn pad(net: u32, x: f64, y: f64) -> Pad {
        Pad {
            layer: LayerRef::Copper(0),
            net: Some(net),
            component: None,
            name: String::new(),
            at: Point {
                x: Length::from_mil(x),
                y: Length::from_mil(y),
            },
            size_x: Length::from_mil(8.0),
            size_y: Length::from_mil(8.0),
            hole: Length(0),
            shape: PadShape::Round,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        }
    }

    #[test]
    fn without_a_rule_a_route_is_as_wide_as_its_net() {
        let track = |net, x0: f64, x1: f64, w| trace_core::Track {
            layer: LayerRef::Copper(0),
            net: Some(net),
            start: Point::mil(x0, 0.0),
            end: Point::mil(x1, 0.0),
            width: Length::from_mil(w),
            component: None,
            text: false,
        };
        let mut b = Board::default();
        b.nets.resize_with(3, Default::default);
        b.geometry.tracks = vec![track(0, 0.0, 500.0, 20.0), track(0, 900.0, 950.0, 10.0)];
        let mut r = Router::new();
        r.width = 6.0;
        r.take_rules(&b, 0, 0, [950.0, 0.0]);
        assert_eq!(r.width, 10.0);
        r.take_rules(&b, 0, 0, [700.0, 0.0]);
        assert_eq!(r.width, 20.0);
        // A net with no copper yet: the width typed is back.
        r.take_rules(&b, 1, 0, [0.0, 90.0]);
        assert_eq!(r.width, 6.0);
        // One typed since then stays.
        r.take_rules(&b, 0, 0, [700.0, 0.0]);
        r.width = 12.0;
        r.take_rules(&b, 1, 0, [0.0, 90.0]);
        assert_eq!(r.width, 12.0);
    }

    #[test]
    fn pair_route_with_vias_lands_on_both_pads() {
        let mut b = Board::default();
        for i in 0..2 {
            b.stackup.layers.push(StackLayer {
                name: format!("L{i}"),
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
        }
        b.nets = vec![
            Net {
                name: "D_P".into(),
                ..Default::default()
            },
            Net {
                name: "D_N".into(),
                ..Default::default()
            },
        ];
        b.geometry.pads = vec![pad(0, 0.0, 10.0), pad(1, 0.0, -10.0)];
        let mut far = vec![pad(0, 600.0, 10.0), pad(1, 600.0, -10.0)];
        for p in &mut far {
            p.layer = LayerRef::AllCopper;
        }
        b.geometry.pads.extend(far);
        let mut r = Router::new();
        let info = PairInfo {
            name: "D".into(),
            partner: Some(1),
            sizes: vec![(5.0, 5.0), (4.0, 6.0)],
        };
        r.start([0.0, 10.0], Some(0), 0, Some((info, [0.0, -10.0])));
        let no_pad = |_: P, _: Option<u32>| None;
        r.update(&b, [300.0, 0.0], None, no_pad);
        assert!(r.active.as_ref().unwrap().hit.is_none());
        assert!(r.click(&b).is_none());
        r.via(&b, 1);
        assert_eq!(r.active.as_ref().unwrap().via_points().count(), 2);
        let partner =
            |p: P, n: Option<u32>| -> Option<P> { (n == Some(1)).then_some([p[0], -10.0]) };
        r.update(&b, [600.0, 10.0], Some(([600.0, 10.0], Some(0))), partner);
        assert!(r.active.as_ref().unwrap().lands);
        let edits = r.click(&b).expect("landed");
        let mut ends = Vec::new();
        let mut vias = 0;
        for e in &edits {
            match e {
                Edit::InsertTrack { track, .. } => {
                    ends.push((track.net, track.end, &track.layer, track.width))
                }
                Edit::InsertVia { via, .. } => {
                    vias += 1;
                    assert!(via.net.is_some());
                }
                _ => {}
            }
        }
        assert_eq!(vias, 2);
        let reach = |net: u32, y: f64| {
            ends.iter().any(|(n, e, _, _)| {
                *n == Some(net) && (e.x.mil() - 600.0).abs() < 1e-3 && (e.y.mil() - y).abs() < 1e-3
            })
        };
        assert!(reach(0, 10.0) && reach(1, -10.0), "{ends:?}");
        // Second layer uses that layer's width.
        assert!(ends
            .iter()
            .any(|(_, _, l, w)| **l == LayerRef::Copper(1) && (w.mil() - 4.0).abs() < 1e-3));
    }

    #[test]
    fn layer_changes_stack_microvias_and_buried_vias() {
        let mut b = Board::default();
        for i in 0..6 {
            b.stackup.layers.push(StackLayer {
                name: format!("L{i}"),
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
        }
        b.nets.push(Net {
            name: "A".into(),
            ..Default::default()
        });
        b.geometry.pads = vec![pad(0, 0.0, 0.0)];
        let mut r = Router::new();
        let k = |from, to, d| ViaKind {
            from,
            to,
            diameter: d,
            hole: d / 2.0,
        };
        r.kinds = vec![k(0, 1, 10.0), k(1, 2, 10.0), k(2, 3, 16.0)];
        let no_pad = |_: P, _: Option<u32>| None;
        r.start([0.0, 0.0], Some(0), 0, None);
        r.update(&b, [200.0, 0.0], None, no_pad);
        assert!(r.click(&b).is_none());
        // Top to L3: microvias 0-1 and 1-2 stacked.
        r.via(&b, 2);
        assert_eq!(r.active.as_ref().unwrap().layer(), 2, "{:?}", r.message);
        r.update(&b, [200.0, 200.0], None, no_pad);
        assert!(r.click(&b).is_none());
        // L3 to L4: the buried 2-3.
        r.via(&b, 3);
        // L4 to the bottom: no blind via reaches it but the through via.
        r.via(&b, 5);
        assert_eq!(r.active.as_ref().unwrap().layer(), 5, "{:?}", r.message);
        // Backspace takes back the whole last stack.
        r.back();
        assert_eq!(r.active.as_ref().unwrap().layer(), 3);
        // A chosen via that does not reach says so.
        r.via_choice = Some(0);
        r.via(&b, 4);
        assert!(r.message.as_deref().unwrap_or("").contains("not L4 to L5"));
        r.via_choice = None;
        let edits = r.finish(&b).unwrap();
        let spans: Vec<(u8, u8, f64)> = edits
            .iter()
            .filter_map(|e| match e {
                Edit::InsertVia { via, .. } => {
                    Some((via.from_layer, via.to_layer, via.diameter.mil()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(spans, vec![(0, 1, 10.0), (1, 2, 10.0), (2, 3, 16.0)]);
    }

    #[test]
    fn a_pair_finds_its_way_on_without_crossing() {
        let ctx = eframe::egui::Context::default();
        let try_ = |wall: Option<[f64; 2]>, swapped: bool| {
            let mut b = Board::default();
            for i in 0..2 {
                b.stackup.layers.push(StackLayer {
                    name: format!("L{i}"),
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
            }
            for name in ["D_P", "D_N", "WALL"] {
                b.nets.push(Net {
                    name: name.into(),
                    ..Default::default()
                });
            }
            let y = if swapped { -10.0 } else { 10.0 };
            b.geometry.pads = vec![
                pad(0, 0.0, 10.0),
                pad(1, 0.0, -10.0),
                pad(0, 900.0, y),
                pad(1, 900.0, -y),
            ];
            if let Some([y0, y1]) = wall {
                b.geometry.tracks.push(Track {
                    component: None,
                    layer: LayerRef::Copper(0),
                    net: Some(2),
                    start: Point::mil(450.0, y0),
                    end: Point::mil(450.0, y1),
                    width: Length::from_mil(10.0),
                    text: false,
                });
            }
            let mut r = Router::new();
            let info = PairInfo {
                name: "D".into(),
                partner: Some(1),
                sizes: vec![(5.0, 5.0), (4.0, 6.0)],
            };
            r.start([0.0, 10.0], Some(0), 0, Some((info, [0.0, -10.0])));
            r.update(&b, [150.0, 0.0], None, |_, _| None);
            let mut ahead = crate::ahead::Ahead::default();
            let goal = |n: u32| Some([900.0, if n == 0 { y } else { -y }]);
            for _ in 0..2000 {
                ahead.tick(&mut r, &b, goal, &ctx);
                if ahead.shown(&r).is_some_and(|s| s.1) || ahead.stuck(&r).is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let stuck = ahead.stuck(&r);
            let edits = ahead.take(&r).and_then(|w| r.go_on(&b, &w));
            if let Some(e) = &edits {
                trace_core::edit::History::default().apply(&mut b, "t", e.clone());
                let bad = trace_core::drc::check(&b, 50);
                assert!(bad.is_empty(), "{bad:?}");
                for n in [0, 1] {
                    let end = Point::mil(900.0, if n == 0 { y } else { -y });
                    let on = |t: &&Track| {
                        t.net == Some(n)
                            && (t.end.x.mil() - end.x.mil()).abs() < 0.01
                            && (t.end.y.mil() - end.y.mil()).abs() < 0.01
                    };
                    assert!(b.geometry.tracks.iter().any(|t| on(&t)), "net {n}");
                }
            }
            (stuck, edits.map(|_| b.geometry.vias.len()))
        };
        assert_eq!(try_(None, false), (None, Some(0)));
        // Round a short wall, and under a long one.
        assert_eq!(try_(Some([-60.0, 60.0]), false), (None, Some(0)));
        assert_eq!(try_(Some([-3000.0, 3000.0]), false), (None, Some(4)));
        // Far pads the other way round: from behind them; with a layer change
        // on the way anyway, swapped there.
        assert_eq!(try_(None, true), (None, Some(0)));
        assert_eq!(try_(Some([-3000.0, 3000.0]), true), (None, Some(4)));
    }

    #[test]
    fn pair_walks_round_a_pad_in_the_way() {
        let mut b = Board::default();
        b.stackup.layers.push(StackLayer {
            name: "L0".into(),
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
        b.nets = ["D_P", "D_N", "X"]
            .iter()
            .map(|n| Net {
                name: (*n).into(),
                ..Default::default()
            })
            .collect();
        let mut block = pad(2, 150.0, 0.0);
        block.size_x = Length::from_mil(30.0);
        block.size_y = Length::from_mil(30.0);
        b.geometry.pads = vec![pad(0, 0.0, 10.0), pad(1, 0.0, -10.0), block];
        let mut r = Router::new();
        r.clearance = 5.0;
        let info = PairInfo {
            name: "D".into(),
            partner: Some(1),
            sizes: vec![(5.0, 5.0)],
        };
        r.start([0.0, 10.0], Some(0), 0, Some((info, [0.0, -10.0])));
        let no_pad = |_: P, _: Option<u32>| None;
        r.mode = Mode::Stop;
        r.update(&b, [300.0, 0.0], None, no_pad);
        assert!(
            r.active.as_ref().unwrap().hit.is_some(),
            "straight through the pad"
        );
        r.mode = Mode::Walkaround;
        r.update(&b, [300.0, 0.0], None, no_pad);
        let a = r.active.as_ref().unwrap();
        assert!(a.hit.is_none());
        assert!(a.preview.len() > 1, "goes round");
        // Both tracks keep clear of the pad.
        let obs = Obstacles::new(&b);
        for p in a.layout(r.width).iter().filter(|p| p.live) {
            for (x, y) in p.piece.chords() {
                let hit = obs.check_pair_track(0, x, y, p.width, &[Some(0), Some(1)], 5.0);
                assert!(hit.is_none(), "{x:?} {y:?}");
            }
        }
    }

    #[test]
    fn bus_routes_lanes_in_pad_order_and_lands_on_every_pad() {
        let mut b = Board::default();
        for i in 0..2 {
            b.stackup.layers.push(StackLayer {
                name: format!("L{i}"),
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
        }
        b.nets = (0..4)
            .map(|i| Net {
                name: format!("D{i}"),
                ..Default::default()
            })
            .collect();
        // Starts in a column at 25 mil pitch, ends in a column at 2000.
        for i in 0..4u32 {
            let y = 25.0 * i as f64 - 37.5;
            b.geometry.pads.push(pad(i, 0.0, y));
            let mut far = pad(i, 2000.0, y + 300.0);
            far.layer = LayerRef::AllCopper;
            b.geometry.pads.push(far);
        }
        let mut r = Router::new();
        r.width = 5.0;
        r.clearance = 5.0;
        r.bus_gap = 5.0;
        r.mode = Mode::Stop;
        // Gathered out of order; the bus sorts them.
        for i in [2u32, 0, 3, 1] {
            r.pick_bus([0.0, 25.0 * i as f64 - 37.5], i);
        }
        assert!(r.start_bus(0));
        let lanes = r.active.as_ref().unwrap().lanes.clone();
        assert!(
            lanes == [0, 1, 2, 3].map(Some) || lanes == [3, 2, 1, 0].map(Some),
            "{lanes:?}"
        );
        let no_pad = |_: P, _: Option<u32>| None;
        r.update(&b, [800.0, 0.0], None, no_pad);
        assert!(
            r.active.as_ref().unwrap().hit.is_none(),
            "{:?}",
            r.active.as_ref().unwrap().hit
        );
        assert!(r.click(&b).is_none());
        r.via(&b, 1);
        assert_eq!(
            r.active.as_ref().unwrap().via_points().count(),
            4,
            "{:?}",
            r.message
        );
        let ends = |_: P, n: Option<u32>| -> Option<P> {
            let i = n? as f64;
            Some([2000.0, 25.0 * i - 37.5 + 300.0])
        };
        // A corner first, so the bus comes in square to the far pads.
        r.update(&b, [1500.0, 300.0], None, no_pad);
        assert!(r.active.as_ref().unwrap().hit.is_none());
        assert!(r.click(&b).is_none());
        r.update(&b, [2000.0, 262.5], Some(([2000.0, 262.5], Some(0))), ends);
        let a = r.active.as_ref().unwrap();
        assert!(a.lands);
        assert!(a.hit.is_none(), "{:?}", a.hit);
        let edits = r.click(&b).expect("landed");
        let mut tracks: Vec<Track> = Vec::new();
        for e in &edits {
            if let Edit::InsertTrack { track, .. } = e {
                tracks.push(track.clone());
            }
        }
        for i in 0..4u32 {
            let y = 25.0 * i as f64 - 37.5;
            let at = |t: &Track, x: f64, y: f64| {
                let m = |p: Point| (p.x.mil() - x).abs() < 1e-3 && (p.y.mil() - y).abs() < 1e-3;
                m(t.start) || m(t.end)
            };
            assert!(
                tracks.iter().any(|t| t.net == Some(i) && at(t, 0.0, y)),
                "start {i}"
            );
            assert!(
                tracks
                    .iter()
                    .any(|t| t.net == Some(i) && at(t, 2000.0, y + 300.0)),
                "end {i}"
            );
        }
        // No two lanes on the same layer come closer than the gap.
        for (i, t) in tracks.iter().enumerate() {
            for u in &tracks[i + 1..] {
                if t.net == u.net || t.layer != u.layer {
                    continue;
                }
                let p = |q: Point| [q.x.mil(), q.y.mil()];
                let obs = Obstacles::new(&Board {
                    geometry: trace_core::Geometry {
                        tracks: vec![u.clone()],
                        ..Default::default()
                    },
                    stackup: b.stackup.clone(),
                    ..Default::default()
                });
                let layer = match t.layer {
                    LayerRef::Copper(l) => l,
                    _ => 0,
                };
                assert!(
                    obs.check_track(layer, p(t.start), p(t.end), 5.0, t.net, 4.9)
                        .is_none(),
                    "{t:?} {u:?}"
                );
            }
        }
    }

    #[test]
    fn push_modes_move_tracks_and_hug_pads() {
        let mut b = Board::default();
        b.stackup.layers.push(StackLayer {
            name: "L0".into(),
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
        b.nets = ["A", "B", "C", "X"]
            .iter()
            .map(|n| Net {
                name: (*n).into(),
                ..Default::default()
            })
            .collect();
        let at = |x: f64, y: f64| Point {
            x: Length::from_mil(x),
            y: Length::from_mil(y),
        };
        // Two tracks above the route's way, one behind the other.
        for (net, y) in [(1, 10.0), (2, 21.0)] {
            b.geometry.tracks.push(Track {
                component: None,
                layer: LayerRef::Copper(0),
                net: Some(net),
                start: at(-100.0, y),
                end: at(400.0, y),
                width: Length::from_mil(6.0),
                text: false,
            });
        }
        let mut block = pad(3, 150.0, -14.0);
        block.size_x = Length::from_mil(16.0);
        block.size_y = Length::from_mil(16.0);
        b.geometry.pads = vec![pad(0, 0.0, 0.0), block];
        let mut r = Router::new();
        r.clearance = 5.0;
        r.width = 6.0;
        let no_pad = |_: P, _: Option<u32>| None;
        r.start([0.0, 0.0], Some(0), 0, None);
        // Push: straight at the pad below fails.
        r.mode = Mode::Push;
        r.update(&b, [300.0, 0.0], None, no_pad);
        assert!(
            r.active.as_ref().unwrap().hit.is_some(),
            "a pad cannot move"
        );
        // Hug and push: round the pad, pushing both tracks up.
        r.mode = Mode::HugPush;
        r.update(&b, [300.0, 0.0], None, no_pad);
        let a = r.active.as_ref().unwrap();
        assert!(a.hit.is_none());
        let s = a.shove.as_ref().expect("pushes");
        assert_eq!(s.remove, vec![0, 1], "a chain of two");
        // Click: the pushed tracks become edits of their own.
        assert!(r.click(&b).is_none());
        let edits = r.shoved.take().expect("pushed edits");
        let mut nb = b.clone();
        for e in &edits {
            e.apply(&mut nb);
        }
        let obs = Obstacles::new(&nb);
        for t in &nb.geometry.tracks {
            let p = |q: Point| [q.x.mil(), q.y.mil()];
            assert!(obs
                .check_track(0, p(t.start), p(t.end), t.width.mil(), t.net, 5.0)
                .is_none());
        }
    }
}
