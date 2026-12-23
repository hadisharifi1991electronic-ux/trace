//! Shapes on the way from KiCad (mm, y down) to a board (y up).

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use trace_core::{Length, Point};

/// A point in mm with y up.
pub type P = [f64; 2];

/// Curves are drawn in chords this close to them, as KiCad's own (mm).
const ERROR: f64 = 0.005;

pub fn mm(v: f64) -> Length {
    // Far outside any board, but safe to add and square.
    Length::from_mm(v.clamp(-1e6, 1e6))
}

pub fn point(p: P) -> Point {
    Point {
        x: mm(p[0]),
        y: mm(p[1]),
    }
}

pub fn points(r: &[P]) -> Vec<Point> {
    r.iter().copied().map(point).collect()
}

/// A part's or pad's own axes on the board.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// Its origin, y up.
    pub at: P,
    pub deg: f64,
}

impl Frame {
    pub const BOARD: Frame = Frame {
        at: [0.0, 0.0],
        deg: 0.0,
    };

    /// A point as the file has it (y down), on the board.
    pub fn put(&self, p: P) -> P {
        let (s, c) = turn(self.deg);
        let (x, y) = (p[0], -p[1]);
        [self.at[0] + x * c - y * s, self.at[1] + x * s + y * c]
    }
}

/// Sine and cosine, exact at the quarter turns.
pub fn turn(deg: f64) -> (f64, f64) {
    match deg.rem_euclid(360.0) {
        0.0 => (0.0, 1.0),
        90.0 => (1.0, 0.0),
        180.0 => (0.0, -1.0),
        270.0 => (-1.0, 0.0),
        d => d.to_radians().sin_cos(),
    }
}

/// An arc, counter-clockwise from `from` to `to` (degrees).
#[derive(Clone, Copy, Debug)]
pub struct Bow {
    pub c: P,
    pub r: f64,
    pub from: f64,
    pub to: f64,
}

pub fn dist(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl Bow {
    /// Through three points; `None` where they lie on a line.
    pub fn through(a: P, m: P, b: P) -> Option<Bow> {
        let (bx, by) = (m[0] - a[0], m[1] - a[1]);
        let (cx, cy) = (b[0] - a[0], b[1] - a[1]);
        let d = 2.0 * (bx * cy - by * cx);
        let span = dist(a, m).max(dist(a, b));
        if d.abs() < 1e-9 * span.max(1e-3) {
            return None;
        }
        let (b2, c2) = (bx * bx + by * by, cx * cx + cy * cy);
        let c = [
            a[0] + (cy * b2 - by * c2) / d,
            a[1] + (bx * c2 - cx * b2) / d,
        ];
        let ang = |p: P| (p[1] - c[1]).atan2(p[0] - c[0]).to_degrees();
        let (from, to) = if d > 0.0 {
            (ang(a), ang(b))
        } else {
            (ang(b), ang(a))
        };
        Some(Bow {
            c,
            r: dist(a, c),
            from: from.rem_euclid(360.0),
            to: to.rem_euclid(360.0),
        })
    }

    pub fn circle(c: P, r: f64) -> Bow {
        Bow {
            c,
            r,
            from: 0.0,
            to: 360.0,
        }
    }

    pub fn sweep(&self) -> f64 {
        let s = (self.to - self.from).rem_euclid(360.0);
        if s < 1e-9 {
            360.0
        } else {
            s
        }
    }

    /// The arc in chords, both ends included.
    pub fn chords(&self) -> Vec<P> {
        let sweep = self.sweep();
        let n = steps(self.r, sweep);
        (0..=n)
            .map(|i| {
                let (s, c) = turn(self.from + sweep * i as f64 / n as f64);
                [self.c[0] + self.r * c, self.c[1] + self.r * s]
            })
            .collect()
    }
}

/// Chords for `sweep` degrees of a circle.
fn steps(r: f64, sweep: f64) -> usize {
    let one = if r > ERROR * 1.01 {
        2.0 * (1.0 - ERROR / r).acos().to_degrees()
    } else {
        90.0
    };
    (sweep / one.clamp(2.0, 45.0)).ceil().max(1.0) as usize
}

/// A cubic curve in chords.
pub fn bezier(p: &[P]) -> Vec<P> {
    let &[a, b, c, d] = p else { return p.to_vec() };
    let long = dist(a, b) + dist(b, c) + dist(c, d);
    let n = ((long / 0.1).sqrt() * 2.0).ceil().clamp(8.0, 100.0) as usize;
    (0..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let u = 1.0 - t;
            let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            std::array::from_fn(|k| w[0] * a[k] + w[1] * b[k] + w[2] * c[k] + w[3] * d[k])
        })
        .collect()
}

/// A rectangle of `w` by `h` about 0,0 with its corners rounded by `r` or
/// cut off by `cut`, each corner's `cut` its own: bottom left, bottom
/// right, top right, top left. Counter-clockwise.
pub fn rect(w: f64, h: f64, r: f64, cut: [f64; 4]) -> Vec<P> {
    let (w, h) = (w / 2.0, h / 2.0);
    let mut out = Vec::new();
    for (k, [sx, sy]) in [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]]
        .into_iter()
        .enumerate()
    {
        let (x, y) = (sx * w, sy * h);
        let c = cut[k];
        if c > 1e-6 {
            let along = [x - sx * c, y];
            let up = [x, y - sy * c];
            // Counter-clockwise the bottom left corner is reached down
            // its side, the bottom right along the bottom.
            if k % 2 == 0 {
                out.extend([up, along]);
            } else {
                out.extend([along, up]);
            }
        } else if r > 1e-6 {
            let from = 180.0 + 90.0 * k as f64;
            out.extend(
                Bow {
                    c: [x - sx * r, y - sy * r],
                    r,
                    from,
                    to: from + 90.0,
                }
                .chords(),
            );
        } else {
            out.push([x, y]);
        }
    }
    out
}

/// A line with round ends as a ring.
pub fn capsule(a: P, b: P, width: f64) -> Vec<P> {
    let r = (width / 2.0).max(1e-4);
    if dist(a, b) < 1e-9 {
        let mut c = Bow::circle(a, r).chords();
        c.pop();
        return c;
    }
    let d = (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees();
    let end = |c: P, from: f64| {
        Bow {
            c,
            r,
            from,
            to: from + 180.0,
        }
        .chords()
    };
    let mut out = end(b, d - 90.0);
    out.extend(end(a, d + 90.0));
    out
}

pub fn area(r: &[P]) -> f64 {
    let n = r.len();
    (0..n)
        .map(|i| r[i][0] * r[(i + 1) % n][1] - r[(i + 1) % n][0] * r[i][1])
        .sum::<f64>()
        / 2.0
}

pub fn ccw(mut r: Vec<P>) -> Vec<P> {
    if area(&r) < 0.0 {
        r.reverse();
    }
    r
}

pub fn inside(p: P, r: &[P]) -> bool {
    let n = r.len();
    let mut odd = false;
    for i in 0..n {
        let (a, b) = (r[i], r[(i + 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            odd = !odd;
        }
    }
    odd
}

/// The rings as one area: its pieces, largest first, each its outline and
/// then its holes.
pub fn union(rings: Vec<Vec<P>>) -> Vec<Vec<Vec<P>>> {
    let mut rings: Vec<Vec<P>> = (rings.into_iter())
        .filter(|r| r.len() >= 3)
        .map(ccw)
        .collect();
    let Some(first) = rings.pop() else {
        return Vec::new();
    };
    let mut out = rings.overlay(&vec![first], OverlayRule::Union, FillRule::NonZero);
    out.retain(|s: &Vec<Vec<P>>| s.first().is_some_and(|r| r.len() >= 3));
    out.sort_by(|a, b| area(&b[0]).abs().total_cmp(&area(&a[0]).abs()));
    out
}

/// A ring whose holes are joined to its edge by cuts of no width, as
/// KiCad keeps poured copper, taken apart: outline and holes.
pub fn unfold(ring: &[Point]) -> (Vec<Point>, Vec<Vec<Point>>) {
    use std::collections::HashMap;
    let n = ring.len();
    let whole = || (ring.to_vec(), Vec::new());
    // Edges walked both ways are the cuts.
    let mut edges: HashMap<(Point, Point), Vec<usize>> = HashMap::with_capacity(n);
    let mut keep = vec![true; n];
    let mut cuts = 0;
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + 1) % n]);
        if a == b {
            keep[i] = false;
            continue;
        }
        match edges.get_mut(&(b, a)).and_then(Vec::pop) {
            Some(j) => {
                keep[i] = false;
                keep[j] = false;
                cuts += 1;
            }
            None => edges.entry((a, b)).or_default().push(i),
        }
    }
    if cuts == 0 {
        return whole();
    }
    // What is left falls into closed rings; at a point where several meet
    // the walk goes on with the latest edge still open, nearest in order.
    let mut from: HashMap<Point, Vec<usize>> = HashMap::new();
    for i in (0..n).rev().filter(|&i| keep[i]) {
        from.entry(ring[i]).or_default().push(i);
    }
    let mut rings: Vec<Vec<Point>> = Vec::new();
    for s in 0..n {
        if !keep[s] {
            continue;
        }
        let mut r: Vec<Point> = Vec::new();
        let mut at = ring[s];
        while let Some(i) = from.get_mut(&at).and_then(Vec::pop) {
            keep[i] = false;
            // A point met before closes a ring of its own there.
            if let Some(k) = (r.len() < 4096)
                .then(|| r.iter().position(|&q| q == at))
                .flatten()
            {
                let part = r.split_off(k);
                if part.len() >= 3 {
                    rings.push(part);
                }
            }
            r.push(at);
            at = ring[(i + 1) % n];
            if at == ring[s] && from.get(&at).is_none_or(Vec::is_empty) {
                break;
            }
        }
        if at != ring[s] {
            return whole();
        }
        if r.len() >= 3 {
            rings.push(r);
        }
    }
    let size = |r: &[Point]| {
        let n = r.len();
        ((0..n)
            .map(|i| {
                let (a, b) = (r[i], r[(i + 1) % n]);
                a.x.0 as f64 * b.y.0 as f64 - b.x.0 as f64 * a.y.0 as f64
            })
            .sum::<f64>())
        .abs()
    };
    let Some(k) = (0..rings.len()).max_by(|&a, &b| size(&rings[a]).total_cmp(&size(&rings[b])))
    else {
        return whole();
    };
    let outer = rings.swap_remove(k);
    rings.retain(|r| size(r) > 0.0);
    (outer, rings)
}

/// Lines (each a run of points) joined end to end into closed rings; the
/// runs that close nothing come back joined as far as they go.
pub fn rings(mut runs: Vec<Vec<P>>) -> (Vec<Vec<P>>, Vec<Vec<P>>) {
    // KiCad itself joins ends this close (mm).
    const NEAR: f64 = 0.02;
    let (mut closed, mut open) = (Vec::new(), Vec::new());
    runs.retain(|r| r.len() >= 2);
    while let Some(mut r) = runs.pop() {
        loop {
            let (a, b) = (r[0], r[r.len() - 1]);
            if r.len() >= 3 && dist(a, b) < NEAR {
                r.pop();
                closed.push(r);
                break;
            }
            // The nearest free end carries on.
            let next = runs
                .iter()
                .enumerate()
                .flat_map(|(i, q)| {
                    [
                        (i, false, dist(q[0], b)),
                        (i, true, dist(q[q.len() - 1], b)),
                    ]
                })
                .filter(|n| n.2 < NEAR)
                .min_by(|x, y| x.2.total_cmp(&y.2));
            match next {
                Some((i, back, _)) => {
                    let mut q = runs.swap_remove(i);
                    if back {
                        q.reverse();
                    }
                    r.extend_from_slice(&q[1..]);
                }
                None => {
                    r.reverse();
                    let b = r[r.len() - 1];
                    let more = runs
                        .iter()
                        .any(|q| dist(q[0], b) < NEAR || dist(q[q.len() - 1], b) < NEAR);
                    if !more {
                        open.push(r);
                        break;
                    }
                }
            }
        }
    }
    closed.retain(|r| area(r).abs() > 1e-6);
    (closed, open)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arcs_through_three_points_turn_the_right_way() {
        let a = Bow::through([1.0, 0.0], [0.0, 1.0], [-1.0, 0.0]).unwrap();
        assert!((a.r - 1.0).abs() < 1e-9 && a.from.abs() < 1e-9 && (a.to - 180.0).abs() < 1e-9);
        // Clockwise is the same arc from its other end.
        let b = Bow::through([-1.0, 0.0], [0.0, 1.0], [1.0, 0.0]).unwrap();
        assert!(b.from.abs() < 1e-9 && (b.to - 180.0).abs() < 1e-9);
        assert!(Bow::through([0.0, 0.0], [1.0, 0.0], [2.0, 0.0]).is_none());
        assert!((a.sweep() - 180.0).abs() < 1e-9);
    }

    #[test]
    fn rects_are_counter_clockwise_with_their_corners() {
        assert!((area(&rect(2.0, 1.0, 0.0, [0.0; 4])) - 2.0).abs() < 1e-9);
        let round = area(&rect(2.0, 1.0, 0.25, [0.0; 4]));
        let want = 2.0 - (4.0 - std::f64::consts::PI) * 0.0625;
        assert!((round - want).abs() < 0.02, "{round}");
        for k in 0..4 {
            let mut cut = [0.0; 4];
            cut[k] = 0.5;
            assert!((area(&rect(2.0, 1.0, 0.0, cut)) - 1.875).abs() < 1e-9);
        }
    }

    #[test]
    fn a_cut_ring_gives_its_holes_back() {
        let p = |x: i64, y: i64| Point {
            x: Length(x),
            y: Length(y),
        };
        // A square with two square holes, one behind the other.
        let ring = [
            p(0, 0),
            p(100, 0),
            p(100, 100),
            p(0, 100),
            p(0, 50),
            p(10, 50),
            p(10, 60),
            p(20, 60),
            p(20, 50),
            p(30, 50),
            p(30, 60),
            p(40, 60),
            p(40, 40),
            p(30, 40),
            p(30, 50),
            p(20, 50),
            p(20, 40),
            p(10, 40),
            p(10, 50),
            p(0, 50),
        ];
        let (o, h) = unfold(&ring);
        assert_eq!(h.len(), 2, "{o:?} {h:?}");
        assert!(o.len() == 5 && o.contains(&p(100, 100)));
        let plain = [p(0, 0), p(10, 0), p(10, 10)];
        assert_eq!(unfold(&plain), (plain.to_vec(), Vec::new()));
    }

    #[test]
    fn lines_close_into_rings() {
        let (c, o) = rings(vec![
            vec![[0.0, 0.0], [1.0, 0.0]],
            vec![[1.0, 1.0], [1.001, 0.0]],
            vec![[1.0, 1.0], [0.0, 1.0], [0.0, 0.0]],
            vec![[5.0, 5.0], [6.0, 5.0]],
        ]);
        assert_eq!((c.len(), o.len()), (1, 1));
        assert!((area(&c[0]).abs() - 1.0).abs() < 0.01);
    }

    #[test]
    fn unions_put_the_largest_piece_first() {
        let sq = |x: f64, s: f64| vec![[x, 0.0], [x + s, 0.0], [x + s, s], [x, s]];
        let u = union(vec![sq(10.0, 1.0), sq(0.0, 2.0), sq(1.0, 2.0)]);
        assert_eq!(u.len(), 2);
        assert!((area(&u[0][0]).abs() - 6.0).abs() < 1e-6);
        assert!(union(Vec::new()).is_empty());
    }
}
