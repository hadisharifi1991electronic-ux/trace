//! Keepouts: areas, lines and arcs that pours, the router and via stitching
//! keep clear of, and that the rule check reports copper in. One counts on
//! every copper layer (`LayerRef::Keepout`) or on a single one
//! (`LayerRef::KeepoutOn`), and may bar only some things
//! (`LayerRef::KeepoutFor`).

use crate::drc::Item;
use crate::route::{pt, Shape, P};
use crate::{Arc, Board, Polygon};

/// One keepout.
pub(crate) struct Keep {
    /// The copper layer it counts on; every one for `None`.
    pub layer: Option<u8>,
    /// What it bars (`geometry::bars`).
    pub bars: u8,
    pub shape: Shape,
    pub item: Item,
    /// The part it belongs to: its own pads may lie in it.
    pub component: Option<u32>,
}

/// An arc's centre line in chords of at most `step` degrees.
pub(crate) fn arc_points(a: &Arc, step: f64) -> Vec<P> {
    let (c, r) = (pt(a.center), a.radius.mil());
    let mut sweep = (a.end_deg - a.start_deg).rem_euclid(360.0);
    if sweep == 0.0 {
        sweep = 360.0;
    }
    let n = (sweep / step).ceil().max(1.0) as usize;
    (0..=n)
        .map(|i| {
            let t = (a.start_deg + sweep * i as f64 / n as f64).to_radians();
            [c[0] + r * t.cos(), c[1] + r * t.sin()]
        })
        .collect()
}

fn signed(r: &[P]) -> f64 {
    let n = r.len();
    (0..n)
        .map(|i| r[i][0] * r[(i + 1) % n][1] - r[(i + 1) % n][0] * r[i][1])
        .sum::<f64>()
        / 2.0
}

/// An area as one ring, each hole joined to it by a cut of no width.
fn ring(p: &Polygon) -> Vec<P> {
    let mut out: Vec<P> = p.outline.iter().map(|&q| pt(q)).collect();
    for h in p.holes.iter().filter(|h| h.len() >= 3) {
        let mut h: Vec<P> = h.iter().map(|&q| pt(q)).collect();
        if (signed(&h) > 0.0) == (signed(&out) > 0.0) {
            h.reverse();
        }
        let far = |i: usize, j: usize| (out[i][0] - h[j][0]).hypot(out[i][1] - h[j][1]);
        let near = (0..out.len())
            .flat_map(|i| (0..h.len()).map(move |j| (i, j)))
            .min_by(|a, b| far(a.0, a.1).total_cmp(&far(b.0, b.1)));
        let Some((i, j)) = near else { continue };
        h.rotate_left(j);
        h.push(h[0]);
        h.push(out[i]);
        out.splice(i + 1..i + 1, h);
    }
    out
}

/// Every keepout on the board.
pub(crate) fn all(board: &Board) -> Vec<Keep> {
    let g = &board.geometry;
    let mut out = Vec::new();
    for (i, t) in g.tracks.iter().enumerate() {
        if let Some(layer) = t.layer.keepout() {
            out.push(Keep {
                layer,
                bars: t.layer.bars(),
                shape: Shape::Capsule {
                    a: pt(t.start),
                    b: pt(t.end),
                    r: t.width.mil() / 2.0,
                },
                item: Item::Track(i),
                component: t.component,
            });
        }
    }
    for (i, a) in g.arcs.iter().enumerate() {
        if let Some(layer) = a.layer.keepout() {
            for w in arc_points(a, 5.0).windows(2) {
                out.push(Keep {
                    layer,
                    bars: a.layer.bars(),
                    shape: Shape::Capsule {
                        a: w[0],
                        b: w[1],
                        r: a.width.mil() / 2.0,
                    },
                    item: Item::Arc(i),
                    component: a.component,
                });
            }
        }
    }
    let areas = (g.polygons.iter().enumerate())
        .map(|(i, p)| (Item::Polygon(i), p))
        .chain((g.areas.iter().enumerate()).map(|(i, p)| (Item::Area(i), p)));
    for (item, p) in areas {
        if let (Some(layer), true) = (p.layer.keepout(), p.outline.len() >= 3) {
            out.push(Keep {
                layer,
                bars: p.layer.bars(),
                shape: Shape::Poly(ring(p)),
                item,
                component: p.component,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    fn p(x: f64, y: f64) -> Point {
        Point {
            x: Length::from_mil(x),
            y: Length::from_mil(y),
        }
    }

    fn square(x: f64, y: f64, s: f64) -> Vec<Point> {
        vec![p(x, y), p(x + s, y), p(x + s, y + s), p(x, y + s)]
    }

    fn keep(layer: LayerRef, outline: Vec<Point>) -> Polygon {
        Polygon {
            layer,
            net: None,
            outline,
            holes: Vec::new(),
            pour: None,
            component: None,
            teardrop: false,
        }
    }

    fn track(layer: u8, a: Point, b: Point) -> Track {
        Track {
            layer: LayerRef::Copper(layer),
            net: Some(0),
            start: a,
            end: b,
            width: Length::from_mil(10.0),
            component: None,
            text: false,
        }
    }

    /// Two copper layers, 1000 mil square, with a keepout in the middle.
    fn board(layer: LayerRef) -> Board {
        let mut b = Board {
            nets: ["GND", "SIG"]
                .map(|n| Net {
                    name: n.into(),
                    ..Default::default()
                })
                .into(),
            ..Default::default()
        };
        for name in ["TOP", "BOTTOM"] {
            b.stackup.layers.push(StackLayer {
                name: name.into(),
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
        b.geometry.outline = square(0.0, 0.0, 1000.0);
        b.geometry
            .polygons
            .push(keep(layer, square(400.0, 400.0, 200.0)));
        b
    }

    fn found(b: &Board) -> Vec<drc::Violation> {
        let v = drc::check(b, 100);
        v.into_iter()
            .filter(|v| v.kind == drc::Kind::Keepout)
            .collect()
    }

    #[test]
    fn copper_in_a_keepout_is_reported_on_its_layers() {
        let mut b = board(LayerRef::Keepout);
        b.geometry
            .tracks
            .push(track(1, p(100.0, 500.0), p(900.0, 500.0)));
        b.geometry
            .tracks
            .push(track(1, p(100.0, 100.0), p(900.0, 100.0)));
        let v = found(&b);
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].items, [Some(Item::Track(0)), Some(Item::Polygon(0))]);
        assert!(!drc::describe(&b, &v[0]).is_empty());
        // One for the top alone leaves the bottom free.
        b.geometry.polygons[0].layer = LayerRef::KeepoutOn(0);
        assert!(found(&b).is_empty());
        b.geometry.tracks[0].layer = LayerRef::Copper(0);
        assert_eq!(found(&b).len(), 1);
        // Copper all round it, but not in it, is no fault; over it, it is.
        b.geometry.tracks.clear();
        let mut f = keep(LayerRef::Copper(0), square(100.0, 100.0, 800.0));
        f.net = Some(0);
        f.holes = vec![square(380.0, 380.0, 240.0)];
        b.geometry.polygons.push(f);
        assert!(found(&b).is_empty());
        b.geometry.polygons[1].holes.clear();
        assert_eq!(found(&b).len(), 1);
    }

    #[test]
    fn the_router_keeps_out_of_keepouts_cutouts_and_the_edge() {
        let mut b = board(LayerRef::KeepoutOn(0));
        b.geometry.slots.push(square(700.0, 100.0, 100.0));
        let o = route::Obstacles::new(&b);
        let free = |l, a: P, z: P| o.check_track(l, a, z, 10.0, Some(0), 8.0).is_none();
        assert!(!free(0, [100.0, 500.0], [900.0, 500.0]));
        assert!(free(1, [100.0, 500.0], [900.0, 500.0]));
        assert!(!free(1, [650.0, 150.0], [900.0, 150.0]));
        assert!(!free(1, [100.0, 300.0], [1100.0, 300.0]));
        assert!(o.check_via([500.0, 500.0], 20.0, Some(0), 8.0).is_some());
        assert!(o.check_via([200.0, 500.0], 20.0, Some(0), 8.0).is_none());
        // Without an edge rule only the edge itself is barred.
        assert!(free(1, [100.0, 6.0], [600.0, 6.0]));
        b.rules.push(Rule {
            kind: "BoardOutlineClearance".into(),
            name: "Edge".into(),
            enabled: true,
            priority: 1,
            scope: Vec::new(),
            params: [("GAP".to_string(), "20mil".to_string())].into(),
        });
        let o = route::Obstacles::new(&b);
        assert!(o
            .check_track(1, [100.0, 6.0], [600.0, 6.0], 10.0, Some(0), 8.0)
            .is_some());
        assert!(o
            .check_track(1, [100.0, 26.0], [600.0, 26.0], 10.0, Some(0), 8.0)
            .is_none());
    }

    #[test]
    fn a_pour_keeps_clear_of_a_keepout() {
        let mut b = board(LayerRef::KeepoutOn(0));
        for l in [0, 1] {
            b.geometry.pours.push(Pour {
                layer: LayerRef::Copper(l),
                net: Some(0),
                outline: square(100.0, 100.0, 800.0),
                remove_dead: false,
                order: 0,
                min_island: 0.0,
                kicad: false,
                min_width: 0.0,
                connect: None,
                hatch: None,
                shelved: false,
            });
        }
        assert_eq!(pour::pour(&b, 0)[0].holes.len(), 1);
        assert!(pour::pour(&b, 1)[0].holes.is_empty());
    }

    #[test]
    fn a_keepout_may_bar_only_some_things() {
        let mut b = board(LayerRef::keep(None, geometry::bars::VIA));
        let mut far = track(0, p(100.0, 500.0), p(900.0, 500.0));
        b.geometry.tracks.push(far.clone());
        assert!(found(&b).is_empty());
        let (mid, z) = ([500.0, 500.0], [900.0, 500.0]);
        let o = route::Obstacles::new(&b);
        assert!(o.check_via(mid, 20.0, Some(0), 8.0).is_some());
        assert!(o.check_track(1, mid, z, 10.0, Some(0), 8.0).is_none());
        // No tracks, but vias and pours may.
        b.geometry.polygons[0].layer = LayerRef::keep(Some(0), geometry::bars::TRACK);
        assert!(!b.geometry.polygons[0].layer.keeps_out(0));
        assert_eq!(found(&b).len(), 1);
        far.layer = LayerRef::Copper(1);
        b.geometry.tracks[0] = far;
        assert!(found(&b).is_empty());
        let o = route::Obstacles::new(&b);
        assert!(o.check_via(mid, 20.0, Some(0), 8.0).is_none());
        assert!(o.check_track(0, mid, z, 10.0, Some(0), 8.0).is_some());
        assert!(o.check_track(1, mid, z, 10.0, Some(0), 8.0).is_none());
        assert_eq!(LayerRef::keep(Some(1), 31), LayerRef::KeepoutOn(1));
    }

    #[test]
    fn the_middle_of_a_ring_keepout_is_free() {
        let mut b = board(LayerRef::Keepout);
        b.geometry.polygons[0].holes = vec![square(430.0, 430.0, 140.0)];
        let o = route::Obstacles::new(&b);
        assert!(o.check_via([500.0, 500.0], 20.0, Some(0), 8.0).is_none());
        assert!(o.check_via([415.0, 500.0], 20.0, Some(0), 8.0).is_some());
    }
}
