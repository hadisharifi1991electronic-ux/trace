//! Alignment guides while a part is dragged: it falls into line with the
//! parts round it (left, middle or right edge; bottom, middle or top), into
//! the gap its row already has, and onto the pin it connects to, so that
//! the track between them runs straight.

use trace_core::{Board, Side};

type P = [f64; 2];
/// x0, y0, x1, y1, mil.
type Area = [f64; 4];

/// The part is lined up with at most this many of the nearest others: on a
/// full board there would be a line every few mils.
const NEAREST: usize = 12;
/// A pin further away than this (mil) is not lined up with.
const PIN_REACH: f64 = 800.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Edges or middles of parts on one line.
    Line,
    /// A pin level with the pin it connects to.
    Pin,
    /// One of the equal gaps in a row.
    Gap,
}

/// A line to draw; a gap carries its size.
#[derive(Clone, Copy, Debug)]
pub struct Guide {
    pub kind: Kind,
    pub ends: [P; 2],
    pub size: f64,
}

/// Where every part's pads are: worked out once, when a part is picked up.
#[derive(Default)]
pub struct Field {
    others: Vec<(Side, Area)>,
    /// The corners of its own pads, in the part's frame.
    pub corners: Vec<P>,
}

pub fn hull(pts: impl Iterator<Item = P>) -> Option<Area> {
    pts.fold(None, |b: Option<Area>, p| {
        let b = b.unwrap_or([p[0], p[1], p[0], p[1]]);
        Some([
            b[0].min(p[0]),
            b[1].min(p[1]),
            b[2].max(p[0]),
            b[3].max(p[1]),
        ])
    })
}

fn pad_corners(p: &trace_core::Pad) -> [P; 4] {
    let (s, c) = p.rotation_deg.to_radians().sin_cos();
    let (x, y) = (p.size_x.mil() / 2.0, p.size_y.mil() / 2.0);
    let at = [p.at.x.mil(), p.at.y.mil()];
    [[x, y], [-x, y], [x, -y], [-x, -y]]
        .map(|[u, v]| [at[0] + u * c - v * s, at[1] + u * s + v * c])
}

impl Field {
    pub fn new(board: &Board, index: usize, from: &trace_core::place::Placement) -> Field {
        let mut parts: Vec<Vec<P>> = vec![Vec::new(); board.components.len()];
        for p in &board.geometry.pads {
            if let Some(l) = p.component.and_then(|c| parts.get_mut(c as usize)) {
                l.extend(pad_corners(p));
            }
        }
        let corners = (parts.get(index).into_iter().flatten())
            .map(|p| from.to_local(*p))
            .collect();
        let others = (parts.iter().zip(&board.components).enumerate())
            .filter(|(i, _)| *i != index)
            .filter_map(|(_, (p, c))| Some((c.side, hull(p.iter().copied())?)))
            .collect();
        Field { others, corners }
    }

    /// The parts of one side nearest to `me`, nearest first.
    fn near(&self, me: Area, side: Side) -> Vec<Area> {
        let gap = |b: &Area| {
            let d = |k: usize| (b[k] - me[k + 2]).max(me[k] - b[k + 2]).max(0.0);
            d(0).hypot(d(1))
        };
        let mut v: Vec<Area> = (self.others.iter())
            .filter(|o| o.0 == side)
            .map(|o| o.1)
            .collect();
        v.sort_by(|a, b| gap(a).total_cmp(&gap(b)));
        v.truncate(NEAREST);
        v
    }

    /// How far to shift the part, at most `tol` along each axis, to fall
    /// into line; None along an axis with nothing near.
    pub fn snap(&self, me: Area, side: Side, pins: &[(P, P)], tol: f64) -> [Option<f64>; 2] {
        let near = self.near(me, side);
        let mut out = [None; 2];
        let mut me = me;
        for k in 0..2 {
            let mut best: Option<(f64, f64)> = None;
            // A pin counts for more than an edge, an edge than a gap.
            let mut offer = |d: f64, rank: f64| {
                let cost = d.abs() + rank * 0.15 * tol;
                if d.abs() <= tol && best.is_none_or(|b| cost < b.0) {
                    best = Some((cost, d));
                }
            };
            for (a, b) in pins {
                if (a[1 - k] - b[1 - k]).abs() < PIN_REACH {
                    offer(b[k] - a[k], 0.0);
                }
            }
            for b in &near {
                offer((b[k] + b[k + 2] - me[k] - me[k + 2]) / 2.0, 1.0);
                offer(b[k] - me[k], 1.0);
                offer(b[k + 2] - me[k + 2], 1.0);
            }
            for (_, d, _) in gaps(&near, me, k) {
                offer(d, 2.0);
            }
            if let Some((_, d)) = best {
                out[k] = Some(d);
                me[k] += d;
                me[k + 2] += d;
            }
        }
        out
    }

    /// The lines the part is on where it is now.
    pub fn lines(&self, me: Area, side: Side, pins: &[(P, P)]) -> Vec<Guide> {
        let near = self.near(me, side);
        let same = |a: f64, b: f64| (a - b).abs() < 0.02;
        let mut out = Vec::new();
        for k in 0..2 {
            let pt = |along: f64, across: f64| {
                if k == 0 {
                    [along, across]
                } else {
                    [across, along]
                }
            };
            let of = |b: &Area| [b[k], (b[k] + b[k + 2]) / 2.0, b[k + 2]];
            let mine = of(&me);
            // Middles first: parts of one size are on all three lines.
            for i in [1, 0, 2] {
                let on: Vec<&Area> = near.iter().filter(|b| same(of(b)[i], mine[i])).collect();
                if on.is_empty() {
                    continue;
                }
                let (lo, hi) = on.iter().fold((me[1 - k], me[3 - k]), |(l, h), b| {
                    (l.min(b[1 - k]), h.max(b[3 - k]))
                });
                out.push(Guide {
                    kind: Kind::Line,
                    ends: [pt(mine[i], lo - 15.0), pt(mine[i], hi + 15.0)],
                    size: 0.0,
                });
                if i == 1 {
                    break;
                }
            }
            for (a, b) in pins {
                if same(a[k], b[k]) && (a[1 - k] - b[1 - k]).abs() < PIN_REACH {
                    out.push(Guide {
                        kind: Kind::Pin,
                        ends: [*a, *b],
                        size: 0.0,
                    });
                }
            }
            if let Some((g, _, spans)) = (gaps(&near, me, k).into_iter()).find(|g| same(g.1, 0.0)) {
                let y = (me[1 - k] + me[3 - k]) / 2.0;
                out.extend(spans.into_iter().map(|(a, b)| Guide {
                    kind: Kind::Gap,
                    ends: [pt(a, y), pt(b, y)],
                    size: g,
                }));
            }
        }
        out
    }
}

/// The equal gaps `me` could make in its row along axis `k`: the gap, the
/// shift that makes it, and where the gaps then lie.
#[allow(clippy::type_complexity)]
fn gaps(near: &[Area], me: Area, k: usize) -> Vec<(f64, f64, Vec<(f64, f64)>)> {
    let mut row: Vec<&Area> = (near.iter())
        .filter(|b| b[1 - k] < me[3 - k] && b[3 - k] > me[1 - k])
        .collect();
    row.sort_by(|a, b| a[k].total_cmp(&b[k]));
    let size = me[k + 2] - me[k];
    let mid = (me[k] + me[k + 2]) / 2.0;
    let mut out = Vec::new();
    for (i, w) in row.windows(2).enumerate() {
        let (a, b) = (w[0], w[1]);
        let g = b[k] - a[k + 2];
        if g <= 0.5 {
            continue;
        }
        // Between the two.
        if mid > a[k + 2] && mid < b[k] {
            let e = (g - size) / 2.0;
            if e > 0.0 {
                let lo = a[k + 2] + e;
                let spans = vec![(a[k + 2], lo), (lo + size, b[k])];
                out.push((e, lo - me[k], spans));
            }
            continue;
        }
        // After the second, or before the first, with their gap again.
        let free_to = row.get(i + 2).map_or(f64::MAX, |n| n[k]);
        if mid > b[k + 2] && mid < free_to {
            let lo = b[k + 2] + g;
            out.push((g, lo - me[k], vec![(a[k + 2], b[k]), (b[k + 2], lo)]));
        }
        let free_from = i.checked_sub(1).map_or(f64::MIN, |p| row[p][k + 2]);
        if mid < a[k] && mid > free_from {
            let hi = a[k] - g;
            out.push((g, hi - me[k + 2], vec![(hi, a[k]), (a[k + 2], b[k])]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(b: &[Area]) -> Field {
        Field {
            others: b.iter().map(|b| (Side::Top, *b)).collect(),
            corners: Vec::new(),
        }
    }

    #[test]
    fn a_part_falls_into_line_and_into_the_row_s_gap() {
        // Two parts 40 wide with 30 between them; a third to the right.
        let f = field(&[[0.0, 0.0, 40.0, 20.0], [70.0, 0.0, 110.0, 20.0]]);
        let me = [143.0, 2.0, 183.0, 22.0];
        let d = f.snap(me, Side::Top, &[], 6.0);
        assert_eq!(d, [Some(-3.0), Some(-2.0)]);
        let there = [140.0, 0.0, 180.0, 20.0];
        let g = f.lines(there, Side::Top, &[]);
        let gap: Vec<_> = g.iter().filter(|g| g.kind == Kind::Gap).collect();
        assert_eq!(gap.len(), 2);
        assert!(gap.iter().all(|g| (g.size - 30.0).abs() < 1e-9));
        assert_eq!(g.iter().filter(|g| g.kind == Kind::Line).count(), 1);
        // Nothing within reach, or on the other side of the board.
        let far = [160.0, 60.0, 200.0, 80.0];
        assert_eq!(f.snap(far, Side::Top, &[], 6.0), [None, None]);
        assert_eq!(f.snap(me, Side::Bottom, &[], 6.0), [None, None]);
    }

    #[test]
    fn it_goes_to_the_middle_between_two() {
        let f = field(&[[0.0, 0.0, 40.0, 20.0], [150.0, 0.0, 190.0, 20.0]]);
        let me = [72.0, 0.0, 112.0, 20.0];
        assert_eq!(f.snap(me, Side::Top, &[], 6.0)[0], Some(3.0));
    }

    #[test]
    fn its_pin_is_put_level_with_its_partner() {
        // The edge is half a mil nearer than the pin: the pin wins.
        let f = field(&[[0.0, 100.0, 80.0, 140.0]]);
        let me = [3.5, 0.0, 33.5, 20.0];
        let pins = [([8.0, 10.0], [4.0, 120.0])];
        assert_eq!(f.snap(me, Side::Top, &pins, 6.0)[0], Some(-4.0));
        let pins = [([4.0, 10.0], [4.0, 120.0])];
        let g = f.lines([-1.0, 0.0, 29.0, 20.0], Side::Top, &pins);
        assert!(g.iter().any(|g| g.kind == Kind::Pin));
    }
}
