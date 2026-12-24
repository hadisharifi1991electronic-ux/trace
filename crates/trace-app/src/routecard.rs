//! The card beside the cursor while a track is routed: how long it is, how
//! far it still has to go and to which pin, its impedance here, and what is
//! wrong at this very point (too close, no plane, over its length limit).

use crate::modes::{BAD, GOOD, QUIET, WARN};
use crate::router::{Active, Router};
use eframe::egui::Color32;
use trace_core::constraints::ConstraintSet;
use trace_core::{Board, LayerRef, Point};

type P = [f64; 2];

/// A pour this much of the board counts as a plane to route over.
const PLANE_SHARE: f64 = 0.25;

/// The shortest track from `a` to `b` in 45° steps.
pub fn way(a: P, b: P) -> f64 {
    let (dx, dy) = ((a[0] - b[0]).abs(), (a[1] - b[1]).abs());
    dx.max(dy) + (std::f64::consts::SQRT_2 - 1.0) * dx.min(dy)
}

fn holds(ring: &[Point], p: P) -> bool {
    let mut inside = false;
    let mut j = ring.len().wrapping_sub(1);
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[j]);
        let (ay, by) = (a.y.mil(), b.y.mil());
        if (ay > p[1]) != (by > p[1])
            && p[0] < (b.x.mil() - a.x.mil()) * (p[1] - ay) / (by - ay) + a.x.mil()
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn bounds(ring: &[Point]) -> [f64; 4] {
    ring.iter()
        .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
            let (x, y) = (p.x.mil(), p.y.mil());
            [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)]
        })
}

fn size(ring: &[Point]) -> f64 {
    let b = bounds(ring);
    (b[2] - b[0]).max(0.0) * (b[3] - b[1]).max(0.0)
}

/// The filled copper on the layers next to one, where a plane is.
pub struct Planes<'a> {
    /// Each with the box round it: x0, y0, x1, y1.
    fills: Vec<(&'a trace_core::Polygon, [f64; 4])>,
}

impl Planes<'_> {
    /// None when no layer within two of `layer` has a plane. A plane of the
    /// net's `own` does not count.
    pub fn near(board: &Board, layer: u8, own: Option<u32>) -> Option<Planes<'_>> {
        let whole = size(&board.geometry.outline);
        let near =
            |l: &LayerRef| matches!(l, LayerRef::Copper(k) if (1..=2).contains(&k.abs_diff(layer)));
        let fills: Vec<_> = (board.geometry.polygons.iter())
            .filter(|q| !q.teardrop && near(&q.layer) && (own.is_none() || q.net != own))
            .map(|q| (q, bounds(&q.outline)))
            .collect();
        (fills.iter())
            .any(|q| size(&q.0.outline) > PLANE_SHARE * whole)
            .then_some(Planes { fills })
    }

    /// Whether some of it lies over or under `p`.
    pub fn cover(&self, p: P) -> bool {
        self.fills.iter().any(|(q, b)| {
            (b[0]..=b[2]).contains(&p[0])
                && (b[1]..=b[3]).contains(&p[1])
                && holds(&q.outline, p)
                && !q.holes.iter().any(|h| holds(h, p))
        })
    }
}

/// Whether plane copper lies over or under `p` on the layers next to
/// `layer` that have a plane. None when no layer near has one.
fn over_plane(board: &Board, layer: u8, p: P) -> Option<bool> {
    Some(Planes::near(board, layer, None)?.cover(p))
}

/// The length limits of a net: the tightest of the groups it is in, and the
/// longest net of the group it is matched to.
#[derive(Default)]
struct Goal {
    min: Option<f64>,
    max: Option<f64>,
    matched: Option<(String, f64)>,
}

fn goal(board: &Board, set: &ConstraintSet, net: u32) -> Goal {
    let mut out = Goal::default();
    for g in set.groups.iter().filter(|g| g.enabled) {
        let l = &g.limits;
        if l.min_length.is_none() && l.max_length.is_none() && l.match_tolerance.is_none() {
            continue;
        }
        let members = board.members(&g.members);
        if !members.iter().any(|m| m.0 == net) {
            continue;
        }
        if let Some(v) = l.min_length.map(|v| v.mil()) {
            out.min = Some(out.min.map_or(v, |o| o.max(v)));
        }
        if let Some(v) = l.max_length.map(|v| v.mil()) {
            out.max = Some(out.max.map_or(v, |o| o.min(v)));
        }
        if l.match_tolerance.is_some() && !l.by_delay {
            let long = (members.iter().filter(|m| m.0 != net))
                .map(|m| board.net_length(m.0).mil())
                .fold(0.0, f64::max);
            if long > 0.0 {
                out.matched = Some((g.name.clone(), long));
            }
        }
    }
    out
}

/// What taking the way ahead would add.
pub fn way_text(found: &crate::ahead::Found, mm: bool) -> String {
    let (l, changes) = crate::ahead::size(&found.way);
    let (vias, end) = match found.pair {
        Some(_) => (2 * changes, "pads"),
        None => (changes, "pin"),
    };
    let l = if mm {
        format!("{:.2} mm", l * 0.0254)
    } else {
        format!("{l:.0} mil")
    };
    match vias {
        0 => format!("G goes on to the {end}: {l}"),
        1 => format!("G goes on to the {end}: {l}, 1 via"),
        n => format!("G goes on to the {end}: {l}, {n} vias"),
    }
}

/// The card's lines. `to` is the far end of the connection under way.
pub fn lines(
    board: &Board,
    stack: &trace_core::Stackup,
    set: &ConstraintSet,
    r: &Router,
    a: &Active,
    to: Option<P>,
    mm: bool,
) -> Vec<(String, Color32)> {
    let len = |v: f64| {
        if mm {
            format!("{:.2} mm", v * 0.0254)
        } else {
            format!("{v:.0} mil")
        }
    };
    let fine = |v: f64| {
        if mm {
            format!("{:.3} mm", v * 0.0254)
        } else {
            format!("{v:.1} mil")
        }
    };
    let name = |n: Option<u32>| {
        n.and_then(|n| board.nets.get(n as usize))
            .map_or("no net".to_string(), |n| n.name.clone())
    };
    let title = match &a.pair {
        Some(p) => p.name.clone(),
        None if a.is_bus() => format!("Bus of {} nets", a.lanes.len()),
        None => name(a.net),
    };
    let mut out = vec![(title, Color32::WHITE)];

    // What this route adds, net by net.
    let placed = a.layout(r.width);
    let of = |n: Option<u32>| -> f64 {
        (placed.iter().filter(|p| p.net == n))
            .map(|p| p.piece.length())
            .sum()
    };
    let route = of(a.lanes.first().copied().unwrap_or(a.net));
    let vias = a.via_points().count() / a.lanes.len().max(1);
    let mut s = format!("Routed {}", len(route));
    if vias > 0 {
        s += &format!(", {vias} via{}", if vias == 1 { "" } else { "s" });
    }
    out.push((s, QUIET));
    if let (Some(_), [p, n]) = (&a.pair, a.lanes.as_slice()) {
        let d = (of(*p) - of(*n)).abs();
        if d > 0.5 {
            out.push((format!("Legs differ by {}", fine(d)), QUIET));
        }
    }

    // How far to go, and to which pin.
    let tip = a.tip();
    let left = if a.lands {
        0.0
    } else {
        to.map_or(0.0, |t| way(tip, t))
    };
    let pin = |at: P| {
        (board.geometry.pads.iter())
            .filter(|p| p.net.is_some() && a.lanes.contains(&p.net))
            .map(|p| ((p.at.x.mil() - at[0]).hypot(p.at.y.mil() - at[1]), p))
            .min_by(|x, y| x.0.total_cmp(&y.0))
            .filter(|(d, p)| *d <= p.size_x.mil().max(p.size_y.mil()) / 2.0 + 1.0)
            .and_then(|(_, p)| {
                let c = board.components.get(p.component? as usize)?;
                Some(format!("{}.{}", c.designator, p.name))
            })
    };
    if a.lands {
        let s = pin(tip).map_or("Joins its net here".to_string(), |p| {
            format!("Lands on {p}")
        });
        out.push((s, GOOD));
    } else if let Some(t) = to {
        let s = pin(t).map_or(String::new(), |p| format!(" to {p}"));
        out.push((format!("At least {} more{s}", len(left)), QUIET));
    }

    // The impedance on this layer.
    let layer = a.layer();
    let sizes = (a.pair.as_ref()).and_then(|p| p.sizes.get(layer as usize).copied());
    if let Some(g) =
        (trace_core::impedance::layer_geometry(stack).iter()).find(|g| g.copper == layer)
    {
        let (z, s) = match sizes {
            Some((w, gap)) => (
                g.zdiff(w, gap),
                format!("{} wide, gap {}", fine(w), fine(gap)),
            ),
            None => (g.z0(r.width), format!("{} wide", fine(r.width))),
        };
        let kind = if sizes.is_some() { " differential" } else { "" };
        if z.is_finite() && z > 1.0 {
            out.push((format!("About {z:.0} ohm{kind}, {s}"), QUIET));
        } else {
            out.push((s, QUIET));
        }
    }

    // Its limits, counting what the net has already and what is to come.
    if let (Some(n), false) = (a.net, a.is_bus()) {
        let g = goal(board, set, n);
        let end = board.net_length(n).mil() + route + left;
        match (g.min, g.max) {
            (_, Some(m)) if end > m => out.push((
                format!("{} over its limit of {}", len(end - m), len(m)),
                BAD,
            )),
            (Some(m), _) if end < m => {
                out.push((format!("Will need {} more length", len(m - end)), WARN))
            }
            (_, Some(m)) => out.push((format!("{} left of {}", len(m - end), len(m)), GOOD)),
            _ => {}
        }
        if let Some((g, l)) = g.matched {
            let s = if l > end {
                format!("{} shorter than the longest of {g}", len(l - end))
            } else {
                format!("The longest of {g}, by {}", len(end - l))
            };
            out.push((s, QUIET));
        }
    }

    if let Some(h) = &a.hit {
        let s = if h.gap <= 0.0 {
            format!("Runs into {}", name(h.net))
        } else {
            format!(
                "{} from {}, needs {}",
                fine(h.gap),
                name(h.net),
                fine(r.clearance)
            )
        };
        out.push((s, BAD));
    }
    if !a.lands && over_plane(board, layer, tip) == Some(false) {
        out.push(("No plane over or under here".to_string(), WARN));
    }
    if let Some(n) = fixed_copper(board, layer, tip, &a.lanes) {
        let s = format!("In {} copper that will not refill", name(n));
        out.push((s, BAD));
    }
    out
}

/// The net of another net's filled copper at `p` that no pour stands
/// behind, as on a board read from Gerbers: it would not make room.
fn fixed_copper(board: &Board, layer: u8, p: P, own: &[Option<u32>]) -> Option<Option<u32>> {
    let g = &board.geometry;
    let at = LayerRef::Copper(layer);
    (g.polygons.iter())
        .filter(|q| q.layer == at && q.pour.is_none() && !own.contains(&q.net))
        .filter(|q| holds(&q.outline, p) && !q.holes.iter().any(|h| holds(h, p)))
        .find(|q| !g.pours.iter().any(|o| o.layer == at && o.net == q.net))
        .map(|q| q.net)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_core::Polygon;

    #[test]
    fn way_goes_in_45_degree_steps() {
        assert!((way([0.0, 0.0], [100.0, 0.0]) - 100.0).abs() < 1e-9);
        assert!((way([0.0, 0.0], [100.0, 100.0]) - 141.4213).abs() < 1e-3);
        assert!((way([0.0, 0.0], [-100.0, 300.0]) - 341.4213).abs() < 1e-3);
    }

    #[test]
    fn a_hole_in_the_plane_is_told() {
        let ring = |a: f64, b: f64| {
            vec![
                Point::mil(a, a),
                Point::mil(b, a),
                Point::mil(b, b),
                Point::mil(a, b),
            ]
        };
        let mut b = Board::default();
        b.geometry.outline = ring(0.0, 1000.0);
        assert_eq!(over_plane(&b, 0, [500.0, 500.0]), None);
        b.geometry.polygons.push(Polygon {
            teardrop: false,
            layer: LayerRef::Copper(1),
            net: Some(0),
            outline: ring(10.0, 990.0),
            holes: vec![ring(400.0, 600.0)],
            component: None,
            pour: None,
        });
        assert_eq!(over_plane(&b, 0, [500.0, 500.0]), Some(false));
        assert_eq!(over_plane(&b, 0, [200.0, 500.0]), Some(true));
        // Three layers away is no plane to route over.
        assert_eq!(over_plane(&b, 4, [200.0, 500.0]), None);
    }

    #[test]
    fn copper_that_does_not_refill_is_told() {
        let mut b = Board::default();
        let at = |x, y| trace_core::Point::mil(x, y);
        let ring = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];
        b.geometry.polygons.push(Polygon {
            layer: LayerRef::Copper(0),
            net: Some(1),
            outline: ring.map(|(x, y)| at(x, y)).to_vec(),
            holes: Vec::new(),
            pour: None,
            component: None,
            teardrop: false,
        });
        let own = [Some(0)];
        assert_eq!(fixed_copper(&b, 0, [50.0, 50.0], &own), Some(Some(1)));
        assert_eq!(fixed_copper(&b, 1, [50.0, 50.0], &own), None);
        assert_eq!(fixed_copper(&b, 0, [50.0, 50.0], &[Some(1)]), None);
        b.geometry.polygons[0].pour = Some(0);
        assert_eq!(fixed_copper(&b, 0, [50.0, 50.0], &own), None);
    }

    #[test]
    fn the_limit_counts_what_is_still_to_come() {
        use trace_core::constraints::{Group, Limits, Members};
        use trace_core::Length;
        let mut b = Board::default();
        b.nets.push(trace_core::Net {
            name: "CLK".into(),
            ..Default::default()
        });
        let mut r = Router::new();
        r.width = 8.0;
        r.start([0.0, 0.0], Some(0), 0, None);
        let said = |max: f64| {
            let set = ConstraintSet {
                groups: vec![Group {
                    name: "g".into(),
                    members: Members::Nets(vec!["CLK".into()]),
                    limits: Limits {
                        max_length: Some(Length::from_mil(max)),
                        ..Default::default()
                    },
                    enabled: true,
                    source: String::new(),
                }],
            };
            let a = r.active.as_ref().unwrap();
            lines(&b, &b.stackup, &set, &r, a, Some([300.0, 0.0]), false)
        };
        let has = |l: Vec<(String, Color32)>, s: &str| l.iter().any(|x| x.0 == s);
        assert!(has(said(500.0), "At least 300 mil more"));
        assert!(has(said(500.0), "200 mil left of 500 mil"));
        assert!(has(said(250.0), "50 mil over its limit of 250 mil"));
    }
}
