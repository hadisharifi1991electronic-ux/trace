//! Bus (multi-trace) routing: several nets routed side by side along one
//! centre line at a set spacing, and their lengths matched afterwards.
//! Units are mil.
//!
//! Each net is a lane: lanes are ordered across the route as their start
//! pads are, so tracks never cross. A lane is the centre line shifted
//! sideways; it joins its pad with a 45° jog where the pads sit wider or
//! narrower than the lanes, as a fan-out does.

use crate::edit::Edit;
use crate::route::{self, seg_seg, Frame, Obstacles, Piece, TuneShape, P};
use crate::{Arc, Board, LayerRef, Length, Point, Track};

/// A pair meander tried: its skew, the two legs and their lengths.
type PairTry = (f64, Vec<Piece>, Vec<Piece>, f64, f64);

/// A track or an arc of the board, by index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Old {
    Track(usize),
    Arc(usize),
}

/// Tracks and arcs to replace, each with the pieces that take its place.
pub type Swaps = Vec<(Old, Vec<Piece>)>;

/// A track or arc as tuning sees it: its copper layer, net and width, the
/// frame bumps are laid out in, its length, and the piece it is.
#[derive(Clone, Copy, Debug)]
pub struct Run {
    pub layer: u8,
    pub net: Option<u32>,
    pub width: f64,
    pub frame: Frame,
    pub len: f64,
    pub piece: Piece,
}

/// The track or arc `old` as a [`Run`], unless it is part of a footprint,
/// text, off the copper or empty.
pub fn run_of(board: &Board, old: Old) -> Option<Run> {
    let g = &board.geometry;
    let mil = |p: &Point| [p.x.mil(), p.y.mil()];
    match old {
        Old::Track(i) => {
            let t = g.tracks.get(i)?;
            let LayerRef::Copper(layer) = t.layer else {
                return None;
            };
            if t.component.is_some() || t.text {
                return None;
            }
            let (a, b) = (mil(&t.start), mil(&t.end));
            let (frame, len) = Frame::line(a, b)?;
            Some(Run {
                layer,
                net: t.net,
                width: t.width.mil(),
                frame,
                len,
                piece: Piece::Line(a, b),
            })
        }
        Old::Arc(i) => {
            let t = g.arcs.get(i)?;
            let LayerRef::Copper(layer) = t.layer else {
                return None;
            };
            if t.component.is_some() {
                return None;
            }
            let (c, r) = (mil(&t.center), t.radius.mil());
            let (frame, len) = Frame::arc(c, r, t.start_deg, t.end_deg)?;
            let at = |d: f64| {
                let d = d.to_radians();
                [c[0] + r * d.cos(), c[1] + r * d.sin()]
            };
            Some(Run {
                layer,
                net: t.net,
                width: t.width.mil(),
                frame,
                len,
                piece: Piece::Arc {
                    c,
                    r,
                    start_deg: t.start_deg,
                    end_deg: t.end_deg,
                    from: at(t.start_deg),
                    to: at(t.end_deg),
                },
            })
        }
    }
}

/// Every track and arc of `net` that tuning may bend.
pub fn runs_of(board: &Board, net: u32) -> Vec<(Old, Run)> {
    let g = &board.geometry;
    (0..g.tracks.len())
        .map(Old::Track)
        .chain((0..g.arcs.len()).map(Old::Arc))
        .filter_map(|o| Some((o, run_of(board, o)?)))
        .filter(|(_, r)| r.net == Some(net))
        .collect()
}

/// The closest other copper that `piece` (net `net`, width `w`) is
/// already nearer to than `clearance`.
fn nearest_hit(
    obstacles: &Obstacles,
    layer: u8,
    piece: &Piece,
    w: f64,
    net: u32,
    clearance: f64,
) -> Option<route::Hit> {
    piece
        .chords()
        .into_iter()
        .filter_map(|(s, e)| obstacles.check_track(layer, s, e, w, Some(net), clearance))
        .min_by(|a, b| a.gap.total_cmp(&b.gap))
}

/// Whether `q` lies on `piece`.
fn on_piece(q: P, piece: &Piece) -> bool {
    match *piece {
        Piece::Line(a, b) => route::point_seg(q, a, b) < 1e-6,
        Piece::Arc { c, r, .. } => ((q[0] - c[0]).hypot(q[1] - c[1]) - r).abs() < 1e-6,
    }
}

/// Orders bus starts (pad centre, net) across the bus: along the line the
/// pads lie on (their principal axis), so neighbouring pads get
/// neighbouring lanes.
pub fn order(starts: &mut [(P, u32)]) {
    let n = starts.len().max(1) as f64;
    let c = starts
        .iter()
        .fold([0.0, 0.0], |s, (p, _)| [s[0] + p[0] / n, s[1] + p[1] / n]);
    let (mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0);
    for (p, _) in starts.iter() {
        let (dx, dy) = (p[0] - c[0], p[1] - c[1]);
        xx += dx * dx;
        xy += dx * dy;
        yy += dy * dy;
    }
    let t = 0.5 * (2.0 * xy).atan2(xx - yy);
    let axis = [t.cos(), t.sin()];
    starts.sort_by(|a, b| {
        let ka = (a.0[0] - c[0]) * axis[0] + (a.0[1] - c[1]) * axis[1];
        let kb = (b.0[0] - c[0]) * axis[0] + (b.0[1] - c[1]) * axis[1];
        ka.total_cmp(&kb)
    });
}

/// Where lane `i` of `n` sits across the bus, in pitches from the centre
/// line: -(n-1)/2 .. (n-1)/2.
pub fn slot(i: usize, n: usize) -> f64 {
    i as f64 - (n as f64 - 1.0) / 2.0
}

/// Which way round the lanes go (+1 or -1): lane `i` is shifted by
/// `side * slot(i, n) * pitch` to the left of the centre line, chosen so
/// the lanes are in the same order across the route as `from` (their
/// pads or vias). `start` is where the centre line begins.
pub fn side(centre: &[Piece], start: P, from: &[P]) -> f64 {
    let Some((a, b)) = centre.iter().find_map(|p| p.chords().first().copied()) else {
        return 1.0;
    };
    let d = [b[0] - a[0], b[1] - a[1]];
    let n = from.len();
    let sum: f64 = from
        .iter()
        .enumerate()
        .map(|(i, f)| slot(i, n) * (d[0] * (f[1] - start[1]) - d[1] * (f[0] - start[0])))
        .sum();
    if sum > 0.0 {
        1.0
    } else {
        -1.0
    }
}

/// One lane: the centre line shifted `k` to the left, joined to `from` and
/// (when the route has landed) to `to`. With `fan`, the joins are 45° jogs
/// where the straight piece they meet is long enough; otherwise straight
/// lines from the pad to the lane.
pub fn lane(centre: &[Piece], k: f64, from: P, to: Option<P>, fan: bool) -> Vec<Piece> {
    let mut off = route::offset(centre, k);
    if off.is_empty() {
        return Vec::new();
    }
    if fan {
        if let Some(Piece::Line(a, b)) = off.first().copied() {
            if let Some(j) = jog(from, a, b) {
                off[0] = Piece::Line(j, b);
            }
        }
        if let (Some(t), Some(Piece::Line(a, b))) = (to, off.last().copied()) {
            if let Some(j) = jog(t, b, a) {
                let last = off.len() - 1;
                off[last] = Piece::Line(a, j);
            }
        }
    }
    let mut out = Vec::with_capacity(off.len() + 2);
    out.push(Piece::Line(from, off[0].start()));
    let end = off[off.len() - 1].end();
    out.extend(off);
    if let Some(t) = to {
        out.push(Piece::Line(end, t));
    }
    out.retain(|p| p.length() > 1e-6);
    out
}

/// The point on the straight a→b (leaving a) that `p` reaches with a 45°
/// jog, when it lies on that straight short of b.
fn jog(p: P, a: P, b: P) -> Option<P> {
    let len = (b[0] - a[0]).hypot(b[1] - a[1]);
    if len < 1e-6 {
        return None;
    }
    let u = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
    let n = [-u[1], u[0]];
    let (dx, dy) = (a[0] - p[0], a[1] - p[1]);
    let across = (dx * n[0] + dy * n[1]).abs();
    let ahead = dx * u[0] + dy * u[1];
    let t = across - ahead;
    if across < 1e-6 || t <= 0.0 || t >= len - 1e-6 {
        return None;
    }
    Some([a[0] + u[0] * t, a[1] + u[1] * t])
}

/// What matching a group's lengths did for one net.
#[derive(Clone, Debug)]
pub struct Tuned {
    pub net: u32,
    pub before: f64,
    pub after: f64,
}

/// The result of [`match_lengths`]: the edits, each net's length before
/// and after, and the length matched to.
#[derive(Clone, Debug, Default)]
pub struct Matched {
    pub edits: Vec<Edit>,
    pub nets: Vec<Tuned>,
    pub target: f64,
    /// Differential pairs tuned as pairs (positive, negative): both legs
    /// meander together and the pair's mean length is matched.
    pub pairs: Vec<(u32, u32)>,
}

impl Matched {
    /// Nets left more than `tol` short of the target.
    pub fn short(&self, tol: f64) -> impl Iterator<Item = &Tuned> {
        self.nets
            .iter()
            .filter(move |t| self.length_of(t.net) < self.target - tol)
    }

    /// A net's length after matching, a pair leg's being its pair's mean.
    pub fn length_of(&self, net: u32) -> f64 {
        let after = |n: u32| {
            self.nets
                .iter()
                .find(|t| t.net == n)
                .map_or(0.0, |t| t.after)
        };
        match self.pairs.iter().find(|(p, n)| *p == net || *n == net) {
            Some(&(p, n)) => (after(p) + after(n)) / 2.0,
            None => after(net),
        }
    }
}

/// Brings every net of `nets` to `target` (or, with `None`, to the longest
/// of them) with meanders on its straight tracks, longest track first.
/// A meander must keep `clearance` from other copper and from the
/// meanders placed for the other nets; where a full one does not fit, a
/// lower one is tried, then the other side, then the next track. `amp` is
/// the tallest meander, `space` the step along the track (`None`: four
/// track widths).
pub fn match_lengths(board: &Board, nets: &[u32], target: Option<f64>, o: &TuneOpts) -> Matched {
    let pairs = pairs_in(board, nets);
    let paired: std::collections::HashSet<u32> = pairs.iter().flat_map(|&(p, n)| [p, n]).collect();
    let len_of = |n: u32| board.net_length(n).mil();
    let target = target.unwrap_or_else(|| {
        nets.iter()
            .filter(|n| !paired.contains(n))
            .map(|&n| len_of(n))
            .chain(pairs.iter().map(|&(p, n)| (len_of(p) + len_of(n)) / 2.0))
            .fold(0.0, f64::max)
    });
    let obstacles = Obstacles::new(board);
    // New copper so far: layer, ends, half width, net.
    let mut placed: Vec<(u8, P, P, f64, u32)> = Vec::new();
    // Tracks replaced and their meanders.
    let mut swaps: Swaps = Vec::new();
    let mut report = Vec::new();
    for &(p, n) in &pairs {
        let (lp, ln) = (len_of(p), len_of(n));
        let added = tune_pair(
            board,
            &obstacles,
            (p, n),
            target - (lp + ln) / 2.0,
            lp - ln,
            o,
            &mut placed,
            &mut swaps,
        );
        report.push(Tuned {
            net: p,
            before: lp,
            after: lp + added.0,
        });
        report.push(Tuned {
            net: n,
            before: ln,
            after: ln + added.1,
        });
    }
    for &net in nets {
        if paired.contains(&net) {
            continue;
        }
        let before = len_of(net);
        let added = tune_net(
            board,
            &obstacles,
            net,
            target - before,
            o,
            None,
            &mut placed,
            &mut swaps,
        );
        report.push(Tuned {
            net,
            before,
            after: before + added,
        });
    }
    Matched {
        edits: swap_edits(board, &swaps),
        nets: report,
        target,
        pairs,
    }
}

/// The differential pairs both of whose nets are in `nets`.
pub fn pairs_in(board: &Board, nets: &[u32]) -> Vec<(u32, u32)> {
    let id = |name: &str| {
        board
            .nets
            .iter()
            .position(|x| x.name == name)
            .map(|i| i as u32)
            .filter(|i| nets.contains(i))
    };
    board
        .diff_pairs
        .iter()
        .filter_map(|d| Some((id(&d.positive)?, id(&d.negative)?)))
        .collect()
}

/// Two tracks (or two concentric arcs) of a pair running side by side:
/// the positive's, the negative's, the layer, the positive's frame and
/// length, the run along it they share, the signed distance across to the
/// negative (left positive), and the negative's ends in order along the
/// frame with where they fall along it.
struct Coupled {
    ip: Old,
    jn: Old,
    layer: u8,
    frame: Frame,
    len: f64,
    span: (f64, f64),
    d: f64,
    nends: ((P, f64), (P, f64)),
    widths: (f64, f64),
}

fn coupled(board: &Board, p: u32, n: u32, used: &std::collections::HashSet<Old>) -> Vec<Coupled> {
    let free = |net: u32| -> Vec<(Old, Run)> {
        runs_of(board, net)
            .into_iter()
            .filter(|(o, _)| !used.contains(o))
            .collect()
    };
    let (ps, ns) = (free(p), free(n));
    let mut out = Vec::new();
    for (i, rp) in &ps {
        if rp.len < 1.0 {
            continue;
        }
        let mut best: Option<Coupled> = None;
        for (j, rn) in &ns {
            if rn.layer != rp.layer {
                continue;
            }
            // Both straight, or both round one centre.
            match (rp.frame, rn.frame) {
                (Frame::Line { .. }, Frame::Line { .. }) => {}
                (Frame::Arc { c: a, .. }, Frame::Arc { c: b, .. })
                    if (a[0] - b[0]).hypot(a[1] - b[1]) < 0.05 => {}
                _ => continue,
            }
            let (wp, wn) = (rp.width, rn.width);
            let (c, e) = (rn.piece.start(), rn.piece.end());
            let (lc, le) = (rp.frame.local(c), rp.frame.local(e));
            // Parallel, and as close as a pair runs.
            if (lc[1] - le[1]).abs() > 0.05
                || lc[1].abs() < (wp + wn) / 2.0
                || lc[1].abs() > 3.0 * (wp + wn) + 20.0
            {
                continue;
            }
            let ends = if lc[0] <= le[0] {
                ((c, lc[0]), (e, le[0]))
            } else {
                ((e, le[0]), (c, lc[0]))
            };
            let span = (ends.0 .1.max(0.0), ends.1 .1.min(rp.len));
            if span.1 - span.0 < 1.0 {
                continue;
            }
            if best
                .as_ref()
                .is_none_or(|b| span.1 - span.0 > b.span.1 - b.span.0)
            {
                best = Some(Coupled {
                    ip: *i,
                    jn: *j,
                    layer: rp.layer,
                    frame: rp.frame,
                    len: rp.len,
                    span,
                    d: lc[1],
                    nends: ends,
                    widths: (wp, wn),
                });
            }
        }
        out.extend(best);
    }
    out.sort_by(|x, y| (y.span.1 - y.span.0).total_cmp(&(x.span.1 - x.span.0)));
    out
}

/// Tuning settings: tallest bump, step along the track (`None`: four
/// track widths), clearance to other copper, and the bump shape.
#[derive(Clone, Copy, Debug)]
pub struct TuneOpts {
    pub amp: f64,
    pub space: Option<f64>,
    pub clearance: f64,
    pub shape: TuneShape,
}

/// A pair run meandered: the new positive and negative tracks (the run's
/// untouched ends included), the legs alone, and the length each gains.
struct PairRun {
    newp: Vec<Piece>,
    newn: Vec<Piece>,
    lp: Vec<Piece>,
    ln: Vec<Piece>,
    added: (f64, f64),
}

/// Meanders the coupled run `c` of pair (p, n) to add `need` to the pair's
/// mean length, trying the sides in `flips` and lower bumps where full ones
/// do not fit; of those that keep clear, the one that leaves the least skew
/// (`skew` now, positive minus negative) wins. Round an arc both legs bend
/// round its centre, the inner one tighter.
#[allow(clippy::too_many_arguments)]
fn pair_run(
    obstacles: &Obstacles,
    c: &Coupled,
    (p, n): (u32, u32),
    need: f64,
    skew: f64,
    o: &TuneOpts,
    placed: &[(u8, P, P, f64, u32)],
    flips: &[bool],
) -> Option<PairRun> {
    let skip = [Some(p), Some(n)];
    let f = &c.frame;
    let (wp, wn) = c.widths;
    let w = wp.max(wn);
    // Bumps wide enough that the inner leg's stays open.
    let step = o
        .space
        .unwrap_or(4.0 * w)
        .max(c.d.abs() + 2.0 * w + o.clearance);
    let sum = |v: &[Piece]| v.iter().map(Piece::length).sum::<f64>();
    let (s0, s1) = c.span;
    let run_p = sum(&f.map(&[Piece::Line([s0, 0.0], [s1, 0.0])]));
    let run_n = sum(&f.map(&[Piece::Line([s0, c.d], [s1, c.d])]));
    let straight = matches!(f, Frame::Line { .. });
    let mut best: Option<PairTry> = None;
    for k in [1.0, 0.7, 0.5, 0.35, 0.25] {
        let h = o.amp * k;
        if h < 2.0 * w + c.d.abs() {
            break;
        }
        for &flip in flips {
            // Not through an arc's centre.
            if h + c.d.abs() / 2.0 > f.room(c.d / 2.0, !flip) {
                continue;
            }
            // Round an arc the legs' length changes as they bend: ask
            // again until the mean is right.
            let mut ask = need;
            let mut got: Option<(Vec<Piece>, Vec<Piece>, f64, f64)> = None;
            for _ in 0..if straight { 1 } else { 6 } {
                let (centre, add) = route::tune_pattern(
                    [s0, c.d / 2.0],
                    [s1, c.d / 2.0],
                    ask,
                    h,
                    step,
                    flip,
                    o.shape,
                );
                if add <= 0.0 {
                    break;
                }
                // The positive runs at 0 across, the negative at d: the
                // legs are the centre line shifted on the board, so they
                // keep their gap where bumps close up inside an arc.
                let centre = f.map(&centre);
                let lp = route::offset(&centre, -c.d / 2.0);
                let ln = route::offset(&centre, c.d / 2.0);
                let (ap, an) = (sum(&lp) - run_p, sum(&ln) - run_n);
                let mean = (ap + an) / 2.0;
                let closer = got
                    .as_ref()
                    .is_none_or(|g| (mean - need).abs() < ((g.2 + g.3) / 2.0 - need).abs());
                if mean > 0.0 && closer {
                    got = Some((lp, ln, ap, an));
                }
                if mean <= 0.0 || (mean - need).abs() < 0.05 || (add < ask - 0.01 && mean < need) {
                    break;
                }
                ask *= need / mean;
            }
            let Some((lp, ln, ap, an)) = got else {
                continue;
            };
            let clear = |leg: &[Piece], wl: f64, net: u32| {
                leg.iter().flat_map(Piece::chords).all(|(s, e)| {
                    obstacles
                        .check_pair_track(c.layer, s, e, wl, &skip, o.clearance)
                        .is_none()
                        && placed.iter().all(|&(l, a, b, r, other)| {
                            l != c.layer
                                || other == net
                                || other == p
                                || other == n
                                || seg_seg(s, e, a, b) - r - wl / 2.0 >= o.clearance - 1e-3
                        })
                })
            };
            if !(clear(&lp, wp, p) && clear(&ln, wn, n)) {
                continue;
            }
            let new_skew = skew + ap - an;
            if best
                .as_ref()
                .is_none_or(|b| new_skew.abs() < (skew + b.3 - b.4).abs())
            {
                best = Some((0.0, lp, ln, ap, an));
            }
        }
        if best.is_some() {
            break;
        }
    }
    let (_, lp, ln, ap, an) = best?;
    // Whole new tracks: the untouched ends, then the legs.
    let mut newp = Vec::new();
    if s0 > 1e-6 {
        newp.extend(f.map(&[Piece::Line([0.0, 0.0], [s0, 0.0])]));
    }
    newp.extend(lp.iter().copied());
    if s1 < c.len - 1e-6 {
        newp.extend(f.map(&[Piece::Line([s1, 0.0], [c.len, 0.0])]));
    }
    let (ps, pe) = (f.pt([0.0, 0.0]), f.pt([c.len, 0.0]));
    route::pin(&mut newp, ps, pe);
    let ((ns, ns_at), (ne, ne_at)) = c.nends;
    let mut newn = Vec::new();
    if ns_at < s0 - 1e-6 {
        newn.extend(f.map(&[Piece::Line([ns_at, c.d], [s0, c.d])]));
    }
    newn.extend(ln.iter().copied());
    if ne_at > s1 + 1e-6 {
        newn.extend(f.map(&[Piece::Line([s1, c.d], [ne_at, c.d])]));
    }
    route::pin(&mut newn, ns, ne);
    Some(PairRun {
        newp,
        newn,
        lp,
        ln,
        added: (ap, an),
    })
}

/// Meanders a pair's coupled runs together to add `need` mil to its mean
/// length, keeping the legs at their gap and choosing the side that best
/// keeps (or improves) the pair's skew (`skew` now, positive minus
/// negative). Returns the length added to each leg.
#[allow(clippy::too_many_arguments)]
fn tune_pair(
    board: &Board,
    obstacles: &Obstacles,
    (p, n): (u32, u32),
    mut need: f64,
    mut skew: f64,
    o: &TuneOpts,
    placed: &mut Vec<(u8, P, P, f64, u32)>,
    swaps: &mut Swaps,
) -> (f64, f64) {
    let mut used = std::collections::HashSet::new();
    let mut added = (0.0, 0.0);
    while need > 0.5 {
        let runs = coupled(board, p, n, &used);
        let mut done = false;
        for c in &runs {
            let Some(r) = pair_run(obstacles, c, (p, n), need, skew, o, placed, &[false, true])
            else {
                continue;
            };
            let (wp, wn) = c.widths;
            for (s, e) in r.lp.iter().flat_map(Piece::chords) {
                placed.push((c.layer, s, e, wp / 2.0, p));
            }
            for (s, e) in r.ln.iter().flat_map(Piece::chords) {
                placed.push((c.layer, s, e, wn / 2.0, n));
            }
            used.insert(c.ip);
            used.insert(c.jn);
            swaps.push((c.ip, r.newp));
            swaps.push((c.jn, r.newn));
            let (ap, an) = r.added;
            added.0 += ap;
            added.1 += an;
            skew += ap - an;
            need -= (ap + an) / 2.0;
            done = true;
            break;
        }
        if !done {
            break;
        }
    }
    added
}

/// Interactive pair tuning: meanders the coupled run of pair (p, n) that
/// track or arc `track` (of either leg) belongs to, on the side `flip`, to
/// add `need` to the pair's mean length. Returns the tracks and arcs
/// replaced with their new pieces, and the length each leg gains.
pub fn tune_pair_at(
    board: &Board,
    obstacles: &Obstacles,
    (p, n): (u32, u32),
    track: Old,
    need: f64,
    flip: bool,
    o: &TuneOpts,
) -> Option<(Swaps, (f64, f64))> {
    let runs = coupled(board, p, n, &Default::default());
    let c = runs.iter().find(|c| c.ip == track || c.jn == track)?;
    let skew = board.net_length(p).mil() - board.net_length(n).mil();
    let r = pair_run(obstacles, c, (p, n), need, skew, o, &[], &[flip])?;
    let mut swaps = vec![(c.ip, r.newp), (c.jn, r.newn)];
    let mut added = r.added;
    // Legs placed so far, each with the track it replaces.
    let piece = |old: Old| run_of(board, old).map(|r| r.piece);
    let mut legs: Vec<(Vec<Piece>, Piece, f64)> = Vec::new();
    if let (Some(a), Some(b)) = (piece(c.ip), piece(c.jn)) {
        legs.push((r.lp, a, c.widths.0));
        legs.push((r.ln, b, c.widths.1));
    }
    // A run full and the pair still short: carry on round its corners
    // onto the coupled runs joined to it, as `bumps_round` does for one
    // net, each starting clear of the corner.
    let near = |a: P, b: P| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.01;
    let [back, on] = joined(board, c.ip, 4);
    for (way, backwards) in [(on, false), (back, true)] {
        let Some(mut prev) = piece(c.ip) else { break };
        for (o_p, rp) in way {
            let mean = (added.0 + added.1) / 2.0;
            if mean >= need - 0.5 {
                break;
            }
            let corner =
                if near(rp.piece.start(), prev.start()) || near(rp.piece.start(), prev.end()) {
                    rp.piece.start()
                } else {
                    rp.piece.end()
                };
            prev = rp.piece;
            let used: std::collections::HashSet<Old> = swaps.iter().map(|s| s.0).collect();
            let Some(mut c2) = coupled(board, p, n, &used)
                .into_iter()
                .find(|x| x.ip == o_p)
            else {
                break;
            };
            let at_start = near(rp.piece.start(), corner);
            let lead = o.amp + o.clearance + c2.widths.0.max(c2.widths.1) + c2.d.abs();
            if at_start {
                c2.span.0 = c2.span.0.max(lead);
            } else {
                c2.span.1 = c2.span.1.min(c2.len - lead);
            }
            if c2.span.1 - c2.span.0 < 1.0 {
                break;
            }
            let flip2 = flip ^ (at_start == backwards);
            let skew2 = skew + added.0 - added.1;
            let Some(r2) = pair_run(obstacles, &c2, (p, n), need - mean, skew2, o, &[], &[flip2])
            else {
                break;
            };
            let (Some(a), Some(b)) = (piece(c2.ip), piece(c2.jn)) else {
                break;
            };
            let new = [(&r2.lp, a, c2.widths.0), (&r2.ln, b, c2.widths.1)];
            let apart = new.iter().all(|(v, orig, w)| {
                legs.iter()
                    .all(|(lv, lo, lw)| bumps_apart(v, orig, lv, lo, w.max(*lw), o.clearance))
            });
            if !apart {
                break;
            }
            legs.push((r2.lp.clone(), a, c2.widths.0));
            legs.push((r2.ln.clone(), b, c2.widths.1));
            swaps.push((c2.ip, r2.newp));
            swaps.push((c2.jn, r2.newn));
            added.0 += r2.added.0;
            added.1 += r2.added.1;
        }
    }
    Some((swaps, added))
}

/// Which side tuning bumps on track or arc `track` go to keep away from
/// the copper of net `partner` beside it: the `flip` for
/// [`route::tune_pattern`], or `None` when none runs alongside.
pub fn away_from(board: &Board, track: Old, partner: u32) -> Option<bool> {
    let t = run_of(board, track)?;
    let reach = 3.0 * t.width + 40.0;
    let mut best: Option<(f64, f64)> = None;
    for (_, o) in runs_of(board, partner)
        .into_iter()
        .filter(|(_, o)| o.layer == t.layer)
    {
        let mid = o.frame.pt([o.len / 2.0, 0.0]);
        for q in [o.piece.start(), o.piece.end(), mid] {
            let [along, across] = t.frame.local(q);
            let off = (-along).max(along - t.len).max(0.0);
            let d = across.abs() + off;
            if d < reach && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, across));
            }
        }
    }
    // Unflipped bumps go to the left (positive across).
    best.map(|(_, across)| across > 0.0)
}

/// Adds up to `need` mil to `net` with bumps on its tracks and arcs,
/// longest first, keeping clear of other copper and of `placed`. With
/// `partner` (a pair leg being phase tuned), bumps go away from the
/// partner first. Returns the length added.
#[allow(clippy::too_many_arguments)]
fn tune_net(
    board: &Board,
    obstacles: &Obstacles,
    net: u32,
    mut need: f64,
    o: &TuneOpts,
    partner: Option<u32>,
    placed: &mut Vec<(u8, P, P, f64, u32)>,
    swaps: &mut Swaps,
) -> f64 {
    let start = need;
    let taken: std::collections::HashSet<Old> = swaps.iter().map(|s| s.0).collect();
    let mut runs: Vec<(Old, Run)> = runs_of(board, net)
        .into_iter()
        .filter(|(i, _)| !taken.contains(i))
        .collect();
    runs.sort_by(|x, y| y.1.len.total_cmp(&x.1.len));
    for (ti, run) in runs {
        if need <= 0.5 {
            break;
        }
        let (layer, w) = (run.layer, run.width);
        let step = o.space.unwrap_or(4.0 * w).max(w + o.clearance);
        // Copper the track is already closer to than the clearance (a
        // pair's partner at the pair gap): a meander may stay as close
        // to it, no closer.
        let base = nearest_hit(obstacles, layer, &run.piece, w, net, o.clearance);
        let skip = [Some(net), base.as_ref().and_then(|h| h.net)];
        let floor = base.as_ref().map_or(o.clearance, |h| h.gap - 0.01);
        let away = partner.and_then(|q| away_from(board, ti, q));
        let flips = match away {
            Some(f) => [f, !f],
            None => [false, true],
        };
        let mut best: Option<(Vec<Piece>, f64)> = None;
        'search: for k in [1.0, 0.7, 0.5, 0.35, 0.25] {
            let h = o.amp * k;
            if h < 2.0 * w {
                break;
            }
            for flip in flips {
                let (mut pieces, added) = route::tune_on(
                    &run.frame,
                    (0.0, run.len, 0.0),
                    need,
                    h,
                    step,
                    flip,
                    o.shape,
                );
                if added <= 0.0 {
                    continue;
                }
                route::pin(&mut pieces, run.piece.start(), run.piece.end());
                let clear = pieces.iter().flat_map(Piece::chords).all(|(s, e)| {
                    let own = obstacles.check_track(layer, s, e, w, Some(net), o.clearance);
                    own.is_none_or(|h| h.net == skip[1] && h.gap >= floor)
                        && obstacles
                            .check_pair_track(layer, s, e, w, &skip, o.clearance)
                            .is_none()
                        && placed.iter().all(|&(l, c, d, r, n)| {
                            l != layer
                                || n == net
                                || seg_seg(s, e, c, d) - r - w / 2.0 >= o.clearance - 1e-3
                        })
                });
                // The first side that adds enough; else the side that
                // adds most (bumps inside an arc add less than outside).
                if clear && best.as_ref().is_none_or(|b| added > b.1 + 0.01) {
                    best = Some((pieces, added));
                    if added >= need - 0.5 {
                        break 'search;
                    }
                }
            }
            if best.is_some() {
                break;
            }
        }
        if let Some((pieces, added)) = best {
            for (s, e) in pieces.iter().flat_map(Piece::chords) {
                placed.push((layer, s, e, w / 2.0, net));
            }
            need -= added;
            swaps.push((ti, pieces));
        }
    }
    start - need
}

/// Bumps on the track or arc `run` that add `need`, placed about the
/// cursor (as Altium builds them where you point) on as short a stretch as
/// holds them, the rest of the track left as it was. Where the full height
/// would come too close to other copper, lower bumps are tried; failing
/// all, the full height is returned with the place it hits.
pub fn local_bumps(
    obstacles: &Obstacles,
    (net, clearance): (u32, f64),
    run: &Run,
    cursor: [f64; 2],
    need: f64,
    tune: (f64, f64, bool, TuneShape),
) -> (Vec<Piece>, f64, Option<route::Hit>) {
    bumps_on(obstacles, (net, clearance), run, Err(cursor), need, tune)
}

/// As [`local_bumps`], about `at`'s `Err(cursor)`, or with `Ok((from_start,
/// gap))` starting `gap` from the run's start (or end) and growing on
/// from there (bumps carried on past a corner).
fn bumps_on(
    obstacles: &Obstacles,
    (net, clearance): (u32, f64),
    run: &Run,
    at: Result<(bool, f64), [f64; 2]>,
    need: f64,
    (amp, space, flip, shape): (f64, f64, bool, TuneShape),
) -> (Vec<Piece>, f64, Option<route::Hit>) {
    use route::{pin, tune_on, TuneStyle};
    let style = shape.style;
    let (f, len, width, layer) = (&run.frame, run.len, run.width, run.layer);
    let (a, b) = (run.piece.start(), run.piece.end());
    let mid = match at {
        Err(cursor) => f.local(cursor)[0].clamp(0.0, len),
        Ok(_) => 0.0,
    };
    let pitch = if style == TuneStyle::Sawtooth {
        space
    } else {
        2.0 * space
    };
    let build = |h: f64| -> (Vec<Piece>, f64) {
        if style == TuneStyle::Trombone {
            let (mut v, added) = tune_on(f, (0.0, len, 0.0), need, h, space, flip, shape);
            pin(&mut v, a, b);
            return (v, added);
        }
        let mut best = (vec![run.piece], 0.0);
        let mut n = 1.0;
        loop {
            let (s0, s1, room) = match at {
                Err(_) => {
                    let span = (n * pitch + space).min(len);
                    let s0 = (mid - span / 2.0).clamp(0.0, len - span);
                    (s0, s0 + span, span >= len)
                }
                Ok((from_start, gap)) => {
                    let free = (len - gap).max(0.0);
                    let span = (n * pitch + space).min(free);
                    let s0 = if from_start { gap } else { len - gap - span };
                    (s0, s0 + span, span >= free)
                }
            };
            let span = s1 - s0;
            if span < pitch {
                return best;
            }
            let (v, added) = tune_on(f, (s0, s1, 0.0), need, h, space, flip, shape);
            if added > best.1 {
                let line = |x: f64, y: f64| f.map(&[Piece::Line([x, 0.0], [y, 0.0])]);
                let mut out = Vec::new();
                if s0 > 1e-6 {
                    out.extend(line(0.0, s0));
                }
                out.extend(v);
                if s1 < len - 1e-6 {
                    out.extend(line(s1, len));
                }
                pin(&mut out, a, b);
                best = (out, added);
            }
            if best.1 >= need - 0.01 || room {
                return best;
            }
            n += 1.0;
        }
    };
    let full = build(amp);
    let mut first_hit = None;
    for k in [1.0, 0.7, 0.5, 0.35, 0.25] {
        let h = amp * k;
        if h < 1.5 * width && k < 1.0 {
            break;
        }
        let (v, added) = if k == 1.0 { full.clone() } else { build(h) };
        if added <= 0.0 {
            continue;
        }
        let hit = bumps_hit(obstacles, layer, net, &run.piece, width, &v, clearance);
        match hit {
            None => return (v, added, None),
            Some(h) if first_hit.is_none() => first_hit = Some(h),
            _ => {}
        }
    }
    (full.0, full.1, first_hit)
}

/// The runs joined end to end to `ti` (same net and layer, at a plain
/// corner: only the two meet there, no via or pad), walking on from its
/// start (`[0]`) and from its end (`[1]`), nearest first, at most `max`
/// each way.
pub fn joined(board: &Board, ti: Old, max: usize) -> [Vec<(Old, Run)>; 2] {
    let Some(run) = run_of(board, ti) else {
        return [Vec::new(), Vec::new()];
    };
    let Some(net) = run.net else {
        return [Vec::new(), Vec::new()];
    };
    let all: Vec<(Old, Run)> = runs_of(board, net)
        .into_iter()
        .filter(|(_, r)| r.layer == run.layer)
        .collect();
    let g = &board.geometry;
    let near = |a: P, b: P| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.01;
    let mil = |p: &Point| [p.x.mil(), p.y.mil()];
    let blocked = |p: P| {
        g.vias.iter().any(|v| {
            near(mil(&v.at), p) || {
                let q = mil(&v.at);
                (q[0] - p[0]).hypot(q[1] - p[1]) < v.diameter.mil() / 2.0
            }
        }) || g.pads.iter().any(|pad| {
            pad.net == Some(net) && {
                let q = mil(&pad.at);
                (q[0] - p[0]).hypot(q[1] - p[1]) < pad.size_x.mil().max(pad.size_y.mil()) / 2.0
            }
        })
    };
    let walk = |mut at: P| {
        let mut seen = vec![ti];
        let mut out = Vec::new();
        while out.len() < max && !blocked(at) {
            let meet: Vec<&(Old, Run)> = all
                .iter()
                .filter(|(o, r)| {
                    !seen.contains(o) && (near(r.piece.start(), at) || near(r.piece.end(), at))
                })
                .collect();
            let others = all
                .iter()
                .filter(|(o, r)| {
                    seen.last() != Some(o) && (near(r.piece.start(), at) || near(r.piece.end(), at))
                })
                .count();
            if meet.len() != 1 || others != 1 {
                break;
            }
            let (o, r) = *meet[0];
            at = if near(r.piece.start(), at) {
                r.piece.end()
            } else {
                r.piece.start()
            };
            seen.push(o);
            out.push((o, r));
        }
        out
    };
    [walk(run.piece.start()), walk(run.piece.end())]
}

/// Whether bumps `a` (in place of `a_orig`) and `b` (in place of
/// `b_orig`), both `w` wide, keep `clearance` apart where they leave
/// their tracks.
pub fn bumps_apart(
    a: &[Piece],
    a_orig: &Piece,
    b: &[Piece],
    b_orig: &Piece,
    w: f64,
    clearance: f64,
) -> bool {
    let off = |v: &[Piece], orig: &Piece| -> Vec<(P, P)> {
        v.iter()
            .flat_map(Piece::chords)
            .filter(|&(s, e)| !(on_piece(s, orig) && on_piece(e, orig)))
            .collect()
    };
    let (ca, cb) = (off(a, a_orig), off(b, b_orig));
    ca.iter().all(|&(s, e)| {
        cb.iter()
            .all(|&(c, d)| seg_seg(s, e, c, d) - w >= clearance - 1e-3)
    })
}

/// Bumps for `need` mil on the run `ti` about `cursor` (as
/// [`local_bumps`]); when that run is full, they carry on round its
/// corners onto the runs joined to it (the corner nearer the cursor
/// first), each starting at the corner, while they keep clear of other
/// copper and of each other. Returns the swaps, the length added and,
/// when the first run's bumps hit, where.
#[allow(clippy::too_many_arguments)]
pub fn bumps_round(
    board: &Board,
    obstacles: &Obstacles,
    (net, clearance): (u32, f64),
    ti: Old,
    cursor: P,
    need: f64,
    (amp, space, flip, shape): (f64, f64, bool, TuneShape),
) -> Option<(Swaps, f64, Option<route::Hit>)> {
    let run = run_of(board, ti)?;
    let (pieces, added, hit) = local_bumps(
        obstacles,
        (net, clearance),
        &run,
        cursor,
        need,
        (amp, space, flip, shape),
    );
    let mut swaps: Swaps = vec![(ti, pieces)];
    let mut total = added;
    if hit.is_some() || total >= need - 0.5 {
        return Some((swaps, total, hit));
    }
    let [back, on] = joined(board, ti, 4);
    let at = run.frame.local(cursor)[0];
    let ways = if at < run.len / 2.0 {
        [(back, true), (on, false)]
    } else {
        [(on, false), (back, true)]
    };
    let mut done = vec![(run.piece, run.width)];
    for (way, backwards) in ways {
        // The corner this way: where the next run meets the last one.
        let mut prev = run.piece;
        for (o, r) in way {
            if total >= need - 0.5 {
                break;
            }
            let near = |a: P, b: P| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.01;
            let corner = if near(r.piece.start(), prev.start()) || near(r.piece.start(), prev.end())
            {
                r.piece.start()
            } else {
                r.piece.end()
            };
            prev = r.piece;
            // Bumps the same side of the route as on the first run: left
            // of the way each run is stored, so flip where it runs back.
            // Stored the other way from the route: the corner is its end
            // going on, its start going back.
            let back = near(r.piece.start(), corner) == backwards;
            // Bumps start clear of the corner: a bump's height and the
            // clearance on from it.
            let lead = amp + clearance + r.width;
            let (v, got, h) = bumps_on(
                obstacles,
                (net, clearance),
                &r,
                Ok((near(r.piece.start(), corner), lead)),
                need - total,
                (amp, space, flip ^ back, shape),
            );
            if got <= 0.0 || h.is_some() {
                break;
            }
            let apart = swaps.iter().zip(done.iter()).all(|((_, sv), (orig, _))| {
                bumps_apart(&v, &r.piece, sv, orig, r.width, clearance)
            });
            if !apart {
                break;
            }
            swaps.push((o, v));
            done.push((r.piece, r.width));
            total += got;
        }
    }
    Some((swaps, total, None))
}

/// The first place where `pieces`, put in for net `net`'s track or arc
/// `orig` of width `w`, come closer to other copper than `clearance`.
/// Copper the track was already closer to (a pair partner at its gap) may
/// stay as close, no closer.
#[allow(clippy::too_many_arguments)]
pub fn bumps_hit(
    obstacles: &Obstacles,
    layer: u8,
    net: u32,
    orig: &Piece,
    w: f64,
    pieces: &[Piece],
    clearance: f64,
) -> Option<route::Hit> {
    let base = nearest_hit(obstacles, layer, orig, w, net, clearance);
    let skip = [Some(net), base.as_ref().and_then(|h| h.net)];
    let floor = base.as_ref().map_or(clearance, |h| h.gap - 0.01);
    for (s, e) in pieces.iter().flat_map(Piece::chords) {
        // Stretches still on the old track are where it was already.
        if on_piece(s, orig) && on_piece(e, orig) {
            continue;
        }
        if let Some(h) = obstacles.check_track(layer, s, e, w, Some(net), clearance) {
            if !(h.net == skip[1] && h.gap >= floor) {
                return Some(h);
            }
        }
        if let Some(h) = obstacles.check_pair_track(layer, s, e, w, &skip, clearance) {
            return Some(h);
        }
    }
    None
}

/// Edits that replace each track or arc of `swaps` with its new pieces
/// (tracks, and arcs for round corners and bends round arcs) on the same
/// layer, net and width: removals from the highest index down, then the
/// new copper at the end.
pub fn swap_edits(board: &Board, swaps: &[(Old, Vec<Piece>)]) -> Vec<Edit> {
    let g = &board.geometry;
    let mut swaps: Vec<&(Old, Vec<Piece>)> = swaps.iter().collect();
    // Arcs, then tracks, each from the highest index down.
    swaps.sort_by_key(|x| std::cmp::Reverse(x.0));
    let mut edits = Vec::new();
    let (mut tracks, mut arcs) = (0, 0);
    for (old, _) in &swaps {
        match *old {
            Old::Track(i) => {
                tracks += 1;
                edits.push(Edit::RemoveTrack {
                    index: i,
                    track: g.tracks[i].clone(),
                });
            }
            Old::Arc(i) => {
                arcs += 1;
                edits.push(Edit::RemoveArc {
                    index: i,
                    arc: g.arcs[i].clone(),
                });
            }
        }
    }
    let mut at = g.tracks.len() - tracks;
    let mut ai = g.arcs.len() - arcs;
    let pt = |p: P| Point {
        x: Length::from_mil(p[0]),
        y: Length::from_mil(p[1]),
    };
    for (old, pieces) in &swaps {
        let (layer, net, width) = match *old {
            Old::Track(i) => {
                let t = &g.tracks[i];
                (t.layer.clone(), t.net, t.width)
            }
            Old::Arc(i) => {
                let a = &g.arcs[i];
                (a.layer.clone(), a.net, a.width)
            }
        };
        for p in pieces {
            match *p {
                Piece::Line(s, e) => {
                    edits.push(Edit::InsertTrack {
                        index: at,
                        track: Track {
                            component: None,
                            layer: layer.clone(),
                            net,
                            start: pt(s),
                            end: pt(e),
                            width,
                            text: false,
                        },
                    });
                    at += 1;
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
                            layer: layer.clone(),
                            net,
                            center: pt(c),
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
    }
    edits
}

/// Phase (skew) tuning of a differential pair: bumps on the shorter leg,
/// on the side away from its partner, until both legs are the same
/// length. Bumps keep `clearance` from other copper and never come closer
/// to the partner than the pair's gap.
pub fn phase_match(board: &Board, (p, n): (u32, u32), o: &TuneOpts) -> Matched {
    let (lp, ln) = (board.net_length(p).mil(), board.net_length(n).mil());
    let (short, long) = if lp < ln { (p, n) } else { (n, p) };
    let obstacles = Obstacles::new(board);
    let mut placed = Vec::new();
    let mut swaps = Vec::new();
    let added = tune_net(
        board,
        &obstacles,
        short,
        (lp - ln).abs(),
        o,
        Some(long),
        &mut placed,
        &mut swaps,
    );
    let before = |x: u32| board.net_length(x).mil();
    Matched {
        edits: swap_edits(board, &swaps),
        nets: vec![
            Tuned {
                net: p,
                before: lp,
                after: before(p) + if short == p { added } else { 0.0 },
            },
            Tuned {
                net: n,
                before: ln,
                after: before(n) + if short == n { added } else { 0.0 },
            },
        ],
        target: lp.max(ln),
        pairs: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LayerKind, Net, StackLayer};

    #[test]
    fn lanes_keep_pad_order_and_pitch() {
        // Pads in a column at x = 0, routed to the right: the top pad gets
        // the top lane.
        let mut s = vec![([0.0, 40.0], 2), ([0.0, -40.0], 0), ([0.0, 0.0], 1)];
        order(&mut s);
        let nets: Vec<u32> = s.iter().map(|x| x.1).collect();
        assert!(nets == vec![0, 1, 2] || nets == vec![2, 1, 0], "{nets:?}");
        let from: Vec<P> = s.iter().map(|x| x.0).collect();
        let centre = vec![Piece::Line([0.0, 0.0], [500.0, 0.0])];
        let sd = side(&centre, [0.0, 0.0], &from);
        let pitch = 10.0;
        let lanes: Vec<Vec<Piece>> = (0..3)
            .map(|i| lane(&centre, sd * slot(i, 3) * pitch, from[i], None, true))
            .collect();
        for (i, l) in lanes.iter().enumerate() {
            // Ends on its lane, in pad order.
            let end = l.last().unwrap().end();
            let want = slot(i, 3) * pitch * if from[0][1] < 0.0 { 1.0 } else { -1.0 };
            assert!((end[1] - want).abs() < 1e-6, "lane {i} ends at {end:?}");
            // The jog in is 45°.
            let j = l[0];
            let (a, b) = (j.start(), j.end());
            if (a[1] - b[1]).abs() > 1e-6 {
                assert!(((b[0] - a[0]).abs() - (b[1] - a[1]).abs()).abs() < 1e-6);
            }
        }
    }

    fn opts(amp: f64, clearance: f64) -> TuneOpts {
        TuneOpts {
            amp,
            space: None,
            clearance,
            shape: TuneShape::default(),
        }
    }

    fn board() -> Board {
        let mut b = Board::default();
        b.stackup.layers.push(StackLayer {
            name: "L1".into(),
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
        b.nets = (0..3)
            .map(|i| Net {
                name: format!("D{i}"),
                ..Default::default()
            })
            .collect();
        let t = |net: u32, y: f64, x1: f64| Track {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(net),
            start: Point {
                x: Length::from_mil(0.0),
                y: Length::from_mil(y),
            },
            end: Point {
                x: Length::from_mil(x1),
                y: Length::from_mil(y),
            },
            width: Length::from_mil(5.0),
            text: false,
        };
        b.geometry.tracks = vec![t(0, 0.0, 1000.0), t(1, 200.0, 1200.0), t(2, 400.0, 1100.0)];
        crate::connectivity::analyse(&mut b);
        b
    }

    #[test]
    fn group_lengths_meet_the_longest() {
        let mut b = board();
        let m = match_lengths(&b, &[0, 1, 2], None, &opts(40.0, 5.0));
        assert!((m.target - 1200.0).abs() < 1e-6);
        assert_eq!(m.short(1.0).count(), 0, "{:?}", m.nets);
        let mut h = crate::edit::History::default();
        h.apply(&mut b, "tune", m.edits);
        crate::connectivity::analyse(&mut b);
        for n in 0..3 {
            let l = b.net_length(n).mil();
            assert!((l - 1200.0).abs() < 1.0, "net {n}: {l}");
        }
    }

    #[test]
    fn meanders_keep_clear_of_a_close_neighbour() {
        // Net 0 has a neighbour 20 mil away: a 40 mil meander towards it
        // would hit, so it goes the other way or lower.
        let mut b = board();
        b.geometry.tracks[1].start.y = Length::from_mil(20.0);
        b.geometry.tracks[1].end.y = Length::from_mil(20.0);
        crate::connectivity::analyse(&mut b);
        let m = match_lengths(&b, &[0], Some(1100.0), &opts(40.0, 5.0));
        let obs = Obstacles::new(&b);
        let mut checked = 0;
        for e in &m.edits {
            if let Edit::InsertTrack { track, .. } = e {
                let p = |q: Point| [q.x.mil(), q.y.mil()];
                assert!(obs
                    .check_track(0, p(track.start), p(track.end), 5.0, Some(0), 5.0)
                    .is_none());
                checked += 1;
            }
        }
        assert!(checked > 0);
        assert_eq!(m.short(1.0).count(), 0);
    }

    /// Every straight chord of net `net`'s copper (arcs as chords).
    fn chords_of(b: &Board, net: u32) -> Vec<(P, P)> {
        let g = &b.geometry;
        (0..g.tracks.len())
            .map(Old::Track)
            .chain((0..g.arcs.len()).map(Old::Arc))
            .filter_map(|o| run_of(b, o))
            .filter(|r| r.net == Some(net))
            .flat_map(|r| r.piece.chords())
            .collect()
    }

    /// An arc of `net` round the origin.
    fn arc(net: u32, r: f64, from: f64, to: f64) -> Arc {
        Arc {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(net),
            center: Point::mil(0.0, 0.0),
            radius: Length::from_mil(r),
            start_deg: from,
            end_deg: to,
            width: Length::from_mil(5.0),
        }
    }

    #[test]
    fn bumps_follow_an_arc() {
        // D0 is a quarter circle of 500 mil radius (785 mil); D1 a
        // straight 1000 mil far away.
        let mut b = board();
        b.geometry.tracks.retain(|t| t.net != Some(0));
        for (i, t) in b.geometry.tracks.iter_mut().enumerate() {
            t.start.y = Length::from_mil(2000.0 + 200.0 * i as f64);
            t.end.y = t.start.y;
        }
        b.geometry.arcs.push(arc(0, 500.0, 0.0, 90.0));
        crate::connectivity::analyse(&mut b);
        let before = b.net_length(0).mil();
        assert!(
            (before - 500.0 * std::f64::consts::FRAC_PI_2).abs() < 0.5,
            "{before}"
        );
        for style in route::TuneStyle::ALL {
            for round in [false, true] {
                // One trombone needs a taller detour.
                let amp = if style == route::TuneStyle::Trombone {
                    100.0
                } else {
                    40.0
                };
                let mut o = opts(amp, 5.0);
                o.shape.style = style;
                o.shape.round = round;
                let m = match_lengths(&b, &[0, 1], Some(950.0), &o);
                let mut t = b.clone();
                let mut h = crate::edit::History::default();
                h.apply(&mut t, "tune", m.edits);
                crate::connectivity::analyse(&mut t);
                let l = t.net_length(0).mil();
                assert!((l - 950.0).abs() < 2.0, "{style:?} {round}: {l}");
                // Bent round the arc: every new piece stays near its circle,
                // and the copper is one connected run from end to end.
                let ch = chords_of(&t, 0);
                for &(s, _) in &ch {
                    let rho = s[0].hypot(s[1]);
                    assert!(
                        (rho - 500.0).abs() < amp + 1.0,
                        "{style:?} {round}: {s:?} at {rho}"
                    );
                }
                let ends: Vec<P> = ch.iter().flat_map(|&(s, e)| [s, e]).collect();
                let free = |q: P| {
                    ends.iter()
                        .filter(|e| (e[0] - q[0]).hypot(e[1] - q[1]) < 0.01)
                        .count()
                };
                let odd: Vec<&P> = ends.iter().filter(|q| free(**q) % 2 == 1).collect();
                assert_eq!(odd.len(), 2, "{style:?} {round}: loose ends {odd:?}");
            }
        }
    }

    #[test]
    fn pairs_meander_round_arcs() {
        // D0 and D1 run as a pair on concentric quarter circles 8 mil
        // apart; D2 is a straight 1100 mil.
        let mut b = board();
        b.geometry.tracks.retain(|t| t.net == Some(2));
        b.geometry.tracks[0].start = Point::mil(0.0, 2000.0);
        b.geometry.tracks[0].end = Point::mil(1100.0, 2000.0);
        b.geometry.arcs.push(arc(0, 500.0, 0.0, 90.0));
        b.geometry.arcs.push(arc(1, 508.0, 0.0, 90.0));
        b.diff_pairs.push(crate::DiffPair {
            name: "D".into(),
            positive: "D0".into(),
            negative: "D1".into(),
        });
        crate::connectivity::analyse(&mut b);
        let (p0, n0) = (b.net_length(0).mil(), b.net_length(1).mil());
        for flip_side in [false, true] {
            let mut o = opts(60.0, 5.0);
            o.shape.round = flip_side;
            let m = match_lengths(&b, &[0, 1, 2], None, &o);
            assert_eq!(m.pairs, vec![(0, 1)]);
            let mut t = b.clone();
            let mut h = crate::edit::History::default();
            h.apply(&mut t, "tune", m.edits);
            crate::connectivity::analyse(&mut t);
            let (p, n) = (t.net_length(0).mil(), t.net_length(1).mil());
            assert!(((p + n) / 2.0 - 1100.0).abs() < 2.0, "{p} {n}");
            // Bending round the arc keeps the pair's skew (the inner leg
            // stays shorter by about what it was).
            assert!(
                ((p - n) - (p0 - n0)).abs() < 15.0,
                "skew {} was {}",
                p - n,
                p0 - n0
            );
            for (a0, a1) in chords_of(&t, 0) {
                for (b0, b1) in chords_of(&t, 1) {
                    assert!(
                        seg_seg(a0, a1, b0, b1) > 8.0 - 0.3,
                        "{a0:?}-{a1:?} vs {b0:?}-{b1:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn angled_tracks_take_bumps() {
        // D0 runs at 30 degrees.
        let mut b = board();
        let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
        b.geometry.tracks[0].start = Point::mil(0.0, -300.0);
        b.geometry.tracks[0].end = Point::mil(1000.0 * c, -300.0 + 1000.0 * s);
        crate::connectivity::analyse(&mut b);
        let m = match_lengths(&b, &[0], Some(1150.0), &opts(40.0, 5.0));
        let mut h = crate::edit::History::default();
        h.apply(&mut b, "tune", m.edits);
        crate::connectivity::analyse(&mut b);
        assert!((b.net_length(0).mil() - 1150.0).abs() < 1.0);
    }

    #[test]
    fn pairs_meander_together() {
        let mut b = board();
        // Nets 0 and 1 become a pair 8 mil apart (centre to centre, 5 mil
        // tracks), 1000 mil long; net 2 is 1200 long and far away.
        b.diff_pairs.push(crate::DiffPair {
            name: "D".into(),
            positive: "D0".into(),
            negative: "D1".into(),
        });
        for (i, y) in [(0usize, 0.0), (1, 8.0)] {
            let t = &mut b.geometry.tracks[i];
            t.start = Point::mil(0.0, y);
            t.end = Point::mil(1000.0, y);
        }
        b.geometry.tracks[2].start = Point::mil(0.0, 400.0);
        b.geometry.tracks[2].end = Point::mil(1200.0, 400.0);
        crate::connectivity::analyse(&mut b);
        let m = match_lengths(&b, &[0, 1, 2], None, &opts(60.0, 5.0));
        assert_eq!(m.pairs, vec![(0, 1)]);
        assert!((m.target - 1200.0).abs() < 1e-6);
        assert_eq!(m.short(2.0).count(), 0, "{:?}", m.nets);
        let mut h = crate::edit::History::default();
        h.apply(&mut b, "tune", m.edits);
        crate::connectivity::analyse(&mut b);
        let (p, n) = (b.net_length(0).mil(), b.net_length(1).mil());
        assert!(((p + n) / 2.0 - 1200.0).abs() < 2.0, "{p} {n}");
        assert!((p - n).abs() < 10.0, "skew {}", p - n);
        // The legs keep their gap: no piece of one comes nearer the other
        // than the pair did (8 mil centre to centre).
        let legs = |net: u32| -> Vec<(P, P)> {
            b.geometry
                .tracks
                .iter()
                .filter(|t| t.net == Some(net))
                .map(|t| {
                    (
                        [t.start.x.mil(), t.start.y.mil()],
                        [t.end.x.mil(), t.end.y.mil()],
                    )
                })
                .collect()
        };
        for (a0, a1) in legs(0) {
            for &(b0, b1) in &legs(1) {
                assert!(seg_seg(a0, a1, b0, b1) > 8.0 - 0.01);
            }
        }
    }

    #[test]
    fn phase_tuning_bumps_the_short_leg_away_from_its_partner() {
        let mut b = board();
        b.diff_pairs.push(crate::DiffPair {
            name: "D".into(),
            positive: "D0".into(),
            negative: "D1".into(),
        });
        // D0 is 30 mil shorter than D1; the pair runs 8 mil apart.
        for (i, y, x1) in [(0usize, 0.0, 970.0), (1, 8.0, 1000.0)] {
            let t = &mut b.geometry.tracks[i];
            t.start = Point::mil(0.0, y);
            t.end = Point::mil(x1, y);
        }
        b.geometry.tracks[2].start = Point::mil(0.0, 400.0);
        b.geometry.tracks[2].end = Point::mil(1200.0, 400.0);
        crate::connectivity::analyse(&mut b);
        assert_eq!(away_from(&b, Old::Track(0), 1), Some(true));
        for style in route::TuneStyle::ALL {
            let mut o = opts(25.0, 5.0);
            o.shape.style = style;
            o.shape.round = style == route::TuneStyle::Trombone;
            let m = phase_match(&b, (0, 1), &o);
            let mut c = b.clone();
            let mut h = crate::edit::History::default();
            h.apply(&mut c, "phase", m.edits);
            crate::connectivity::analyse(&mut c);
            let (p, n) = (c.net_length(0).mil(), c.net_length(1).mil());
            assert!((p - n).abs() < 1.0, "{style:?}: skew {}", p - n);
            assert!((n - 1000.0).abs() < 1e-6);
            // Every bump is below the pair (away from D1 at y = 8).
            for t in c.geometry.tracks.iter().filter(|t| t.net == Some(0)) {
                assert!(
                    t.start.y.mil() <= 1e-6 && t.end.y.mil() <= 1e-6,
                    "{style:?}"
                );
            }
        }
    }

    /// Net 0 turns a corner: 200 mil along x, then 400 up (B stored
    /// either way round).
    fn corner_board(b_reversed: bool) -> Board {
        let mut b = board();
        let t = |x0: f64, y0: f64, x1: f64, y1: f64| Track {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(0),
            start: Point::mil(x0, y0),
            end: Point::mil(x1, y1),
            width: Length::from_mil(5.0),
            text: false,
        };
        b.geometry.tracks = vec![
            t(0.0, -600.0, 200.0, -600.0),
            if b_reversed {
                t(200.0, -200.0, 200.0, -600.0)
            } else {
                t(200.0, -600.0, 200.0, -200.0)
            },
        ];
        crate::connectivity::analyse(&mut b);
        b
    }

    #[test]
    fn bumps_carry_on_round_a_corner_on_the_same_side() {
        for rev in [false, true] {
            let b = corner_board(rev);
            let obs = Obstacles::new(&b);
            let shape = TuneShape::default();
            // More than the first track holds (about 190 mil).
            let (swaps, added, hit) = bumps_round(
                &b,
                &obs,
                (0, 5.0),
                Old::Track(0),
                [100.0, -600.0],
                450.0,
                (30.0, 20.0, false, shape),
            )
            .unwrap();
            assert!(hit.is_none());
            assert_eq!(swaps.len(), 2, "rev {rev}");
            assert!((added - 450.0).abs() < 1.0, "rev {rev}: {added}");
            // Same side of the route: right of travel on both (y below
            // the first track, x right of the second).
            let side = |v: &[Piece], f: &dyn Fn(P) -> f64| {
                v.iter()
                    .flat_map(Piece::chords)
                    .map(|(a, _)| f(a))
                    .fold(0.0, |m: f64, x| if x.abs() > m.abs() { x } else { m })
            };
            let s0 = side(&swaps[0].1, &|p| p[1] + 600.0);
            let s1 = side(&swaps[1].1, &|p| 200.0 - p[0]);
            assert!(s0 * s1 > 0.0, "rev {rev}: {s0} {s1}");
            // The two sets of bumps keep clear of each other.
            let o = |i: usize| run_of(&b, swaps[i].0).unwrap().piece;
            assert!(bumps_apart(
                &swaps[0].1,
                &o(0),
                &swaps[1].1,
                &o(1),
                5.0,
                5.0
            ));
        }
    }

    #[test]
    fn pair_meanders_carry_on_round_a_corner() {
        // Pair 0/1, 10 mil apart, turning a corner: 300 along x, then 500 up.
        let mut b = board();
        let t = |net: u32, x0: f64, y0: f64, x1: f64, y1: f64| Track {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(net),
            start: Point::mil(x0, y0),
            end: Point::mil(x1, y1),
            width: Length::from_mil(5.0),
            text: false,
        };
        b.geometry.tracks = vec![
            t(0, 0.0, -600.0, 300.0, -600.0),
            t(0, 300.0, -600.0, 300.0, -100.0),
            t(1, 0.0, -610.0, 310.0, -610.0),
            t(1, 310.0, -610.0, 310.0, -100.0),
        ];
        crate::connectivity::analyse(&mut b);
        let obs = Obstacles::new(&b);
        let o = opts(30.0, 5.0);
        let one = tune_pair_at(&b, &obs, (0, 1), Old::Track(0), 50.0, true, &o).unwrap();
        assert_eq!(one.0.len(), 2, "a small need stays on the first run");
        let (swaps, (ap, an)) =
            tune_pair_at(&b, &obs, (0, 1), Old::Track(0), 450.0, true, &o).unwrap();
        assert_eq!(swaps.len(), 4, "{ap} {an}");
        let mean = (ap + an) / 2.0;
        assert!(mean > 300.0, "{ap} {an}");
        // The new copper of the two nets never touches.
        let mut h = crate::edit::History::default();
        let edits = swap_edits(&b, &swaps);
        h.apply(&mut b, "tune", edits);
        let (c0, c1) = (chords_of(&b, 0), chords_of(&b, 1));
        for &(s, e) in &c0 {
            for &(c, d) in &c1 {
                assert!(seg_seg(s, e, c, d) > 5.0 - 1e-6);
            }
        }
    }
}
