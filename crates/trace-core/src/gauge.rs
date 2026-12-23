//! Dimensions other than the straight point-to-point one: along one
//! direction (horizontal, vertical), a radius, a diameter and an angle.

use serde::{Deserialize, Serialize};

use crate::note::Note;
use crate::select::{centred_start, dimension_between, text_length, TextStyle, Units};
use crate::{Board, LayerRef, Length, Point, Track};

type P = [f64; 2];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Gauge {
    /// Between two points, measured along this direction (degrees). Points:
    /// the two, then one on the dimension's line.
    Along(f64),
    /// Points: centre, one on the circle, then where the words go.
    Radius,
    Diameter,
    /// Points: the corner, one on each arm, then one on the arc.
    Angle,
}

impl Gauge {
    pub fn label(self) -> &'static str {
        match self {
            Gauge::Along(0.0) => "Horizontal dimension",
            Gauge::Along(90.0) => "Vertical dimension",
            Gauge::Along(_) => "Dimension",
            Gauge::Radius => "Radius",
            Gauge::Diameter => "Diameter",
            Gauge::Angle => "Angle",
        }
    }

    /// How many points make it.
    pub fn points(self) -> usize {
        match self {
            Gauge::Angle => 4,
            _ => 3,
        }
    }

    /// What each point is called.
    pub fn names(self) -> [&'static str; 4] {
        match self {
            Gauge::Along(_) => ["From", "To", "Line", ""],
            Gauge::Radius | Gauge::Diameter => ["Centre", "Edge", "Text", ""],
            Gauge::Angle => ["Corner", "Arm 1", "Arm 2", "Arc"],
        }
    }
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn long(a: P) -> f64 {
    a[0].hypot(a[1])
}

fn step(a: P, u: P, k: f64) -> P {
    [a[0] + u[0] * k, a[1] + u[1] * k]
}

fn unit(deg: f64) -> P {
    let (s, c) = deg.to_radians().sin_cos();
    [c, s]
}

fn size(v: f64, units: Units) -> String {
    match units {
        Units::Mil => format!("{v:.1} mil"),
        Units::Mm => format!("{:.3} mm", v * 0.0254),
    }
}

/// A dimension's lines, and what it reads. `None` while its points lie on
/// one another.
pub fn parts(kind: Gauge, p: &[P], s: &TextStyle, units: Units) -> Option<(Vec<Track>, Note)> {
    if p.len() < kind.points() {
        return None;
    }
    let pt = |q: P| Point {
        x: Length::from_mil(q[0]),
        y: Length::from_mil(q[1]),
    };
    let line = |a: P, b: P| Track {
        layer: s.layer.clone(),
        net: None,
        start: pt(a),
        end: pt(b),
        width: Length::from_mil(s.width),
        component: None,
        text: false,
    };
    // An arrowhead at `tip`, pointing along `u`.
    let head = |tip: P, u: P, room: f64| {
        let h = (s.height * 0.6).min(room / 3.0).max(s.width * 2.0);
        let side = h * 20f64.to_radians().tan();
        let back = step(tip, u, -h);
        let n = [-u[1], u[0]];
        [
            line(tip, step(back, n, side)),
            line(tip, step(back, n, -side)),
        ]
    };
    let flat = TextStyle {
        rotation_deg: 0.0,
        ..s.clone()
    };
    // Words whose middle is at `c`.
    let words = |t: &str, c: P| {
        let base = [c[0], c[1] - s.height / 2.0];
        Note::text(t, centred_start(t, base, &flat), &flat)
    };
    match kind {
        Gauge::Along(deg) => {
            let mut u = unit(deg);
            let d = sub(p[1], p[0]);
            let len = d[0] * u[0] + d[1] * u[1];
            if len < 0.0 {
                u = [-u[0], -u[1]];
            }
            let n = [-u[1], u[0]];
            let off = |q: P| {
                let d = sub(p[2], q);
                d[0] * n[0] + d[1] * n[1]
            };
            dimension_between(p[0], p[1], u, len.abs(), [off(p[0]), off(p[1])], s, units)
        }
        Gauge::Radius | Gauge::Diameter => {
            let (c, r) = (p[0], long(sub(p[1], p[0])));
            if r < 1e-6 {
                return None;
            }
            let d = sub(p[2], c);
            let far = long(d);
            let u = match far > 1e-6 {
                true => [d[0] / far, d[1] / far],
                false => [1.0, 0.0],
            };
            let rim = step(c, u, r);
            // The words stand clear of the circle.
            let end = step(c, u, far.max(r + s.height));
            let (from, t) = match kind {
                Gauge::Radius => (c, format!("R {}", size(r, units))),
                _ => (step(c, u, -r), format!("DIA {}", size(2.0 * r, units))),
            };
            let mut out = vec![line(from, end)];
            out.extend(head(rim, u, r));
            if kind == Gauge::Diameter {
                out.extend(head(from, [-u[0], -u[1]], r));
            }
            // A cross on the centre.
            let k = (s.height * 0.3).min(r / 2.0).max(s.width);
            out.push(line([c[0] - k, c[1]], [c[0] + k, c[1]]));
            out.push(line([c[0], c[1] - k], [c[0], c[1] + k]));
            // A short level shelf, then the words.
            let way = if u[0] < 0.0 { -1.0 } else { 1.0 };
            let shelf = [end[0] + way * s.height * 0.6, end[1]];
            out.push(line(end, shelf));
            let half = text_length(&t, s.height) / 2.0;
            let mid = [shelf[0] + way * (half + s.height * 0.4), shelf[1]];
            Some((out, words(&t, mid)))
        }
        Gauge::Angle => {
            let v = p[0];
            let r = long(sub(p[3], v));
            let arm = |q: P| {
                let d = sub(q, v);
                (long(d) > 1e-6).then(|| (long(d), d[1].atan2(d[0]).to_degrees()))
            };
            let ((la, a), (lb, b), (_, t)) = (arm(p[1])?, arm(p[2])?, arm(p[3])?);
            let turn = |x: f64| x.rem_euclid(360.0);
            // Of the two ways round, the one the arc's point is on.
            let (from, sweep, lf, lt) = if turn(t - a) <= turn(b - a) {
                (a, turn(b - a), la, lb)
            } else {
                (b, turn(a - b), lb, la)
            };
            if sweep < 1e-6 {
                return None;
            }
            let n = (sweep / 5.0).ceil().max(2.0) as usize;
            let at = |k: usize| step(v, unit(from + sweep * k as f64 / n as f64), r);
            let mut out: Vec<Track> = (0..n).map(|k| line(at(k), at(k + 1))).collect();
            // Arms that stop short of the arc are drawn on to it.
            for (l, d) in [(lf, from), (lt, from + sweep)] {
                if l < r {
                    let u = unit(d);
                    out.push(line(
                        step(v, u, l + s.width.max(2.0)),
                        step(v, u, r + s.height * 0.4),
                    ));
                }
            }
            let room = r * sweep.to_radians();
            out.extend(head(at(0), unit(from - 90.0), room));
            out.extend(head(at(n), unit(from + sweep + 90.0), room));
            let text = format!("{sweep:.1} deg");
            let u = unit(from + sweep / 2.0);
            let half = text_length(&text, s.height) / 2.0;
            let lift = (half * u[0].abs()).max(s.height / 2.0 * u[1].abs()) + s.height * 0.6;
            Some((out, words(&text, step(v, u, r + lift))))
        }
    }
}

/// The circle or arc under `p` (within `tol`, mil): a drawn arc, a round
/// pad, a via, or a round board cutout. Its centre and radius.
pub fn round_at(board: &Board, p: P, tol: f64) -> Option<(P, f64)> {
    let g = &board.geometry;
    let mil = |q: Point| [q.x.mil(), q.y.mil()];
    let mut best: Option<(f64, P, f64)> = None;
    let mut see = |c: P, r: f64, off: f64| {
        if r > 0.0 && off <= tol && best.is_none_or(|b| off < b.0) {
            best = Some((off, c, r));
        }
    };
    for a in &g.arcs {
        let (c, r) = (mil(a.center), a.radius.mil());
        let d = sub(p, c);
        let turn = |x: f64| x.rem_euclid(360.0);
        let sweep = a.end_deg - a.start_deg;
        let on = turn(d[1].atan2(d[0]).to_degrees() - a.start_deg);
        if sweep >= 360.0 || turn(sweep) == 0.0 || on <= turn(sweep) {
            see(c, r, ((long(d) - r).abs() - a.width.mil() / 2.0).max(0.0));
        }
    }
    for q in g.pads.iter().filter(|q| q.layer != LayerRef::Keepout) {
        if q.shape == crate::PadShape::Round && q.size_x == q.size_y {
            let r = q.size_x.mil() / 2.0;
            see(mil(q.at), r, (long(sub(p, mil(q.at))) - r).max(0.0));
        }
    }
    for q in &g.vias {
        let r = q.diameter.mil() / 2.0;
        see(mil(q.at), r, (long(sub(p, mil(q.at))) - r).max(0.0));
    }
    for ring in g.slots.iter().filter(|r| r.len() >= 8) {
        let q: Vec<P> = ring.iter().map(|&q| mil(q)).collect();
        let b = crate::shape::bbox(&q);
        let c = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
        let r = (b[2] - b[0]) / 2.0;
        // Round to a hundredth of its size.
        if q.iter().all(|&q| (long(sub(q, c)) - r).abs() < 0.01 * r) {
            see(c, r, (long(sub(p, c)) - r).max(0.0));
        }
    }
    best.map(|b| (b.1, b.2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::note::What;

    fn reads(k: Gauge, p: &[P]) -> String {
        let s = TextStyle::on(LayerRef::Mechanical(1));
        let (lines, n) = parts(k, p, &s, Units::Mil).unwrap();
        assert!(lines.iter().all(|t| !t.text));
        match n.what {
            What::Text { text, .. } => text,
            _ => unreachable!(),
        }
    }

    #[test]
    fn each_kind_reads_what_it_measures() {
        let (a, b) = ([0.0, 0.0], [300.0, 400.0]);
        let c = [100.0, 700.0];
        assert_eq!(reads(Gauge::Along(0.0), &[a, b, c]), "300.0 mil");
        assert_eq!(reads(Gauge::Along(0.0), &[b, a, c]), "300.0 mil");
        assert_eq!(reads(Gauge::Along(90.0), &[a, b, c]), "400.0 mil");
        assert_eq!(reads(Gauge::Radius, &[a, b, c]), "R 500.0 mil");
        assert_eq!(reads(Gauge::Diameter, &[a, b, a]), "DIA 1000.0 mil");
        // The arc's point says which side of the corner is meant.
        let (x, y) = ([100.0, 0.0], [0.0, 50.0]);
        for (at, want) in [([80.0, 80.0], "90.0 deg"), ([-80.0, 0.0], "270.0 deg")] {
            assert_eq!(reads(Gauge::Angle, &[a, x, y, at]), want);
            assert_eq!(reads(Gauge::Angle, &[a, y, x, at]), want);
        }
        let s = TextStyle::on(LayerRef::TopSilk);
        assert!(parts(Gauge::Along(0.0), &[a, [0.0, 9.0], c], &s, Units::Mm).is_none());
        assert!(parts(Gauge::Angle, &[a, a, y, c], &s, Units::Mm).is_none());
    }

    #[test]
    fn circles_are_found_by_their_edge() {
        let mut b = Board::default();
        let ring = |n: usize| {
            (0..n)
                .map(|i| {
                    let u = unit(360.0 * i as f64 / n as f64);
                    Point::mil(1000.0 + 50.0 * u[0], 50.0 * u[1])
                })
                .collect()
        };
        b.geometry.slots.push(ring(48));
        let e = crate::dxf::drawn(
            &b,
            &[crate::dxf::Item::Arc([0.0, 0.0], 100.0, 0.0, 90.0)],
            &LayerRef::TopSilk,
            6.0,
        );
        crate::edit::apply_all(&mut b, &e);
        let near = round_at(&b, [72.0, 71.0], 5.0).unwrap();
        assert_eq!((near.0, near.1.round()), ([0.0, 0.0], 100.0));
        // The missing part of the arc is not there to click.
        assert!(round_at(&b, [-72.0, -71.0], 5.0).is_none());
        assert_eq!(round_at(&b, [1000.0, 48.0], 5.0).unwrap().1.round(), 50.0);
    }
}
