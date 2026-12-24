//! Interactive routing support: 45° paths, and the copper of other nets a
//! new track or via must keep its clearance from. Units are mil.

use crate::{Board, LayerRef, Length, PadShape};
use std::collections::HashMap;

pub type P = [f64; 2];

/// Clearance used when the board carries no rule.
pub const DEFAULT_CLEARANCE: f64 = 6.0;
/// Track width used when the board carries no rule.
pub const DEFAULT_WIDTH: f64 = 8.0;

/// The corners of a route from `a` to `b` made of one straight and one 45°
/// run. `diagonal_first` picks which comes first. Returns the points after
/// `a`, ending with `b`.
pub fn path45(a: P, b: P, diagonal_first: bool) -> Vec<P> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let (ax, ay) = (dx.abs(), dy.abs());
    if ax < 1e-6 || ay < 1e-6 || (ax - ay).abs() < 1e-6 {
        return vec![b];
    }
    let (sx, sy) = (dx.signum(), dy.signum());
    let d = ax.min(ay);
    let mid = if diagonal_first {
        [a[0] + sx * d, a[1] + sy * d]
    } else if ax > ay {
        [a[0] + sx * (ax - ay), a[1]]
    } else {
        [a[0], a[1] + sy * (ay - ax)]
    };
    vec![mid, b]
}

/// How a route bends between fixed points, cycled with Shift+Space as in
/// Altium.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    Line45,
    Arc45,
    Line90,
    Arc90,
    Any,
}

impl Corner {
    pub fn next(self) -> Self {
        match self {
            Corner::Line45 => Corner::Arc45,
            Corner::Arc45 => Corner::Line90,
            Corner::Line90 => Corner::Arc90,
            Corner::Arc90 => Corner::Any,
            Corner::Any => Corner::Line45,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Corner::Line45 => "45°",
            Corner::Arc45 => "45° arc",
            Corner::Line90 => "90°",
            Corner::Arc90 => "90° arc",
            Corner::Any => "any angle",
        }
    }
}

/// A straight run or a round corner of a route.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Piece {
    Line(P, P),
    /// Stored counter-clockwise from `start_deg` to `end_deg`; `from` and
    /// `to` are the ends in the order the route runs through them.
    Arc {
        c: P,
        r: f64,
        start_deg: f64,
        end_deg: f64,
        from: P,
        to: P,
    },
}

impl Piece {
    pub fn start(&self) -> P {
        match *self {
            Piece::Line(a, _) => a,
            Piece::Arc { from, .. } => from,
        }
    }
    pub fn end(&self) -> P {
        match *self {
            Piece::Line(_, b) => b,
            Piece::Arc { to, .. } => to,
        }
    }
    pub fn length(&self) -> f64 {
        match *self {
            Piece::Line(a, b) => (b[0] - a[0]).hypot(b[1] - a[1]),
            Piece::Arc {
                r,
                start_deg,
                end_deg,
                ..
            } => r * (end_deg - start_deg).rem_euclid(360.0).to_radians(),
        }
    }
    /// Straight chords that follow the piece in route order, for drawing
    /// and clearance checks.
    pub fn chords(&self) -> Vec<(P, P)> {
        match *self {
            Piece::Line(a, b) => vec![(a, b)],
            Piece::Arc {
                c,
                r,
                start_deg,
                end_deg,
                from,
                to,
            } => {
                let sweep = (end_deg - start_deg).rem_euclid(360.0);
                let n = (sweep / 6.0).ceil().max(1.0) as usize;
                let mut pts: Vec<P> = (0..=n)
                    .map(|i| {
                        let t = (start_deg + sweep * i as f64 / n as f64).to_radians();
                        [c[0] + r * t.cos(), c[1] + r * t.sin()]
                    })
                    .collect();
                let d = |p: P, q: P| (p[0] - q[0]).hypot(p[1] - q[1]);
                if d(pts[0], from) > d(pts[n], from) {
                    pts.reverse();
                }
                pts[0] = from;
                pts[n] = to;
                pts.windows(2).map(|w| (w[0], w[1])).collect()
            }
        }
    }
}

/// The pieces of a route from `a` to `b` in the given corner mode. `flip`
/// swaps which run comes first (Space in Altium); `arc` is the size of a
/// round corner as a fraction of the largest that fits.
pub fn corner_path(a: P, b: P, mode: Corner, flip: bool, arc: f64) -> Vec<Piece> {
    let line = |p: P, q: P| -> Vec<Piece> {
        if (q[0] - p[0]).hypot(q[1] - p[1]) < 1e-6 {
            vec![]
        } else {
            vec![Piece::Line(p, q)]
        }
    };
    let mid = match mode {
        Corner::Any => return line(a, b),
        Corner::Line45 | Corner::Arc45 => {
            let p = path45(a, b, flip);
            if p.len() < 2 {
                return line(a, b);
            }
            p[0]
        }
        Corner::Line90 | Corner::Arc90 => {
            if (b[0] - a[0]).abs() < 1e-6 || (b[1] - a[1]).abs() < 1e-6 {
                return line(a, b);
            }
            if flip {
                [a[0], b[1]]
            } else {
                [b[0], a[1]]
            }
        }
    };
    if matches!(mode, Corner::Arc45 | Corner::Arc90) {
        if let Some(f) = fillet(a, mid, b, arc) {
            return f;
        }
    }
    let mut v = line(a, mid);
    v.extend(line(mid, b));
    v
}

/// Meanders (an accordion of bumps to one side) that replace the straight
/// track from `a` to `b` and add `extra` mil of length. Bumps are
/// `space` apart and at most `amp` high; `flip` puts them on the other
/// side. Returns the pieces and the length actually added, which is less
/// than asked when the track is too short for enough bumps.
pub fn meander(a: P, b: P, extra: f64, amp: f64, space: f64, flip: bool) -> (Vec<Piece>, f64) {
    let len = (b[0] - a[0]).hypot(b[1] - a[1]);
    if extra <= 0.0 || len < 2.0 * space || amp <= 0.0 || space <= 0.0 {
        return (vec![Piece::Line(a, b)], 0.0);
    }
    let u = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
    let k = if flip { -1.0 } else { 1.0 };
    let n = [-u[1] * k, u[0] * k];
    // Each bump: up, across, down, across = 2 * space along the track.
    let room = ((len - space) / (2.0 * space)).floor().max(0.0) as usize;
    let want = (extra / (2.0 * amp)).ceil() as usize;
    let bumps = want.min(room);
    if bumps == 0 {
        return (vec![Piece::Line(a, b)], 0.0);
    }
    let h = (extra / (2.0 * bumps as f64)).min(amp);
    let used = 2.0 * space * bumps as f64 - space;
    let lead = (len - used) / 2.0;
    let at = |t: f64, up: f64| [a[0] + u[0] * t + n[0] * up, a[1] + u[1] * t + n[1] * up];
    let mut pts = vec![a, at(lead, 0.0)];
    let mut t = lead;
    for i in 0..bumps {
        pts.push(at(t, h));
        t += space;
        pts.push(at(t, h));
        pts.push(at(t, 0.0));
        if i + 1 < bumps {
            t += space;
            pts.push(at(t, 0.0));
        }
    }
    pts.push(b);
    let pieces: Vec<Piece> = pts
        .windows(2)
        .filter(|w| (w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1]) > 1e-9)
        .map(|w| Piece::Line(w[0], w[1]))
        .collect();
    (pieces, 2.0 * h * bumps as f64)
}

/// The run of the bumps that length tuning adds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TuneStyle {
    /// A row of bumps (accordion).
    #[default]
    Accordion,
    /// One wide detour beside the track.
    Trombone,
    /// Triangles.
    Sawtooth,
}

impl TuneStyle {
    pub const ALL: [TuneStyle; 3] = [
        TuneStyle::Accordion,
        TuneStyle::Trombone,
        TuneStyle::Sawtooth,
    ];
    pub fn label(self) -> &'static str {
        match self {
            TuneStyle::Accordion => "Accordion",
            TuneStyle::Trombone => "Trombone",
            TuneStyle::Sawtooth => "Sawtooth",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|t| t.label().eq_ignore_ascii_case(s))
    }
}

/// The shape of tuning bumps: their run, and how every bend is made.
/// Bends are never square: each is mitered (cut by a straight piece at
/// `angle` degrees to the track) or an arc. `size` is how much of the
/// room at a bend the miter or arc takes, 0.1 to 1 (1: the largest that
/// fits, which on an arc gives semicircles over tall enough bumps).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TuneShape {
    pub style: TuneStyle,
    pub round: bool,
    pub angle: f64,
    pub size: f64,
}

impl Default for TuneShape {
    fn default() -> Self {
        TuneShape {
            style: TuneStyle::Accordion,
            round: false,
            angle: 45.0,
            size: 0.5,
        }
    }
}

impl TuneShape {
    /// "Accordion, 45° miter 50%" and the like.
    pub fn label(&self) -> String {
        if self.round {
            format!("{}, arc {:.0}%", self.style.label(), self.size * 100.0)
        } else {
            format!(
                "{}, {:.0}° miter {:.0}%",
                self.style.label(),
                self.angle,
                self.size * 100.0
            )
        }
    }
}

/// Tuning bumps of `shape` that replace the straight track from `a` to
/// `b` and add `extra` mil of length: at most `amp` high, `space` apart,
/// on the other side with `flip`. Returns the pieces (arc bends are arcs)
/// and the length actually added.
pub fn tune_pattern(
    a: P,
    b: P,
    extra: f64,
    amp: f64,
    space: f64,
    flip: bool,
    shape: TuneShape,
) -> (Vec<Piece>, f64) {
    let style = shape.style;
    let len = (b[0] - a[0]).hypot(b[1] - a[1]);
    let straight = (vec![Piece::Line(a, b)], 0.0);
    if extra <= 0.0 || len < 2.0 * space || amp <= 0.0 || space <= 0.0 {
        return straight;
    }
    let u = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
    let k = if flip { -1.0 } else { 1.0 };
    let n = [-u[1] * k, u[0] * k];
    let at = |t: f64, up: f64| [a[0] + u[0] * t + n[0] * up, a[1] + u[1] * t + n[1] * up];
    let build = |h: f64, bumps: usize| -> Vec<Piece> {
        let mut pts = vec![a];
        match style {
            TuneStyle::Sawtooth => {
                let lead = (len - space * bumps as f64) / 2.0;
                pts.push(at(lead, 0.0));
                for i in 0..bumps {
                    pts.push(at(lead + (i as f64 + 0.5) * space, h));
                    pts.push(at(lead + (i as f64 + 1.0) * space, 0.0));
                }
            }
            TuneStyle::Trombone => {
                pts.extend([
                    at(space, 0.0),
                    at(space, h),
                    at(len - space, h),
                    at(len - space, 0.0),
                ]);
            }
            TuneStyle::Accordion => {
                let used = 2.0 * space * bumps as f64 - space;
                let mut t = (len - used) / 2.0;
                pts.push(at(t, 0.0));
                for i in 0..bumps {
                    pts.push(at(t, h));
                    t += space;
                    pts.push(at(t, h));
                    pts.push(at(t, 0.0));
                    if i + 1 < bumps {
                        t += space;
                        pts.push(at(t, 0.0));
                    }
                }
            }
        }
        pts.push(b);
        corners(&pts, u, &shape)
    };
    let added = |v: &[Piece]| v.iter().map(Piece::length).sum::<f64>() - len;
    let bumps = match style {
        TuneStyle::Trombone => usize::from(len >= 3.0 * space),
        _ => {
            let pitch = if style == TuneStyle::Sawtooth {
                space
            } else {
                2.0 * space
            };
            let room = ((len - space) / pitch).floor().max(0.0) as usize;
            let per = added(&build(amp, 1));
            if per <= 1e-6 {
                0
            } else {
                // Bends between neighbouring bumps take a little more, so
                // add bumps while the full height falls short.
                let mut n = ((extra / per).ceil() as usize).min(room);
                while n < room && added(&build(amp, n)) < extra {
                    n += 1;
                }
                n
            }
        }
    };
    if bumps == 0 {
        return straight;
    }
    let full = build(amp, bumps);
    let most = added(&full);
    if most <= extra {
        return (full, most);
    }
    // The height that adds just `extra` (the length grows with height).
    let (mut lo, mut hi) = (0.0, amp);
    for _ in 0..50 {
        let mid = (lo + hi) / 2.0;
        if added(&build(mid, bumps)) < extra {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let v = build(hi, bumps);
    let got = added(&v);
    (v, got)
}

/// Where tuning bumps are laid out: along a straight track, or round an
/// arc. Bumps are built in a straight frame (`[s, across]`: `s` along the
/// track from its start, `across` to the left of the way it runs) and
/// mapped onto the track; round an arc, runs along the track become
/// concentric arcs and runs across it radial lines, so bumps fan out on
/// the outside of the bend and close up on the inside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Frame {
    /// From `a` along the unit vector `u`.
    Line { a: P, u: P },
    /// Round centre `c` at radius `r`, from `a0` degrees, counter-
    /// clockwise when `ccw`, through `sweep` degrees.
    Arc {
        c: P,
        r: f64,
        a0: f64,
        sweep: f64,
        ccw: bool,
    },
}

impl Frame {
    /// The frame of the straight track from `a` to `b` and its length.
    pub fn line(a: P, b: P) -> Option<(Frame, f64)> {
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        (len > 1e-6).then(|| {
            (
                Frame::Line {
                    a,
                    u: [(b[0] - a[0]) / len, (b[1] - a[1]) / len],
                },
                len,
            )
        })
    }

    /// The frame of an arc stored counter-clockwise from `start_deg` to
    /// `end_deg`, and its length.
    pub fn arc(c: P, r: f64, start_deg: f64, end_deg: f64) -> Option<(Frame, f64)> {
        let sweep = (end_deg - start_deg).rem_euclid(360.0);
        let sweep = if sweep < 1e-9 { 360.0 } else { sweep };
        (r > 1e-6).then(|| {
            (
                Frame::Arc {
                    c,
                    r,
                    a0: start_deg,
                    sweep,
                    ccw: true,
                },
                r * sweep.to_radians(),
            )
        })
    }

    /// The board point at `[s, across]`.
    pub fn pt(&self, q: P) -> P {
        match *self {
            Frame::Line { a, u } => [
                a[0] + u[0] * q[0] - u[1] * q[1],
                a[1] + u[1] * q[0] + u[0] * q[1],
            ],
            Frame::Arc { c, r, a0, ccw, .. } => {
                let k = if ccw { 1.0 } else { -1.0 };
                let t = a0.to_radians() + k * q[0] / r;
                let rho = r - k * q[1];
                [c[0] + rho * t.cos(), c[1] + rho * t.sin()]
            }
        }
    }

    /// `[s, across]` of the board point `p`.
    pub fn local(&self, p: P) -> P {
        match *self {
            Frame::Line { a, u } => {
                let d = [p[0] - a[0], p[1] - a[1]];
                [d[0] * u[0] + d[1] * u[1], -d[0] * u[1] + d[1] * u[0]]
            }
            Frame::Arc {
                c,
                r,
                a0,
                sweep,
                ccw,
            } => {
                let k = if ccw { 1.0 } else { -1.0 };
                let t = (p[1] - c[1]).atan2(p[0] - c[0]).to_degrees();
                let mut d = (k * (t - a0)).rem_euclid(360.0);
                // Just before the start reads as a little below zero.
                if d > sweep + (360.0 - sweep) / 2.0 {
                    d -= 360.0;
                }
                let rho = (p[0] - c[0]).hypot(p[1] - c[1]);
                [r * d.to_radians(), k * (r - rho)]
            }
        }
    }

    /// How far bumps may reach to the left (`left`) or right of a track
    /// at `across` before they would fold through an arc's centre.
    pub fn room(&self, across: f64, left: bool) -> f64 {
        match *self {
            Frame::Line { .. } => f64::INFINITY,
            Frame::Arc { r, ccw, .. } => {
                let rho = r - if ccw { across } else { -across };
                // Inwards is the left of counter-clockwise travel.
                if left == ccw {
                    0.8 * rho
                } else {
                    f64::INFINITY
                }
            }
        }
    }

    /// Pieces built in the straight frame, on the board.
    pub fn map(&self, pieces: &[Piece]) -> Vec<Piece> {
        let deg = |p: P, c: P| (p[1] - c[1]).atan2(p[0] - c[0]).to_degrees();
        pieces
            .iter()
            .map(|piece| match (*self, *piece) {
                (Frame::Line { .. }, Piece::Line(a, b)) => Piece::Line(self.pt(a), self.pt(b)),
                (
                    Frame::Line { u, .. },
                    Piece::Arc {
                        c,
                        r,
                        start_deg,
                        end_deg,
                        from,
                        to,
                    },
                ) => {
                    let phi = u[1].atan2(u[0]).to_degrees();
                    Piece::Arc {
                        c: self.pt(c),
                        r,
                        start_deg: start_deg + phi,
                        end_deg: end_deg + phi,
                        from: self.pt(from),
                        to: self.pt(to),
                    }
                }
                (Frame::Arc { c, r, ccw, .. }, Piece::Line(a, b)) => {
                    let (pa, pb) = (self.pt(a), self.pt(b));
                    if (a[1] - b[1]).abs() < 1e-9 && (a[0] - b[0]).abs() > 1e-9 {
                        // Along the track: concentric.
                        let k = if ccw { 1.0 } else { -1.0 };
                        let rho = r - k * a[1];
                        let up = k * (b[0] - a[0]) > 0.0;
                        let (s, e) = if up { (pa, pb) } else { (pb, pa) };
                        Piece::Arc {
                            c,
                            r: rho,
                            start_deg: deg(s, c),
                            end_deg: deg(e, c),
                            from: pa,
                            to: pb,
                        }
                    } else {
                        Piece::Line(pa, pb)
                    }
                }
                (
                    Frame::Arc { .. },
                    Piece::Arc {
                        c: cb,
                        r: rb,
                        start_deg,
                        from,
                        to,
                        ..
                    },
                ) => {
                    // A rounded bend: the circle of its radius through its
                    // mapped ends, on the side its centre maps to.
                    let ccw_travel = {
                        let t = start_deg.to_radians();
                        let q = [cb[0] + rb * t.cos(), cb[1] + rb * t.sin()];
                        (q[0] - from[0]).hypot(q[1] - from[1]) < 1e-6 * rb.max(1.0)
                    };
                    let (f, t, cm) = (self.pt(from), self.pt(to), self.pt(cb));
                    let d = (t[0] - f[0]).hypot(t[1] - f[1]);
                    let rr = rb.max(d / 2.0 + 1e-9);
                    let mid = [(f[0] + t[0]) / 2.0, (f[1] + t[1]) / 2.0];
                    let h = (rr * rr - d * d / 4.0).max(0.0).sqrt();
                    let n = if d > 1e-12 {
                        [-(t[1] - f[1]) / d, (t[0] - f[0]) / d]
                    } else {
                        [0.0, 0.0]
                    };
                    let c1 = [mid[0] + n[0] * h, mid[1] + n[1] * h];
                    let c2 = [mid[0] - n[0] * h, mid[1] - n[1] * h];
                    let dist = |p: P| (p[0] - cm[0]).hypot(p[1] - cm[1]);
                    let cc = if dist(c1) <= dist(c2) { c1 } else { c2 };
                    let (s, e) = if ccw_travel { (f, t) } else { (t, f) };
                    Piece::Arc {
                        c: cc,
                        r: rr,
                        start_deg: deg(s, cc),
                        end_deg: deg(e, cc),
                        from: f,
                        to: t,
                    }
                }
            })
            .collect()
    }
}

/// Puts the first piece's start at `a` and the last one's end at `b`
/// exactly (mapping leaves the ends a rounding error off the pads).
pub fn pin(pieces: &mut [Piece], a: P, b: P) {
    if let Some(p) = pieces.first_mut() {
        match p {
            Piece::Line(s, _) => *s = a,
            Piece::Arc { from, .. } => *from = a,
        }
    }
    if let Some(p) = pieces.last_mut() {
        match p {
            Piece::Line(_, e) => *e = b,
            Piece::Arc { to, .. } => *to = b,
        }
    }
}

/// Tuning bumps along `frame` from `[from, across]` to `[to, across]` (in
/// the frame) that add `extra` mil on the board, as [`tune_pattern`]
/// lays them out. Round an arc the bumps' length changes when they are
/// bent, so their height is found again until the board length is right.
#[allow(clippy::too_many_arguments)]
pub fn tune_on(
    frame: &Frame,
    (from, to, across): (f64, f64, f64),
    extra: f64,
    amp: f64,
    space: f64,
    flip: bool,
    shape: TuneShape,
) -> (Vec<Piece>, f64) {
    let (a, b) = ([from, across], [to, across]);
    let base = frame.map(&[Piece::Line(a, b)]);
    let run: f64 = base.iter().map(Piece::length).sum();
    let amp = amp.min(frame.room(across, !flip));
    let total = |v: &[Piece]| v.iter().map(Piece::length).sum::<f64>() - run;
    let mut ask = extra;
    let mut best = (base, 0.0);
    for _ in 0..6 {
        let (v, got_flat) = tune_pattern(a, b, ask, amp, space, flip, shape);
        if got_flat <= 0.0 {
            break;
        }
        let m = frame.map(&v);
        let got = total(&m);
        if got > 0.0 && (best.1 <= 0.0 || (got - extra).abs() < (best.1 - extra).abs()) {
            best = (m, got);
        }
        // Straight, or the bumps already as tall as they go.
        if matches!(frame, Frame::Line { .. }) || got <= 0.0 || (got - extra).abs() < 0.05 {
            break;
        }
        if got_flat < ask - 0.01 && got < extra {
            break;
        }
        ask *= extra / got;
    }
    let (s, e) = (frame.pt(a), frame.pt(b));
    pin(&mut best.0, s, e);
    best
}

/// Straight pieces through `pts`, leaving out empty ones.
fn polyline(pts: &[P]) -> Vec<Piece> {
    pts.windows(2)
        .filter(|w| (w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1]) > 1e-9)
        .map(|w| Piece::Line(w[0], w[1]))
        .collect()
}

/// The path through `pts` (a track running along `u`) with every inner
/// bend mitered or rounded as `shape` says, within the half legs either
/// side so that neighbouring bends never overlap.
fn corners(pts: &[P], u: P, shape: &TuneShape) -> Vec<Piece> {
    let mut v: Vec<P> = Vec::with_capacity(pts.len());
    for &p in pts {
        if v.last()
            .is_none_or(|q: &P| (q[0] - p[0]).hypot(q[1] - p[1]) > 1e-9)
        {
            v.push(p);
        }
    }
    if v.len() < 3 {
        return polyline(&v);
    }
    let size = shape.size.clamp(0.1, 1.0);
    let mid = |p: P, q: P| [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0];
    let k = v.len() - 1;
    let mut out = Vec::new();
    for i in 1..k {
        let a = if i == 1 { v[0] } else { mid(v[i - 1], v[i]) };
        let b = if i == k - 1 {
            v[k]
        } else {
            mid(v[i], v[i + 1])
        };
        let part = if shape.round {
            fillet(a, v[i], b, size)
        } else {
            miter(a, v[i], b, u, shape.angle, size)
        };
        out.extend(part.unwrap_or_else(|| polyline(&[a, v[i], b])));
    }
    out
}

/// Cuts the bend at `m` between legs to `a` and `b` with a straight
/// piece. At a square bend the piece runs at `angle` degrees to the track
/// direction `u` (45: equal cuts; less: a longer cut along the track
/// leg); other bends are cut evenly, up to half the room. `frac` of
/// the room is used.
fn miter(a: P, m: P, b: P, u: P, angle: f64, frac: f64) -> Option<Vec<Piece>> {
    let (la, lb) = (
        (a[0] - m[0]).hypot(a[1] - m[1]),
        (b[0] - m[0]).hypot(b[1] - m[1]),
    );
    if la < 1e-6 || lb < 1e-6 {
        return None;
    }
    let da = [(a[0] - m[0]) / la, (a[1] - m[1]) / la];
    let db = [(b[0] - m[0]) / lb, (b[1] - m[1]) / lb];
    let square = (da[0] * db[0] + da[1] * db[1]).abs() < 0.05;
    let (ta, tb) = if square {
        // tan(angle) = cut across the track / cut along it.
        let tan = angle.clamp(5.0, 85.0).to_radians().tan();
        let a_along = (da[0] * u[0] + da[1] * u[1]).abs() > (db[0] * u[0] + db[1] * u[1]).abs();
        let (l_along, l_across) = if a_along { (la, lb) } else { (lb, la) };
        let along = l_along.min(l_across / tan) * frac;
        let across = along * tan;
        if a_along {
            (along, across)
        } else {
            (across, along)
        }
    } else {
        // Sharp tips (sawtooth) keep most of their legs.
        let t = la.min(lb) * frac * 0.5;
        (t, t)
    };
    let p1 = [m[0] + da[0] * ta, m[1] + da[1] * ta];
    let p2 = [m[0] + db[0] * tb, m[1] + db[1] * tb];
    Some(polyline(&[a, p1, p2, b]))
}

/// A route shifted sideways by `d` (positive = to the left of the way it
/// runs), as for one track of a differential pair along a centre line.
/// Sharp corners between straight runs meet at their mitre; other breaks
/// are joined with a short straight piece. A straight run too short for the
/// mitres at its ends, which would turn it back on itself, is left out.
pub fn offset(pieces: &[Piece], d: f64) -> Vec<Piece> {
    let shifted: Vec<Piece> = pieces
        .iter()
        .filter(|p| p.length() > 1e-9)
        .map(|p| match *p {
            Piece::Line(a, b) => {
                let l = (b[0] - a[0]).hypot(b[1] - a[1]);
                let n = [-(b[1] - a[1]) / l * d, (b[0] - a[0]) / l * d];
                Piece::Line([a[0] + n[0], a[1] + n[1]], [b[0] + n[0], b[1] + n[1]])
            }
            Piece::Arc {
                c,
                r,
                start_deg,
                end_deg,
                from,
                to,
            } => {
                let at_start = {
                    let t = start_deg.to_radians();
                    let q = [c[0] + r * t.cos(), c[1] + r * t.sin()];
                    (q[0] - from[0]).hypot(q[1] - from[1]) < 1e-6 * r.max(1.0)
                };
                // Counter-clockwise travel has the centre on its left.
                let r2 = if at_start { r - d } else { r + d }.max(1e-6);
                let k = r2 / r;
                let sc = |p: P| [c[0] + (p[0] - c[0]) * k, c[1] + (p[1] - c[1]) * k];
                Piece::Arc {
                    c,
                    r: r2,
                    start_deg,
                    end_deg,
                    from: sc(from),
                    to: sc(to),
                }
            }
        })
        .collect();
    let mut out: Vec<Piece> = Vec::with_capacity(shifted.len());
    // Which way each piece of `out` ran before its ends were moved.
    let way = |p: &Piece| {
        let (a, b) = (p.start(), p.end());
        [b[0] - a[0], b[1] - a[1]]
    };
    let mut ways: Vec<P> = Vec::with_capacity(shifted.len());
    for p in shifted {
        while let [.., Piece::Line(..), Piece::Line(a, b)] = out[..] {
            let (Piece::Line(c, dd), w) = (p, ways[ways.len() - 1]) else {
                break;
            };
            let Some(x) = line_cross(a, [a[0] + w[0], a[1] + w[1]], c, dd) else {
                break;
            };
            let met = (b[0] - c[0]).hypot(b[1] - c[1]) <= 1e-6;
            if met || (x[0] - a[0]) * w[0] + (x[1] - a[1]) * w[1] > 0.0 {
                break;
            }
            out.pop();
            ways.pop();
        }
        ways.push(way(&p));
        if let Some(last) = out.last_mut() {
            let (e, s) = (last.end(), p.start());
            if (e[0] - s[0]).hypot(e[1] - s[1]) > 1e-6 {
                if let (Piece::Line(a, b), Piece::Line(c, dd)) = (*last, p) {
                    if let Some(x) = line_cross(a, b, c, dd) {
                        *last = Piece::Line(a, x);
                        out.push(Piece::Line(x, dd));
                        continue;
                    }
                }
                // A break at an arc: meet where the two cross, near the
                // break, when trimming leaves both pieces running the way
                // they did.
                let mid = [(e[0] + s[0]) / 2.0, (e[1] + s[1]) / 2.0];
                let near = crossings(last, &p)
                    .into_iter()
                    .filter(|x| (x[0] - mid[0]).hypot(x[1] - mid[1]) < 2.0 * d.abs() + 1e-6)
                    .min_by(|x, y| {
                        let k = |q: &P| (q[0] - mid[0]).hypot(q[1] - mid[1]);
                        k(x).total_cmp(&k(y))
                    });
                if let Some((a, b)) =
                    near.and_then(|x| Some((with_end(last, x)?, with_start(&p, x)?)))
                {
                    *last = a;
                    out.push(b);
                    continue;
                }
                out.push(Piece::Line(e, s));
                ways.insert(ways.len() - 1, [s[0] - e[0], s[1] - e[1]]);
            }
        }
        out.push(p);
    }
    out
}

/// Whether arc piece `p` runs counter-clockwise (from its start angle).
fn ccw_arc(c: P, r: f64, start_deg: f64, from: P) -> bool {
    let t = start_deg.to_radians();
    let q = [c[0] + r * t.cos(), c[1] + r * t.sin()];
    (q[0] - from[0]).hypot(q[1] - from[1]) < 1e-6 * r.max(1.0)
}

/// `p` with its end (`end`) or start moved to `x`, unless that turns it
/// round or wraps an arc the long way.
fn moved(p: &Piece, x: P, end: bool) -> Option<Piece> {
    match *p {
        Piece::Line(a, b) => {
            let (na, nb) = if end { (a, x) } else { (x, b) };
            let dot = (nb[0] - na[0]) * (b[0] - a[0]) + (nb[1] - na[1]) * (b[1] - a[1]);
            (dot > 0.0).then_some(Piece::Line(na, nb))
        }
        Piece::Arc {
            c,
            r,
            start_deg,
            end_deg,
            from,
            to,
        } => {
            let ang = (x[1] - c[1]).atan2(x[0] - c[0]).to_degrees();
            let ccw = ccw_arc(c, r, start_deg, from);
            // Moving the travel end moves the stored end of a counter-
            // clockwise arc, the stored start of a clockwise one.
            let (s, e) = if end == ccw {
                (start_deg, ang)
            } else {
                (ang, end_deg)
            };
            let old = (end_deg - start_deg).rem_euclid(360.0);
            let new = (e - s).rem_euclid(360.0);
            if new < 1e-9 || new > old + 90.0 || new > 359.0 {
                return None;
            }
            let (f, t) = if end { (from, x) } else { (x, to) };
            Some(Piece::Arc {
                c,
                r,
                start_deg: s,
                end_deg: e,
                from: f,
                to: t,
            })
        }
    }
}

fn with_end(p: &Piece, x: P) -> Option<Piece> {
    moved(p, x, true)
}

fn with_start(p: &Piece, x: P) -> Option<Piece> {
    moved(p, x, false)
}

/// Where the lines and circles that pieces `a` and `b` lie on cross.
fn crossings(a: &Piece, b: &Piece) -> Vec<P> {
    let circle_line = |c: P, r: f64, p: P, q: P| -> Vec<P> {
        let d = [q[0] - p[0], q[1] - p[1]];
        let f = [p[0] - c[0], p[1] - c[1]];
        let (aa, bb, cc) = (
            d[0] * d[0] + d[1] * d[1],
            2.0 * (f[0] * d[0] + f[1] * d[1]),
            f[0] * f[0] + f[1] * f[1] - r * r,
        );
        let disc = bb * bb - 4.0 * aa * cc;
        if aa < 1e-18 || disc < 0.0 {
            return vec![];
        }
        let sq = disc.sqrt();
        [(-bb - sq) / (2.0 * aa), (-bb + sq) / (2.0 * aa)]
            .iter()
            .map(|t| [p[0] + d[0] * t, p[1] + d[1] * t])
            .collect()
    };
    match (*a, *b) {
        (Piece::Line(p, q), Piece::Line(s, t)) => line_cross(p, q, s, t).into_iter().collect(),
        (Piece::Arc { c, r, .. }, Piece::Line(p, q))
        | (Piece::Line(p, q), Piece::Arc { c, r, .. }) => circle_line(c, r, p, q),
        (Piece::Arc { c: c1, r: r1, .. }, Piece::Arc { c: c2, r: r2, .. }) => {
            let dd = (c2[0] - c1[0]).hypot(c2[1] - c1[1]);
            if dd < 1e-12 || dd > r1 + r2 || dd < (r1 - r2).abs() {
                return vec![];
            }
            let x = (dd * dd + r1 * r1 - r2 * r2) / (2.0 * dd);
            let h = (r1 * r1 - x * x).max(0.0).sqrt();
            let u = [(c2[0] - c1[0]) / dd, (c2[1] - c1[1]) / dd];
            let m = [c1[0] + u[0] * x, c1[1] + u[1] * x];
            vec![
                [m[0] - u[1] * h, m[1] + u[0] * h],
                [m[0] + u[1] * h, m[1] - u[0] * h],
            ]
        }
    }
}

/// Where the infinite lines through a-b and c-d meet, unless parallel.
fn line_cross(a: P, b: P, c: P, d: P) -> Option<P> {
    let (r, s) = ([b[0] - a[0], b[1] - a[1]], [d[0] - c[0], d[1] - c[1]]);
    let den = r[0] * s[1] - r[1] * s[0];
    if den.abs() < 1e-9 {
        return None;
    }
    let t = ((c[0] - a[0]) * s[1] - (c[1] - a[1]) * s[0]) / den;
    Some([a[0] + t * r[0], a[1] + t * r[1]])
}

/// Rounds the corner at `m` between legs to `a` and `b`.
fn fillet(a: P, m: P, b: P, frac: f64) -> Option<Vec<Piece>> {
    let (la, lb) = (
        (a[0] - m[0]).hypot(a[1] - m[1]),
        (b[0] - m[0]).hypot(b[1] - m[1]),
    );
    if la < 1e-6 || lb < 1e-6 {
        return None;
    }
    let u1 = [(a[0] - m[0]) / la, (a[1] - m[1]) / la];
    let u2 = [(b[0] - m[0]) / lb, (b[1] - m[1]) / lb];
    let theta = (u1[0] * u2[0] + u1[1] * u2[1]).clamp(-1.0, 1.0).acos();
    if theta < 1e-3 || (std::f64::consts::PI - theta) < 1e-3 {
        return None;
    }
    let half = theta / 2.0;
    let t = la.min(lb) * frac.clamp(0.05, 1.0);
    let r = t * half.tan();
    let p1 = [m[0] + u1[0] * t, m[1] + u1[1] * t];
    let p2 = [m[0] + u2[0] * t, m[1] + u2[1] * t];
    let (wx, wy) = (u1[0] + u2[0], u1[1] + u2[1]);
    let wl = wx.hypot(wy);
    let k = r / half.sin() / wl;
    let c = [m[0] + wx * k, m[1] + wy * k];
    let ang = |p: P| (p[1] - c[1]).atan2(p[0] - c[0]).to_degrees();
    let (s1, s2) = (ang(p1), ang(p2));
    let (start_deg, end_deg) = if (s2 - s1).rem_euclid(360.0) <= 180.0 {
        (s1, s2)
    } else {
        (s2, s1)
    };
    let mut v = Vec::new();
    if la - t > 1e-6 {
        v.push(Piece::Line(a, p1));
    }
    v.push(Piece::Arc {
        c,
        r,
        start_deg,
        end_deg,
        from: p1,
        to: p2,
    });
    if lb - t > 1e-6 {
        v.push(Piece::Line(p2, b));
    }
    Some(v)
}

/// Board-wide clearance, from an enabled Altium-style `Clearance` rule
/// that applies to everything, else [`DEFAULT_CLEARANCE`].
pub fn board_clearance(board: &Board) -> f64 {
    rule_param(board, "Clearance", &["GAP"]).unwrap_or(DEFAULT_CLEARANCE)
}

/// Preferred track width from a `Width` rule that applies to everything.
pub fn board_width(board: &Board) -> f64 {
    rule_param(
        board,
        "Width",
        &["PREFEREDWIDTH", "PREFERREDWIDTH", "MINLIMIT"],
    )
    .unwrap_or(DEFAULT_WIDTH)
}

/// Smallest track width a `Width` rule for everything allows, mil.
pub fn board_min_width(board: &Board) -> Option<f64> {
    rule_param(board, "Width", &["MINLIMIT"])
}

fn rule_param(board: &Board, kind: &str, keys: &[&str]) -> Option<f64> {
    let mut rules: Vec<_> = board
        .rules
        .iter()
        .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case(kind))
        .collect();
    // Rules for everything are the lowest priority (highest number) in Altium.
    rules.sort_by_key(|r| {
        let all = r.scope.iter().all(|s| s.trim().eq_ignore_ascii_case("All"));
        (!all, -r.priority)
    });
    rules.iter().find_map(|r| {
        keys.iter().find_map(|k| {
            r.params
                .iter()
                .find(|(pk, _)| pk.eq_ignore_ascii_case(k))
                .and_then(|(_, v)| Length::parse(v))
                .map(|l| l.mil())
                .filter(|&v| v > 0.0)
        })
    })
}

/// The via size used most on the board (diameter, hole), or 20/10 mil.
pub fn common_via(board: &Board) -> (f64, f64) {
    let mut count: HashMap<(i64, i64), usize> = HashMap::new();
    for v in &board.geometry.vias {
        *count.entry((v.diameter.0, v.hole.0)).or_default() += 1;
    }
    count
        .into_iter()
        .max_by_key(|&(k, n)| (n, k))
        .map(|((d, h), _)| (Length(d).mil(), Length(h).mil()))
        .unwrap_or((20.0, 10.0))
}

/// A kind of via: the copper layers it joins (0 = top, `from` <= `to`)
/// and its pad and drill size in mil.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViaKind {
    pub from: u8,
    pub to: u8,
    pub diameter: f64,
    pub hole: f64,
}

impl ViaKind {
    pub fn spans(&self, l: u8) -> bool {
        (self.from..=self.to).contains(&l)
    }

    /// What it is on a board of `n` copper layers.
    pub fn kind_name(&self, n: u8) -> &'static str {
        let last = n.saturating_sub(1);
        if self.from == 0 && self.to >= last {
            "through"
        } else if self.to == self.from + 1 && (self.from == 0 || self.to >= last) {
            "microvia"
        } else if self.from == 0 || self.to >= last {
            "blind"
        } else if self.to == self.from + 1 {
            "buried microvia"
        } else {
            "buried"
        }
    }
}

/// The kinds of via on a board: each layer span its vias use, with the
/// size most of them have, narrowest first. The through via is always
/// there (sized as the board's through vias, or 20/10 mil).
pub fn via_kinds(board: &Board) -> Vec<ViaKind> {
    let n = board.stackup.copper_layers().count().max(1) as u8;
    let mut count: HashMap<(u8, u8, i64, i64), usize> = HashMap::new();
    for v in &board.geometry.vias {
        let (lo, hi) = (
            v.from_layer.min(v.to_layer),
            v.from_layer.max(v.to_layer).min(n - 1),
        );
        *count.entry((lo, hi, v.diameter.0, v.hole.0)).or_default() += 1;
    }
    let mut best: HashMap<(u8, u8), ((i64, i64), usize)> = HashMap::new();
    for ((lo, hi, d, h), c) in count {
        let e = best.entry((lo, hi)).or_insert(((d, h), 0));
        if (c, (d, h)) > (e.1, e.0) {
            *e = ((d, h), c);
        }
    }
    let mut out: Vec<ViaKind> = best
        .into_iter()
        .map(|((lo, hi), ((d, h), _))| ViaKind {
            from: lo,
            to: hi,
            diameter: Length(d).mil(),
            hole: Length(h).mil(),
        })
        .collect();
    if !out.iter().any(|k| k.from == 0 && k.to >= n - 1) {
        out.push(ViaKind {
            from: 0,
            to: n - 1,
            diameter: 20.0,
            hole: 10.0,
        });
    }
    out.sort_by_key(|k| (k.to - k.from, k.from));
    out
}

/// The vias that take a route from layer `a` to layer `b` at one spot:
/// one via spanning both, or microvias and buried vias stacked end to end.
/// Of the ways there, the one that spans the fewest layers wins, then the
/// one with fewest vias. Empty when there is no way.
pub fn via_chain(kinds: &[ViaKind], a: u8, b: u8) -> Vec<ViaKind> {
    let (lo, hi) = (a.min(b), a.max(b));
    let mut best: Option<(u8, usize, Vec<ViaKind>)> = None;
    fn grow(
        kinds: &[ViaKind],
        chain: &mut Vec<ViaKind>,
        span: (u8, u8),
        want: (u8, u8),
        best: &mut Option<(u8, usize, Vec<ViaKind>)>,
    ) {
        if span.0 <= want.0 && span.1 >= want.1 {
            let key = (span.1 - span.0, chain.len());
            if best.as_ref().is_none_or(|b| key < (b.0, b.1)) {
                *best = Some((key.0, key.1, chain.clone()));
            }
            return;
        }
        if chain.len() >= 4 {
            return;
        }
        for k in kinds {
            // Stacked vias meet at one layer: the next one starts where the
            // stack ends, above or below.
            let next = if k.from == span.1 && k.to > span.1 && span.1 < want.1 {
                (span.0, k.to)
            } else if k.to == span.0 && k.from < span.0 && span.0 > want.0 {
                (k.from, span.1)
            } else {
                continue;
            };
            chain.push(*k);
            grow(kinds, chain, next, want, best);
            chain.pop();
        }
    }
    for k in kinds.iter().filter(|k| k.spans(lo) || k.spans(hi)) {
        let mut chain = vec![*k];
        grow(kinds, &mut chain, (k.from, k.to), (lo, hi), &mut best);
    }
    best.map(|b| b.2).unwrap_or_default()
}

#[derive(Clone, Debug)]
pub enum Shape {
    /// A segment swept by a radius; a point when both ends are the same.
    Capsule { a: P, b: P, r: f64 },
    /// A filled convex or concave outline.
    Poly(Vec<P>),
}

impl Shape {
    pub(crate) fn bbox(&self) -> [f64; 4] {
        match self {
            Shape::Capsule { a, b, r } => [
                a[0].min(b[0]) - r,
                a[1].min(b[1]) - r,
                a[0].max(b[0]) + r,
                a[1].max(b[1]) + r,
            ],
            Shape::Poly(v) => v
                .iter()
                .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
                    [
                        b[0].min(p[0]),
                        b[1].min(p[1]),
                        b[2].max(p[0]),
                        b[3].max(p[1]),
                    ]
                }),
        }
    }

    /// Gap between this shape and a capsule (negative when they overlap).
    pub(crate) fn gap(&self, a: P, b: P, r: f64) -> f64 {
        match self {
            Shape::Capsule { a: c, b: d, r: s } => seg_seg(a, b, *c, *d) - r - s,
            Shape::Poly(v) => {
                if v.len() < 3 {
                    return f64::MAX;
                }
                if inside(a, v) || inside(b, v) {
                    return -r;
                }
                let mut best = f64::MAX;
                for i in 0..v.len() {
                    let (p, q) = (v[i], v[(i + 1) % v.len()]);
                    best = best.min(seg_seg(a, b, p, q));
                }
                best - r
            }
        }
    }
}

/// Where a new piece of copper breaks clearance.
#[derive(Clone, Debug)]
pub struct Hit {
    /// The gap found, which is less than the clearance (negative = overlap).
    pub gap: f64,
    pub net: Option<u32>,
    /// A point on the obstacle, to mark it.
    pub near: P,
}

struct Obstacle {
    /// Copper layer, or `None` for every layer.
    layer: Option<u8>,
    net: Option<u32>,
    shape: Shape,
    /// The board track it is, for shoving.
    track: Option<usize>,
    /// The board via it is, for shoving.
    via: Option<usize>,
    /// The board arc it is, for shoving.
    arc: Option<usize>,
    /// The gap to keep in place of the copper clearance (the board edge).
    own: Option<f64>,
    /// What it is in the way of (`geometry::bars`), for a keepout.
    bars: u8,
}

/// What a piece of copper in the way is, for push-and-shove: tracks,
/// vias and arcs can be moved, everything else (pads, holes) is fixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Track(usize),
    Via(usize),
    Arc(usize),
    Fixed,
}

impl Item {
    /// Whether push-and-shove can move it.
    pub fn movable(self) -> bool {
        !matches!(self, Item::Fixed)
    }
}

impl Obstacle {
    fn item(&self) -> Item {
        match (self.track, self.via, self.arc) {
            (Some(t), _, _) => Item::Track(t),
            (_, Some(v), _) => Item::Via(v),
            (_, _, Some(a)) => Item::Arc(a),
            _ => Item::Fixed,
        }
    }
}

const CELL: f64 = 100.0;
const ALL_BARS: u8 = crate::geometry::bars::ALL;

/// Other copper a route must keep clear of, indexed for quick lookups.
pub struct Obstacles {
    items: Vec<Obstacle>,
    /// Each item's bounding box, to skip far ones before the exact gap.
    boxes: Vec<[f64; 4]>,
    /// Items by layer (`ALL` for every layer) and cell.
    grid: HashMap<(u8, i32, i32), Vec<usize>>,
    /// The highest copper layer an item is on.
    top: u8,
    /// Nets whose rules ask more room of everything near them.
    net_gap: HashMap<u32, f64>,
    max_gap: f64,
    /// Clearance rules between two groups of nets, or in rooms.
    pair_gap: crate::drc::RouteGaps,
}

/// The grid layer of items on every copper layer.
const ALL: u8 = u8::MAX;

pub(crate) fn pt(p: crate::Point) -> P {
    [p.x.mil(), p.y.mil()]
}

pub(crate) fn rect(c: P, sx: f64, sy: f64, rot: f64) -> Vec<P> {
    let (s, co) = rot.to_radians().sin_cos();
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .iter()
        .map(|&(u, v)| {
            let (u, v) = (u * sx / 2.0, v * sy / 2.0);
            [c[0] + u * co - v * s, c[1] + u * s + v * co]
        })
        .collect()
}

pub(crate) fn land(
    c: P,
    shape: PadShape,
    sx: f64,
    sy: f64,
    rot: f64,
    outline: &[crate::Point],
) -> Shape {
    if outline.len() >= 3 {
        return Shape::Poly(outline.iter().map(|&p| pt(p)).collect());
    }
    match shape {
        PadShape::Round => {
            // Round pads with unequal sides are ovals: a capsule.
            let (long, short) = (sx.max(sy), sx.min(sy));
            let half = (long - short) / 2.0;
            let ang = if sx >= sy { rot } else { rot + 90.0 }.to_radians();
            let (dx, dy) = (half * ang.cos(), half * ang.sin());
            Shape::Capsule {
                a: [c[0] - dx, c[1] - dy],
                b: [c[0] + dx, c[1] + dy],
                r: short / 2.0,
            }
        }
        PadShape::Rect | PadShape::Octagon => Shape::Poly(rect(c, sx, sy, rot)),
    }
}

impl Obstacles {
    pub fn new(board: &Board) -> Self {
        let copper = board.stackup.copper_layers().count().max(1) as u8;
        let g = &board.geometry;
        let mut items = Vec::new();
        let layer_of = |l: &LayerRef| match l {
            LayerRef::Copper(i) => Some(Some(*i)),
            LayerRef::AllCopper => Some(None),
            _ => None,
        };
        for (ti, t) in g.tracks.iter().enumerate() {
            if let Some(layer) = layer_of(&t.layer) {
                items.push(Obstacle {
                    layer,
                    net: t.net,
                    shape: Shape::Capsule {
                        a: pt(t.start),
                        b: pt(t.end),
                        r: t.width.mil() / 2.0,
                    },
                    track: Some(ti),
                    via: None,
                    arc: None,
                    own: None,
                    bars: ALL_BARS,
                });
            }
        }
        for (ai, a) in g.arcs.iter().enumerate() {
            let Some(layer) = layer_of(&a.layer) else {
                continue;
            };
            let (c, r) = (pt(a.center), a.radius.mil());
            let mut sweep = (a.end_deg - a.start_deg).rem_euclid(360.0);
            if sweep == 0.0 {
                sweep = 360.0;
            }
            let n = (sweep / 10.0).ceil().max(1.0) as usize;
            let at = |i: usize| {
                let t = (a.start_deg + sweep * i as f64 / n as f64).to_radians();
                [c[0] + r * t.cos(), c[1] + r * t.sin()]
            };
            for i in 0..n {
                items.push(Obstacle {
                    layer,
                    net: a.net,
                    shape: Shape::Capsule {
                        a: at(i),
                        b: at(i + 1),
                        r: a.width.mil() / 2.0,
                    },
                    track: None,
                    via: None,
                    arc: Some(ai),
                    own: None,
                    bars: ALL_BARS,
                });
            }
        }
        for (vi, v) in g.vias.iter().enumerate() {
            let c = pt(v.at);
            let (lo, hi) = (
                v.from_layer.min(v.to_layer),
                v.from_layer.max(v.to_layer).min(copper - 1),
            );
            for l in lo..=hi {
                let d = v
                    .rings
                    .iter()
                    .find(|(rl, _)| *rl == l)
                    .map(|(_, d)| d.mil())
                    .unwrap_or(v.diameter.mil());
                items.push(Obstacle {
                    layer: Some(l),
                    net: v.net,
                    shape: Shape::Capsule {
                        a: c,
                        b: c,
                        r: d.max(v.hole.mil()) / 2.0,
                    },
                    track: None,
                    via: Some(vi),
                    arc: None,
                    own: None,
                    bars: ALL_BARS,
                });
            }
        }
        for p in &g.pads {
            let c = pt(p.at);
            let Some(layer) = layer_of(&p.layer) else {
                continue;
            };
            if p.stack.is_empty() {
                items.push(Obstacle {
                    layer,
                    net: p.net,
                    shape: land(
                        c,
                        p.shape,
                        p.size_x.mil(),
                        p.size_y.mil(),
                        p.rotation_deg,
                        &p.outline,
                    ),
                    track: None,
                    via: None,
                    arc: None,
                    own: None,
                    bars: ALL_BARS,
                });
            } else {
                for l in &p.stack {
                    items.push(Obstacle {
                        layer: Some(l.layer),
                        net: p.net,
                        shape: land(
                            c,
                            l.shape,
                            l.size_x.mil(),
                            l.size_y.mil(),
                            l.rotation_deg,
                            &l.outline,
                        ),
                        track: None,
                        via: None,
                        arc: None,
                        own: None,
                        bars: ALL_BARS,
                    });
                }
            }
            // The drilled hole goes through every layer.
            if p.hole.0 > 0 {
                items.push(Obstacle {
                    layer: None,
                    net: p.net,
                    shape: Shape::Capsule {
                        a: c,
                        b: c,
                        r: p.hole.mil() / 2.0,
                    },
                    track: None,
                    via: None,
                    arc: None,
                    own: None,
                    bars: ALL_BARS,
                });
            }
        }
        // Keepouts, for every net.
        let bar = |layer, shape, own, bars| Obstacle {
            layer,
            net: None,
            shape,
            track: None,
            via: None,
            arc: None,
            own,
            bars,
        };
        items.extend(
            (crate::keepout::all(board).into_iter()).map(|k| bar(k.layer, k.shape, None, k.bars)),
        );
        // The board's cutouts and its edge, by the edge's own rule.
        let edge = crate::pour::outline_clearance(board, None);
        for s in g.slots.iter().filter(|s| s.len() >= 3) {
            let ring = s.iter().map(|&q| pt(q)).collect();
            items.push(bar(None, Shape::Poly(ring), Some(edge), ALL_BARS));
        }
        if g.outline.len() >= 3 {
            for (i, &q) in g.outline.iter().enumerate() {
                let z = g.outline[(i + 1) % g.outline.len()];
                let (a, b) = (pt(q), pt(z));
                items.push(bar(
                    None,
                    Shape::Capsule { a, b, r: 0.0 },
                    Some(edge),
                    ALL_BARS,
                ));
            }
        }
        let mut grid: HashMap<(u8, i32, i32), Vec<usize>> = HashMap::new();
        let top = items
            .iter()
            .filter_map(|o: &Obstacle| o.layer)
            .max()
            .unwrap_or(0);
        let boxes: Vec<[f64; 4]> = items.iter().map(|o: &Obstacle| o.shape.bbox()).collect();
        for (i, &b) in boxes.iter().enumerate() {
            for gx in (b[0] / CELL).floor() as i32..=(b[2] / CELL).floor() as i32 {
                for gy in (b[1] / CELL).floor() as i32..=(b[3] / CELL).floor() as i32 {
                    let l = items[i].layer.unwrap_or(ALL);
                    grid.entry((l, gx, gy)).or_default().push(i);
                }
            }
        }
        Obstacles {
            items,
            boxes,
            grid,
            top,
            net_gap: HashMap::new(),
            max_gap: 0.0,
            pair_gap: crate::drc::route_gaps(board),
        }
        .with_max_gap()
    }

    /// Takes the rules' pair and room gaps into `max_gap`, how far a
    /// check looks.
    fn with_max_gap(mut self) -> Self {
        self.max_gap = self.max_gap.max(self.least_reach());
        self
    }

    /// The copper of `board`, where nets whose clearance rule asks more than
    /// the board's keep it from everything routed near them too.
    pub fn with_rules(board: &Board) -> Self {
        let base = board_clearance(board);
        let mut o = Self::new(board);
        o.set_net_gaps(
            (crate::drc::net_rules(board).iter().enumerate())
                .filter_map(|(n, r)| r.1.filter(|&g| g > base).map(|g| (n as u32, g)))
                .collect(),
        );
        o
    }

    /// Makes everything keep at least `gap` (mil) from the copper of each
    /// net listed, whatever clearance a check asks for.
    pub fn set_net_gaps(&mut self, gaps: HashMap<u32, f64>) {
        self.max_gap = gaps.values().copied().fold(self.least_reach(), f64::max);
        self.net_gap = gaps;
    }

    /// How far a check looks whatever clearance it asks for.
    fn least_reach(&self) -> f64 {
        let own = self.items.iter().filter_map(|o| o.own);
        own.fold(self.pair_gap.max_gap(), f64::max)
    }

    /// Adds copper placed since the board was read: a capsule on `layer`,
    /// or on every layer for `None` (a through via).
    pub fn add(&mut self, layer: Option<u8>, a: P, b: P, r: f64, net: Option<u32>) {
        let shape = Shape::Capsule { a, b, r };
        let bb = shape.bbox();
        let i = self.items.len();
        self.items.push(Obstacle {
            layer,
            net,
            shape,
            track: None,
            via: None,
            arc: None,
            own: None,
            bars: ALL_BARS,
        });
        self.boxes.push(bb);
        for gx in (bb[0] / CELL).floor() as i32..=(bb[2] / CELL).floor() as i32 {
            for gy in (bb[1] / CELL).floor() as i32..=(bb[3] / CELL).floor() as i32 {
                self.grid
                    .entry((layer.unwrap_or(ALL), gx, gy))
                    .or_default()
                    .push(i);
            }
        }
        if let Some(l) = layer {
            self.top = self.top.max(l);
        }
    }

    /// The worst clearance break for a track from `a` to `b` of width `w`
    /// on `layer` carrying `net`, if any copper of another net is closer
    /// than `clearance`.
    pub fn check_track(
        &self,
        layer: u8,
        a: P,
        b: P,
        w: f64,
        net: Option<u32>,
        clearance: f64,
    ) -> Option<Hit> {
        self.check(Some(layer), a, b, w / 2.0, &[net], clearance)
    }

    /// As [`Obstacles::check_track`] for one track of a pair: copper of
    /// either net of the pair is not an obstacle.
    pub fn check_pair_track(
        &self,
        layer: u8,
        a: P,
        b: P,
        w: f64,
        nets: &[Option<u32>],
        clearance: f64,
    ) -> Option<Hit> {
        self.check(Some(layer), a, b, w / 2.0, nets, clearance)
    }

    /// A through via of a pair.
    pub fn check_pair_via(
        &self,
        c: P,
        d: f64,
        nets: &[Option<u32>],
        clearance: f64,
    ) -> Option<Hit> {
        self.check(None, c, c, d / 2.0, nets, clearance)
    }

    /// The same for a via of diameter `d` at `c` on copper layers
    /// `from..=to` only.
    pub fn check_span_via(
        &self,
        c: P,
        d: f64,
        nets: &[Option<u32>],
        clearance: f64,
        from: u8,
        to: u8,
    ) -> Option<Hit> {
        (from..=to)
            .filter_map(|l| self.check(Some(l), c, c, d / 2.0, nets, clearance))
            .min_by(|a, b| a.gap.total_cmp(&b.gap))
    }

    /// The same for a through via of diameter `d` at `c`.
    pub fn check_via(&self, c: P, d: f64, net: Option<u32>, clearance: f64) -> Option<Hit> {
        self.check(None, c, c, d / 2.0, &[net], clearance)
    }

    fn check(
        &self,
        layer: Option<u8>,
        a: P,
        b: P,
        r: f64,
        nets: &[Option<u32>],
        clearance: f64,
    ) -> Option<Hit> {
        self.check_skip(layer, a, b, r, nets, clearance, &|_| false)
    }

    /// Whether a capsule on `layer` keeps clearance, leaving out the board
    /// tracks `skip` names (tracks being shoved).
    #[allow(clippy::too_many_arguments)]
    pub fn clear(
        &self,
        layer: u8,
        a: P,
        b: P,
        r: f64,
        nets: &[Option<u32>],
        clearance: f64,
        skip: &dyn Fn(usize) -> bool,
    ) -> bool {
        self.check_skip(Some(layer), a, b, r, nets, clearance, skip)
            .is_none()
    }

    /// Calls `f` with what each piece of copper closer than `clearance`
    /// to a capsule on `layer` (every layer for `None`) is, its net and
    /// the gap, leaving out copper of `nets`.
    #[allow(clippy::too_many_arguments)]
    pub fn hits(
        &self,
        layer: Option<u8>,
        a: P,
        b: P,
        r: f64,
        nets: &[Option<u32>],
        clearance: f64,
        f: &mut dyn FnMut(Item, Option<u32>, f64),
    ) {
        self.visit(layer, a, b, r, nets, clearance, &mut |o: &Obstacle, gap| {
            f(o.item(), o.net, gap)
        });
    }

    /// Whether a capsule keeps clearance from everything but what `skip`
    /// names.
    #[allow(clippy::too_many_arguments)]
    pub fn clear_items(
        &self,
        layer: Option<u8>,
        a: P,
        b: P,
        r: f64,
        nets: &[Option<u32>],
        clearance: f64,
        skip: &dyn Fn(Item) -> bool,
    ) -> bool {
        let mut ok = true;
        self.visit(layer, a, b, r, nets, clearance, &mut |o: &Obstacle, _| {
            if !skip(o.item()) {
                ok = false;
            }
        });
        ok
    }

    /// The extra room rules ask around `net`'s copper, if more than
    /// `clearance`.
    pub fn net_gap(&self, net: Option<u32>, clearance: f64) -> f64 {
        net.and_then(|n| self.net_gap.get(&n))
            .map_or(clearance, |&g| g.max(clearance))
    }

    /// Board tracks on `layer` of nets other than `nets` closer than
    /// `clearance` to a capsule: the tracks a shove would move.
    #[allow(clippy::too_many_arguments)]
    pub fn tracks_hit(
        &self,
        layer: u8,
        a: P,
        b: P,
        r: f64,
        nets: &[Option<u32>],
        clearance: f64,
        out: &mut Vec<usize>,
    ) -> bool {
        // True when everything in the way is a track.
        let mut only_tracks = true;
        self.visit(
            Some(layer),
            a,
            b,
            r,
            nets,
            clearance,
            &mut |o: &Obstacle, _| match o.track {
                Some(t) => {
                    if !out.contains(&t) {
                        out.push(t);
                    }
                }
                None => only_tracks = false,
            },
        );
        only_tracks
    }

    #[allow(clippy::too_many_arguments)]
    fn check_skip(
        &self,
        layer: Option<u8>,
        a: P,
        b: P,
        r: f64,
        nets: &[Option<u32>],
        clearance: f64,
        skip: &dyn Fn(usize) -> bool,
    ) -> Option<Hit> {
        let mut worst: Option<Hit> = None;
        self.visit(layer, a, b, r, nets, clearance, &mut |o: &Obstacle, gap| {
            if o.track.is_some_and(skip) {
                return;
            }
            if worst.as_ref().is_none_or(|w| gap < w.gap) {
                let near = match &o.shape {
                    Shape::Capsule { a: c, b: d, .. } => closest_on(a, b, *c, *d),
                    Shape::Poly(v) => {
                        let n = v.len().max(1) as f64;
                        v.iter()
                            .fold([0.0, 0.0], |s, p| [s[0] + p[0] / n, s[1] + p[1] / n])
                    }
                };
                worst = Some(Hit {
                    gap,
                    net: o.net,
                    near,
                });
            }
        });
        worst
    }

    /// Calls `f` with each obstacle closer than `clearance` and its gap.
    #[allow(clippy::too_many_arguments)]
    fn visit(
        &self,
        layer: Option<u8>,
        a: P,
        b: P,
        r: f64,
        nets: &[Option<u32>],
        clearance: f64,
        f: &mut dyn FnMut(&Obstacle, f64),
    ) {
        // A capsule of no length is a via.
        let kind = match a == b {
            true => crate::geometry::bars::VIA,
            false => crate::geometry::bars::TRACK,
        };
        let reach = r + clearance.max(self.max_gap);
        let (x0, y0) = (a[0].min(b[0]) - reach, a[1].min(b[1]) - reach);
        let (x1, y1) = (a[0].max(b[0]) + reach, a[1].max(b[1]) + reach);
        let (gx0, gx1) = ((x0 / CELL).floor() as i32, (x1 / CELL).floor() as i32);
        let (gy0, gy1) = ((y0 / CELL).floor() as i32, (y1 / CELL).floor() as i32);
        // An item in several cells is seen once; one cell needs no check
        // (the walkaround asks about short steps by the thousand).
        let one = gx0 == gx1 && gy0 == gy1;
        let mut seen = std::collections::HashSet::new();
        let layers = match layer {
            Some(l) => l..=l,
            None => 0..=self.top,
        };
        for l in layers.chain([ALL]) {
            for gx in gx0..=gx1 {
                for gy in gy0..=gy1 {
                    let Some(list) = self.grid.get(&(l, gx, gy)) else {
                        continue;
                    };
                    for &i in list {
                        if !one && !seen.insert(i) {
                            continue;
                        }
                        let o = &self.items[i];
                        if o.bars & kind == 0 {
                            continue;
                        }
                        if o.net.is_some() && nets.contains(&o.net) {
                            continue;
                        }
                        if let (Some(l), Some(ol)) = (layer, o.layer) {
                            if l != ol {
                                continue;
                            }
                        }
                        let bb = self.boxes[i];
                        if bb[0] > x1 || bb[2] < x0 || bb[1] > y1 || bb[3] < y0 {
                            continue;
                        }
                        let gap = o.shape.gap(a, b, r);
                        if let Some(own) = o.own {
                            if gap < own - 1e-3 {
                                f(o, gap);
                            }
                            continue;
                        }
                        let mut need = match o.net.and_then(|n| self.net_gap.get(&n)) {
                            Some(&g) => g.max(clearance),
                            None => clearance,
                        };
                        if !self.pair_gap.is_empty() {
                            let bb = [
                                a[0].min(b[0]) - r,
                                a[1].min(b[1]) - r,
                                a[0].max(b[0]) + r,
                                a[1].max(b[1]) + r,
                            ];
                            for &m in nets {
                                need = need.max(self.pair_gap.between(m, o.net, bb));
                            }
                        }
                        if gap < need - 1e-3 {
                            f(o, gap);
                        }
                    }
                }
            }
        }
    }
}

/// The point of segment c-d nearest segment a-b, to mark where a long
/// track is in the way rather than its middle.
fn closest_on(a: P, b: P, c: P, d: P) -> P {
    let foot = |p: P| {
        let (dx, dy) = (d[0] - c[0], d[1] - c[1]);
        let l = dx * dx + dy * dy;
        let t = if l > 0.0 {
            (((p[0] - c[0]) * dx + (p[1] - c[1]) * dy) / l).clamp(0.0, 1.0)
        } else {
            0.0
        };
        [c[0] + t * dx, c[1] + t * dy]
    };
    if seg_seg(a, b, c, d) == 0.0 {
        if let Some(x) = line_cross(a, b, c, d) {
            return x;
        }
    }
    [foot(a), foot(b), c, d]
        .into_iter()
        .min_by(|p, q| point_seg(*p, a, b).total_cmp(&point_seg(*q, a, b)))
        .unwrap_or(c)
}

pub(crate) fn point_seg(p: P, a: P, b: P) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l = dx * dx + dy * dy;
    let t = if l > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy))
}

fn cross(o: P, a: P, b: P) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

pub(crate) fn seg_seg(a: P, b: P, c: P, d: P) -> f64 {
    let (d1, d2) = (cross(c, d, a), cross(c, d, b));
    let (d3, d4) = (cross(a, b, c), cross(a, b, d));
    if d1 * d2 < 0.0 && d3 * d4 < 0.0 {
        return 0.0;
    }
    point_seg(a, c, d)
        .min(point_seg(b, c, d))
        .min(point_seg(c, a, b))
        .min(point_seg(d, a, b))
}

pub(crate) fn inside(p: P, v: &[P]) -> bool {
    let mut odd = false;
    let mut j = v.len() - 1;
    for i in 0..v.len() {
        let (a, b) = (v[i], v[j]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            odd = !odd;
        }
        j = i;
    }
    odd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_are_45() {
        let p = path45([0.0, 0.0], [100.0, 40.0], false);
        assert_eq!(p, vec![[60.0, 0.0], [100.0, 40.0]]);
        let p = path45([0.0, 0.0], [100.0, 40.0], true);
        assert_eq!(p, vec![[40.0, 40.0], [100.0, 40.0]]);
        let p = path45([0.0, 0.0], [-30.0, -90.0], false);
        assert_eq!(p, vec![[0.0, -60.0], [-30.0, -90.0]]);
        assert_eq!(path45([0.0, 0.0], [50.0, 0.0], false).len(), 1);
    }

    #[test]
    fn round_corners() {
        // 90° arc: quarter circle of radius 40 tangent to both legs.
        let v = corner_path([0.0, 0.0], [100.0, 40.0], Corner::Arc90, false, 1.0);
        assert_eq!(v.len(), 2);
        let Piece::Arc { c, r, from, to, .. } = v[1] else {
            panic!("{v:?}")
        };
        assert!(
            (r - 40.0).abs() < 1e-9 && (c[0] - 60.0).abs() < 1e-9 && (c[1] - 40.0).abs() < 1e-9
        );
        assert!((from[0] - 60.0).abs() < 1e-9 && (to[1] - 40.0).abs() < 1e-9);
        let ch = v[1].chords();
        assert_eq!(ch.first().unwrap().0, from);
        assert_eq!(ch.last().unwrap().1, to);
        assert!((v[1].length() - 40.0 * std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        // 45° arc ends where the route ends.
        let v = corner_path([0.0, 0.0], [100.0, 40.0], Corner::Arc45, false, 1.0);
        assert_eq!(v.last().unwrap().end(), [100.0, 40.0]);
        assert_eq!(
            corner_path([0.0, 0.0], [10.0, 30.0], Corner::Any, false, 1.0).len(),
            1
        );
        assert_eq!(
            corner_path([0.0, 0.0], [10.0, 30.0], Corner::Line90, true, 1.0)[0],
            Piece::Line([0.0, 0.0], [0.0, 30.0])
        );
    }

    #[test]
    fn meanders_add_the_length_asked() {
        let (v, added) = meander([0.0, 0.0], [1000.0, 0.0], 150.0, 40.0, 30.0, false);
        let total: f64 = v.iter().map(|p| p.length()).sum();
        assert!((added - 150.0).abs() < 1e-9);
        assert!((total - 1150.0).abs() < 1e-6);
        assert_eq!(v.first().unwrap().start(), [0.0, 0.0]);
        assert_eq!(v.last().unwrap().end(), [1000.0, 0.0]);
        // Too short a track: as much as fits.
        let (_, added) = meander([0.0, 0.0], [100.0, 0.0], 500.0, 40.0, 30.0, true);
        assert!((added - 80.0).abs() < 1e-9);
    }

    #[test]
    fn every_tuning_shape_adds_the_length_asked() {
        let mut shapes = Vec::new();
        for style in TuneStyle::ALL {
            for (round, angle, size) in [
                (false, 45.0, 0.5),
                (false, 30.0, 1.0),
                (false, 60.0, 0.3),
                (true, 45.0, 1.0),
                (true, 45.0, 0.4),
            ] {
                shapes.push(TuneShape {
                    style,
                    round,
                    angle,
                    size,
                });
            }
        }
        for shape in shapes {
            for flip in [false, true] {
                // One trombone needs a taller detour for the same length.
                let amp = if shape.style == TuneStyle::Trombone {
                    150.0
                } else {
                    40.0
                };
                let (v, added) =
                    tune_pattern([0.0, 0.0], [1000.0, 0.0], 150.0, amp, 30.0, flip, shape);
                let total: f64 = v.iter().map(|p| p.length()).sum();
                assert!((added - 150.0).abs() < 1e-3, "{shape:?}: {added}");
                assert!((total - 1150.0).abs() < 1e-3, "{shape:?}: {total}");
                assert_eq!(v.first().unwrap().start(), [0.0, 0.0]);
                let e = v.last().unwrap().end();
                assert!((e[0] - 1000.0).abs() < 1e-9 && e[1].abs() < 1e-9);
                for w in v.windows(2) {
                    let (p, q) = (w[0].end(), w[1].start());
                    assert!((p[0] - q[0]).hypot(p[1] - q[1]) < 1e-6, "{shape:?} gap");
                    // No square bends.
                    if let (Piece::Line(a, b), Piece::Line(c, d)) = (w[0], w[1]) {
                        let (x, y) = ([b[0] - a[0], b[1] - a[1]], [d[0] - c[0], d[1] - c[1]]);
                        let cos =
                            (x[0] * y[0] + x[1] * y[1]) / (x[0].hypot(x[1]) * y[0].hypot(y[1]));
                        assert!(cos.abs() > 0.05, "{shape:?}: square bend at {b:?}");
                    }
                }
                for p in &v {
                    for (s, _) in p.chords() {
                        assert!(s[1].abs() <= amp + 1e-6, "{shape:?} too high");
                    }
                }
                assert_eq!(
                    shape.round,
                    v.iter().any(|p| matches!(p, Piece::Arc { .. })),
                    "{shape:?}"
                );
            }
        }
        // A 30° miter runs at 30° to the track.
        let shape = TuneShape {
            angle: 30.0,
            size: 1.0,
            ..Default::default()
        };
        let (v, _) = tune_pattern([0.0, 0.0], [1000.0, 0.0], 100.0, 40.0, 30.0, false, shape);
        let Piece::Line(a, b) = v[1] else { panic!() };
        let deg = (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees();
        assert!((deg - 30.0).abs() < 1e-6, "{deg}");
    }

    /// A run of 4 mil between two bends to the same side: the inner lane
    /// of a pair has no room for it, and goes straight to the next run.
    #[test]
    fn offset_lanes_do_not_turn_back() {
        let c = vec![
            Piece::Line([0.0, 0.0], [100.0, 0.0]),
            Piece::Line([100.0, 0.0], [103.0, 3.0]),
            Piece::Line([103.0, 3.0], [103.0, 100.0]),
        ];
        for d in [7.0, -7.0, 20.0, -20.0] {
            let v = offset(&c, d);
            for w in v.windows(2) {
                assert!(w[0].end() == w[1].start(), "{d}: {v:?}");
                let k = |p: &Piece| [p.end()[0] - p.start()[0], p.end()[1] - p.start()[1]];
                let (a, b) = (k(&w[0]), k(&w[1]));
                assert!(a[0] * b[0] + a[1] * b[1] > -1e-9, "{d}: {v:?}");
            }
        }
        // Inside, two runs; outside, the short one too.
        assert_eq!(offset(&c, 7.0).len(), 2);
        assert!((offset(&c, 7.0)[0].end()[0] - 96.0).abs() < 1e-9);
        assert_eq!(offset(&c, -7.0).len(), 3);
    }

    #[test]
    fn pair_offsets() {
        // An L: right then up. The left track (+d) runs inside the corner.
        let c = vec![
            Piece::Line([0.0, 0.0], [100.0, 0.0]),
            Piece::Line([100.0, 0.0], [100.0, 100.0]),
        ];
        let l = offset(&c, 5.0);
        assert_eq!(
            l,
            vec![
                Piece::Line([0.0, 5.0], [95.0, 5.0]),
                Piece::Line([95.0, 5.0], [95.0, 100.0]),
            ]
        );
        let r = offset(&c, -5.0);
        assert_eq!(r[0].end(), [105.0, -5.0]);
        // Round corners keep their centre: the inner track has the smaller radius.
        let arc = corner_path([0.0, 0.0], [100.0, 40.0], Corner::Arc90, false, 1.0);
        let inner = offset(&arc, 5.0);
        let Piece::Arc { r, .. } = inner[1] else {
            panic!()
        };
        assert!((r - 35.0).abs() < 1e-9);
        assert!((inner[0].end()[0] - inner[1].start()[0]).abs() < 1e-9);
        let outer = offset(&arc, -5.0);
        let Piece::Arc { r, .. } = outer[1] else {
            panic!()
        };
        assert!((r - 45.0).abs() < 1e-9);
    }

    #[test]
    fn gaps() {
        let s = Shape::Capsule {
            a: [0.0, 0.0],
            b: [100.0, 0.0],
            r: 5.0,
        };
        // Parallel track 20 mil away centre to centre, both 10 mil wide.
        assert!((s.gap([0.0, 20.0], [100.0, 20.0], 5.0) - 10.0).abs() < 1e-9);
        // Crossing.
        assert!(s.gap([50.0, -50.0], [50.0, 50.0], 5.0) < 0.0);
        let r = Shape::Poly(rect([0.0, 0.0], 20.0, 10.0, 0.0));
        assert!((r.gap([0.0, 15.0], [0.0, 15.0], 2.0) - 8.0).abs() < 1e-9);
        assert!(r.gap([0.0, 0.0], [1.0, 0.0], 2.0) < 0.0);
    }

    #[test]
    fn via_chains_pick_the_narrowest_stack() {
        let k = |from, to| ViaKind {
            from,
            to,
            diameter: 10.0,
            hole: 4.0,
        };
        // An HDI board: microvias 0-1, 1-2, 7-8, 8-9, buried 2-7, through.
        let kinds = [k(0, 1), k(1, 2), k(2, 7), k(7, 8), k(8, 9), k(0, 9)];
        let spans = |a, b| -> Vec<(u8, u8)> {
            via_chain(&kinds, a, b)
                .iter()
                .map(|v| (v.from, v.to))
                .collect()
        };
        assert_eq!(spans(0, 1), vec![(0, 1)]);
        assert_eq!(spans(1, 0), vec![(0, 1)]);
        assert_eq!(spans(0, 2), vec![(0, 1), (1, 2)]);
        assert_eq!(spans(3, 4), vec![(2, 7)]);
        assert_eq!(spans(0, 3), vec![(0, 1), (1, 2), (2, 7)]);
        assert_eq!(spans(9, 7), vec![(7, 8), (8, 9)]);
        // Top to bottom: the through via, not a stack of five.
        assert_eq!(spans(0, 9), vec![(0, 9)]);
        // Only a through via: always it.
        assert_eq!(via_chain(&[k(0, 3)], 1, 2).len(), 1);
        assert!(via_chain(&[k(0, 1)], 1, 2).is_empty());
        assert_eq!(k(0, 1).kind_name(10), "microvia");
        assert_eq!(k(2, 7).kind_name(10), "buried");
        assert_eq!(k(0, 9).kind_name(10), "through");
        assert_eq!(k(0, 3).kind_name(10), "blind");
    }
}
