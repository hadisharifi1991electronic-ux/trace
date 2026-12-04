//! Design rule checks for bond wires (`Board::bonds`): the wedge end lands
//! on a pad, that pad is on the wire's net, no two wires of different nets
//! cross or come closer than the gap, and no wire is longer than the
//! maximum. A `WireBond` rule (Altium custom rule) may set MAXLENGTH and
//! GAP; else 5 mm, and one wire diameter edge to edge.

use crate::drc::{Item, Kind, Violation};
use crate::{Board, LayerRef, Pad, Point};

/// The longest wire allowed without a rule, mm (long wires sag and ring).
pub const MAX_LENGTH_MM: f64 = 5.0;

struct Limits {
    name: String,
    max_mil: f64,
    /// Edge-to-edge gap between wires, mil; `None`: one wire diameter.
    gap_mil: Option<f64>,
}

fn limits(board: &Board) -> Limits {
    let rule = board
        .rules
        .iter()
        .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case("WireBond"))
        .min_by_key(|r| r.priority);
    Limits {
        name: rule.map_or("WireBond (default)".into(), |r| r.name.clone()),
        max_mil: rule
            .and_then(|r| crate::rules::mil(r, "MAXLENGTH"))
            .unwrap_or(MAX_LENGTH_MM / 0.0254),
        gap_mil: rule.and_then(|r| crate::rules::mil(r, "GAP")),
    }
}

/// Whether `p` (nm) is on the pad's copper on the top layer (its outline
/// when it has one, else its size turned with it).
fn on_pad(pad: &Pad, p: Point) -> bool {
    let top = matches!(pad.layer, LayerRef::Copper(0) | LayerRef::AllCopper);
    if !top {
        return false;
    }
    let (x, y) = (p.x.mil(), p.y.mil());
    if pad.outline.len() >= 3 {
        let v = &pad.outline;
        let mut inside = false;
        let mut j = v.len() - 1;
        for i in 0..v.len() {
            let (xi, yi, xj, yj) = (v[i].x.mil(), v[i].y.mil(), v[j].x.mil(), v[j].y.mil());
            if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
                inside = !inside;
            }
            j = i;
        }
        return inside;
    }
    let (s, c) = (-pad.rotation_deg).to_radians().sin_cos();
    let (dx, dy) = (x - pad.at.x.mil(), y - pad.at.y.mil());
    let (u, v) = (dx * c - dy * s, dx * s + dy * c);
    let (hx, hy) = (pad.size_x.mil() / 2.0, pad.size_y.mil() / 2.0);
    if matches!(pad.shape, crate::PadShape::Round) {
        // Rounded ends: a stadium.
        let r = hx.min(hy);
        let (ex, ey) = ((hx - r).max(0.0), (hy - r).max(0.0));
        let (qx, qy) = ((u.abs() - ex).max(0.0), (v.abs() - ey).max(0.0));
        return qx.hypot(qy) <= r + 1e-6;
    }
    u.abs() <= hx + 1e-6 && v.abs() <= hy + 1e-6
}

/// The pad under `p`, if any (the smallest when pads overlap).
fn pad_at(board: &Board, p: Point) -> Option<usize> {
    board
        .geometry
        .pads
        .iter()
        .enumerate()
        .filter(|(_, pad)| on_pad(pad, p))
        .min_by(|a, b| {
            let area = |q: &Pad| q.size_x.mil() * q.size_y.mil();
            area(a.1).total_cmp(&area(b.1))
        })
        .map(|(i, _)| i)
}

fn seg_dist(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    let cross = |o: [f64; 2], p: [f64; 2], q: [f64; 2]| {
        (p[0] - o[0]) * (q[1] - o[1]) - (p[1] - o[1]) * (q[0] - o[0])
    };
    let (d1, d2, d3, d4) = (
        cross(c, d, a),
        cross(c, d, b),
        cross(a, b, c),
        cross(a, b, d),
    );
    if ((d1 > 0.0) != (d2 > 0.0)) && ((d3 > 0.0) != (d4 > 0.0)) {
        return 0.0;
    }
    let pt = |p: [f64; 2], s: [f64; 2], e: [f64; 2]| {
        let (ux, uy) = (e[0] - s[0], e[1] - s[1]);
        let l2 = (ux * ux + uy * uy).max(1e-12);
        let t = (((p[0] - s[0]) * ux + (p[1] - s[1]) * uy) / l2).clamp(0.0, 1.0);
        (p[0] - s[0] - t * ux).hypot(p[1] - s[1] - t * uy)
    };
    pt(a, c, d)
        .min(pt(b, c, d))
        .min(pt(c, a, b))
        .min(pt(d, a, b))
}

fn xy(p: Point) -> [f64; 2] {
    [p.x.mil(), p.y.mil()]
}

pub fn check(board: &Board, out: &mut Vec<Violation>) {
    if board.bonds.is_empty() {
        return;
    }
    let lim = limits(board);
    let v =
        |at: [f64; 2], nets: [Option<u32>; 2], items: [Option<Item>; 2], found: f64, need: f64| {
            Violation {
                kind: Kind::WireBond,
                layer: Some(0),
                at,
                nets,
                items,
                objects: [None, None],
                found,
                need,
                rule: lim.name.clone(),
            }
        };
    for (i, w) in board.bonds.iter().enumerate() {
        let me = Some(Item::Bond(i));
        // The wedge end on the board.
        match pad_at(board, w.to) {
            None => out.push(v(xy(w.to), [w.net, None], [me, None], 0.0, 0.0)),
            Some(p) => {
                let pn = board.geometry.pads[p].net;
                // The die's pad, when the die is on the board as a part.
                let die = pad_at(board, w.from).and_then(|d| board.geometry.pads[d].net);
                let wrong = [w.net, die]
                    .into_iter()
                    .flatten()
                    .find(|&n| pn.is_some_and(|pn| pn != n));
                if let Some(n) = wrong {
                    out.push(v(
                        xy(w.to),
                        [Some(n), pn],
                        [me, Some(Item::Pad(p))],
                        0.0,
                        0.0,
                    ));
                }
            }
        }
        // Length along the loop.
        let len = w.length_mm() / 0.0254;
        if len > lim.max_mil {
            let mid = [
                (w.from.x.mil() + w.to.x.mil()) / 2.0,
                (w.from.y.mil() + w.to.y.mil()) / 2.0,
            ];
            out.push(v(mid, [w.net, None], [me, None], len, lim.max_mil));
        }
        // Other wires, seen from above.
        for (j, o) in board.bonds.iter().enumerate().skip(i + 1) {
            if w.net.is_some() && w.net == o.net {
                continue;
            }
            let need = lim
                .gap_mil
                .unwrap_or_else(|| w.diameter.mil().max(o.diameter.mil()));
            let centre = seg_dist(xy(w.from), xy(w.to), xy(o.from), xy(o.to));
            let gap = centre - (w.diameter.mil() + o.diameter.mil()) / 2.0;
            if gap < need - 1e-6 {
                let at = [
                    (w.from.x.mil() + w.to.x.mil() + o.from.x.mil() + o.to.x.mil()) / 4.0,
                    (w.from.y.mil() + w.to.y.mil() + o.from.y.mil() + o.to.y.mil()) / 4.0,
                ];
                out.push(v(
                    at,
                    [w.net, o.net],
                    [me, Some(Item::Bond(j))],
                    gap.max(0.0),
                    need,
                ));
            }
        }
    }
}

/// One line for a bond wire violation.
pub fn describe(board: &Board, v: &Violation) -> String {
    let net = |n: Option<u32>| {
        n.and_then(|n| board.nets.get(n as usize))
            .map_or("no net".to_string(), |x| x.name.clone())
    };
    let wire = |it: Option<Item>| match it {
        Some(Item::Bond(i)) => format!("Bond wire W{}", i + 1),
        _ => "A bond wire".into(),
    };
    match v.items {
        [a, Some(Item::Bond(j))] => format!(
            "{} ({}) and W{} ({}) are {:.2} mil apart, need {:.2} ({})",
            wire(a),
            net(v.nets[0]),
            j + 1,
            net(v.nets[1]),
            v.found,
            v.need,
            v.rule
        ),
        [a, Some(Item::Pad(p))] => {
            let pad = &board.geometry.pads[p];
            let part = pad
                .component
                .and_then(|c| board.components.get(c as usize))
                .map_or(String::new(), |c| format!("{}.", c.designator));
            format!(
                "{} of {} lands on pad {part}{} of {}",
                wire(a),
                net(v.nets[0]),
                pad.name,
                net(v.nets[1])
            )
        }
        [a, None] if v.need > 0.0 => format!(
            "{} is {:.0} mil long along its loop, at most {:.0} ({})",
            wire(a),
            v.found,
            v.need,
            v.rule
        ),
        [a, _] => format!("{}: its wedge end lands on no pad", wire(a)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    fn pad(x: f64, y: f64, net: u32) -> Pad {
        Pad {
            layer: LayerRef::Copper(0),
            net: Some(net),
            component: None,
            name: "1".into(),
            at: Point::mil(x, y),
            size_x: Length::from_mil(10.0),
            size_y: Length::from_mil(10.0),
            hole: Length(0),
            shape: PadShape::Rect,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        }
    }

    #[test]
    fn bond_wires_are_checked() {
        let mut b = Board::default();
        for name in ["A", "B"] {
            b.nets.push(Net {
                name: name.into(),
                ..Default::default()
            });
        }
        b.geometry.pads.push(pad(0.0, 40.0, 0)); // A on the board
        b.geometry.pads.push(pad(20.0, 40.0, 1)); // B on the board
        let w = |x0: f64, x1: f64, y1: f64, net: u32| {
            WireBond::new(Point::mil(x0, 0.0), Point::mil(x1, y1), Some(net))
        };
        // Good: A onto A's pad.
        b.bonds.push(w(0.0, 0.0, 40.0, 0));
        // B's wire crosses A's and lands on A's pad: wrong net and a cross.
        b.bonds.push(w(20.0, 0.0, 41.0, 1));
        // Lands on nothing, and far too long (300 mil > 5 mm).
        b.bonds.push(w(300.0, 600.0, 0.0, 0));
        let mut out = Vec::new();
        check(&b, &mut out);
        let say: Vec<String> = out.iter().map(|v| describe(&b, v)).collect();
        assert!(
            say.iter()
                .any(|s| s.contains("W2 of B lands on pad 1 of A")),
            "{say:?}"
        );
        assert!(
            say.iter()
                .any(|s| s.contains("W1 (A) and W2 (B) are 0.00 mil apart")),
            "{say:?}"
        );
        assert!(
            say.iter()
                .any(|s| s.contains("W3: its wedge end lands on no pad")),
            "{say:?}"
        );
        assert!(
            say.iter()
                .any(|s| s.contains("W3 is") && s.contains("at most 197")),
            "{say:?}"
        );
        assert_eq!(out.len(), 4, "{say:?}");
    }
}
