//! Making steps in a board: areas where its upper or lower layers stop, so
//! that an inner copper layer lies open (for a connector on a buried line,
//! a cavity, a thinner edge to slide into a slot).
//!
//! A step is a rigid [`Zone`] without the layers above (or below) a copper
//! layer; the 3D view, STEP and Altium draw it from there (`flex::steps`).

use crate::flex::{self, Zone};
use crate::{Board, LayerKind, LayerRef, Length, Point};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::float::slice::FloatSlice;

type P = [f64; 2];

/// What a step leaves: down to a copper layer from one side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Depth {
    /// The copper layer laid open (0 = top).
    pub open: u8,
    /// The layers under it are the ones taken away, not those over it.
    pub from_below: bool,
}

fn ring_mil(r: &[Point]) -> Vec<P> {
    let mut v: Vec<P> = r.iter().map(|q| [q.x.mil(), q.y.mil()]).collect();
    if v.len() > 1 && v.first() == v.last() {
        v.pop();
    }
    v
}

/// Twice the area of a ring, without sign.
fn area2(r: &[P]) -> f64 {
    let n = r.len();
    (0..n)
        .map(|i| r[i][0] * r[(i + 1) % n][1] - r[(i + 1) % n][0] * r[i][1])
        .sum::<f64>()
        .abs()
}

/// A ring's area, square mm.
pub fn area_mm2(r: &[P]) -> f64 {
    area2(r) / 2.0 * 0.0254 * 0.0254
}

/// The pieces a line cuts the board into, smallest first; none when it does
/// not cut right through. With `reach` the line's ends are first drawn out
/// past the board.
pub fn split(outline: &[Point], line: &[P], reach: bool) -> Vec<Vec<P>> {
    let ring = ring_mil(outline);
    if ring.len() < 3 || line.len() < 2 {
        return Vec::new();
    }
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for q in ring.iter().chain(line) {
        for k in 0..2 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    // A hair past the end, so that one laid on the edge counts as through.
    let far = if reach {
        (hi[0] - lo[0]).hypot(hi[1] - lo[1]) + 100.0
    } else {
        0.5
    };
    let out = |from: P, to: P| -> P {
        let d = [to[0] - from[0], to[1] - from[1]];
        let l = d[0].hypot(d[1]).max(1e-9);
        [to[0] + d[0] / l * far, to[1] + d[1] / l * far]
    };
    let mut path = line.to_vec();
    let n = path.len();
    path[0] = out(line[1], line[0]);
    path[n - 1] = out(line[n - 2], line[n - 1]);
    let mut pieces: Vec<Vec<P>> = (vec![ring].slice_by(&path, FillRule::NonZero))
        .into_iter()
        .filter_map(|s| s.into_iter().next())
        .filter(|r| r.len() >= 3 && area2(r) > 2.0)
        .collect();
    if pieces.len() < 2 {
        return Vec::new();
    }
    pieces.sort_by(|a, b| area2(a).total_cmp(&area2(b)));
    pieces
}

/// The part of the board inside a box or other ring: the largest piece.
pub fn clip(outline: &[Point], ring: &[P]) -> Option<Vec<P>> {
    let board = ring_mil(outline);
    if board.len() < 3 || ring.len() < 3 {
        return None;
    }
    (vec![board].overlay(
        &vec![ring.to_vec()],
        OverlayRule::Intersect,
        FillRule::NonZero,
    ))
    .into_iter()
    .filter_map(|s| s.into_iter().next())
    .filter(|r| area2(r) > 2.0)
    .max_by(|a, b| area2(a).total_cmp(&area2(b)))
}

/// The strip along one side of the board's box: 0 left, 1 right, 2 bottom,
/// 3 top, `depth` mil wide.
pub fn strip(outline: &[Point], side: usize, depth: f64) -> Option<Vec<P>> {
    let ring = ring_mil(outline);
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for q in &ring {
        for k in 0..2 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    let k = side / 2;
    if ring.len() < 3 || depth <= 0.0 || depth >= hi[k] - lo[k] {
        return None;
    }
    let (mut a, mut b) = (lo, hi);
    if side.is_multiple_of(2) {
        b[k] = lo[k] + depth;
        a[k] -= 1.0;
    } else {
        a[k] = hi[k] - depth;
        b[k] += 1.0;
    }
    // Past the board on the other two sides as well.
    a[1 - k] -= 1.0;
    b[1 - k] += 1.0;
    clip(outline, &[a, [b[0], a[1]], b, [a[0], b[1]]])
}

/// The stack-up layers left by a step of this depth, or why there is none.
pub fn layers(board: &Board, d: Depth) -> Result<Vec<String>, String> {
    let all = &board.stackup.layers;
    let copper: Vec<usize> = (all.iter().enumerate())
        .filter(|(_, l)| l.kind == LayerKind::Copper)
        .map(|(i, _)| i)
        .collect();
    let Some(&at) = copper.get(d.open as usize) else {
        return Err("The board has no such copper layer.".into());
    };
    let end = if d.from_below {
        copper.last()
    } else {
        copper.first()
    };
    if end == Some(&at) {
        return Err("That is the outer layer already: choose one further in.".into());
    }
    let (kept, gone) = if d.from_below {
        (&all[..=at], &all[at + 1..])
    } else {
        (&all[at..], &all[..at])
    };
    // A zone knows its layers by name.
    let twin = |n: &str| kept.iter().any(|l| l.name.eq_ignore_ascii_case(n));
    if let Some(l) = gone.iter().find(|l| twin(&l.name)) {
        return Err(format!(
            "The stack-up has two layers named \"{}\": give each its own name first.",
            l.name
        ));
    }
    Ok(kept.iter().map(|l| l.name.clone()).collect())
}

/// A step over `ring` (mil).
pub fn zone(board: &Board, ring: &[P], d: Depth) -> Result<Zone, String> {
    let layers = layers(board, d)?;
    let used = |n: &str| board.zones.iter().any(|z| z.name.eq_ignore_ascii_case(n));
    let name = (1..)
        .map(|k| format!("Step {k}"))
        .find(|n| !used(n))
        .unwrap_or_default();
    Ok(Zone {
        name,
        flex: false,
        outline: ring.iter().map(|q| Point::mil(q[0], q[1])).collect(),
        layers,
        stiffener: false,
    })
}

/// How deep a zone's step is: none when it has both outer copper layers, or
/// neither.
pub fn depth(board: &Board, z: &Zone) -> Option<Depth> {
    let cu: Vec<bool> = (board.stackup.copper_layers())
        .map(|l| z.layers.iter().any(|n| n.eq_ignore_ascii_case(&l.name)))
        .collect();
    match (cu.first()?, cu.last()?) {
        (false, true) => Some(Depth {
            open: cu.iter().position(|&h| h)? as u8,
            from_below: false,
        }),
        (true, false) => Some(Depth {
            open: cu.iter().rposition(|&h| h)? as u8,
            from_below: true,
        }),
        _ => None,
    }
}

/// How thick the board is there, and how much is taken away.
pub fn thickness(board: &Board, d: Depth) -> (Length, Length) {
    let kept = layers(board, d).unwrap_or_default();
    let (mut left, mut gone) = (0, 0);
    for l in flex::body_layers(board) {
        if kept.contains(&l.name) {
            left += l.thickness.0;
        } else {
            gone += l.thickness.0;
        }
    }
    (Length(left), Length(gone))
}

/// Where the board lacks copper layer `layer`: shapes of an outer ring and
/// its holes (mil). Where zones overlap the last listed has the say.
pub fn missing(board: &Board, layer: u8) -> Vec<Vec<Vec<P>>> {
    let Some(name) = (board.stackup.copper_layers().nth(layer as usize)).map(|l| &l.name) else {
        return Vec::new();
    };
    let mut out: Vec<Vec<Vec<P>>> = Vec::new();
    for z in board.zones.iter().filter(|z| z.outline.len() >= 3) {
        let has = z.layers.iter().any(|n| n.eq_ignore_ascii_case(name));
        let rule = if has {
            OverlayRule::Difference
        } else {
            OverlayRule::Union
        };
        if !(has && out.is_empty()) {
            out = out.overlay(&vec![ring_mil(&z.outline)], rule, FillRule::NonZero);
        }
    }
    out
}

/// Copper drawn where its layer is missing.
#[derive(Clone, Debug, PartialEq)]
pub struct Lost {
    /// "track", "via", "pad" or "copper area".
    pub what: &'static str,
    pub layer: u8,
    pub zone: usize,
    pub net: Option<u32>,
    pub at: P,
}

fn crosses(a: P, b: P, c: P, d: P) -> bool {
    let s = |p: P, q: P, r: P| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    s(a, b, c) * s(a, b, d) < 0.0 && s(c, d, a) * s(c, d, b) < 0.0
}

/// Every piece of copper on a layer that its place on the board lacks.
pub fn lost_copper(board: &Board) -> Vec<Lost> {
    let mut out = Vec::new();
    let names: Vec<&str> = (board.stackup.copper_layers())
        .map(|l| l.name.as_str())
        .collect();
    let g = &board.geometry;
    for (zone, z) in board.zones.iter().enumerate() {
        let has: Vec<bool> = (names.iter())
            .map(|n| z.layers.iter().any(|k| k.eq_ignore_ascii_case(n)))
            .collect();
        if has.iter().all(|&h| h) || z.outline.len() < 3 {
            continue;
        }
        let gone = |l: u8| has.get(l as usize).is_some_and(|&h| !h);
        let ring = ring_mil(&z.outline);
        let edges = || (0..ring.len()).map(|i| (ring[i], ring[(i + 1) % ring.len()]));
        // In this zone, and not in one listed later, which has the say.
        let here = |p: P| flex::zone_at(board, p) == Some(zone);
        let mut lose = |what, layer, net, at| {
            out.push(Lost {
                what,
                layer,
                zone,
                net,
                at,
            });
        };
        for t in &g.tracks {
            let LayerRef::Copper(l) = t.layer else {
                continue;
            };
            if !gone(l) {
                continue;
            }
            let ends = [&t.start, &t.end].map(|q| [q.x.mil(), q.y.mil()]);
            let mid = [0, 1].map(|k| (ends[0][k] + ends[1][k]) / 2.0);
            if let Some(&p) = [mid, ends[0], ends[1]].iter().find(|p| here(**p)) {
                lose("track", l, t.net, p);
            } else if edges().any(|(a, b)| crosses(ends[0], ends[1], a, b)) {
                lose("track", l, t.net, mid);
            }
        }
        for a in &g.arcs {
            let LayerRef::Copper(l) = a.layer else {
                continue;
            };
            if !gone(l) {
                continue;
            }
            let (c, r) = ([a.center.x.mil(), a.center.y.mil()], a.radius.mil());
            let turn = (a.end_deg - a.start_deg).rem_euclid(360.0);
            let turn = if turn < 1e-9 { 360.0 } else { turn };
            let at = (0..=16).map(|k| {
                let (s, co) = (a.start_deg + turn * f64::from(k) / 16.0)
                    .to_radians()
                    .sin_cos();
                [c[0] + r * co, c[1] + r * s]
            });
            if let Some(p) = at.into_iter().find(|p| here(*p)) {
                lose("track", l, a.net, p);
            }
        }
        for v in &g.vias {
            let at = [v.at.x.mil(), v.at.y.mil()];
            let (a, b) = (v.from_layer.min(v.to_layer), v.from_layer.max(v.to_layer));
            if let Some(l) = (a..=b).find(|&l| gone(l)).filter(|_| here(at)) {
                lose("via", l, v.net, at);
            }
        }
        for p in &g.pads {
            let LayerRef::Copper(l) = p.layer else {
                continue;
            };
            let at = [p.at.x.mil(), p.at.y.mil()];
            if gone(l) && here(at) {
                lose("pad", l, p.net, at);
            }
        }
    }
    // Areas against the whole of what their layer lacks.
    for (l, _) in names.iter().enumerate() {
        let bare = missing(board, l as u8);
        if bare.is_empty() {
            continue;
        }
        let on = |q: &&crate::geometry::Polygon| {
            q.layer == LayerRef::Copper(l as u8) && q.outline.len() >= 3
        };
        for q in g.polygons.iter().filter(on) {
            let mut rings = vec![ring_mil(&q.outline)];
            rings.extend(q.holes.iter().map(|h| ring_mil(h)));
            let both = rings.overlay(&bare, OverlayRule::Intersect, FillRule::EvenOdd);
            // (A square mil or more: not a shared edge.)
            if let Some(r) = (both.iter().filter_map(|s| s.first())).find(|r| area2(r) > 2.0) {
                let n = r.len() as f64;
                let at = [0, 1].map(|k| r.iter().map(|p| p[k]).sum::<f64>() / n);
                out.push(Lost {
                    what: "copper area",
                    layer: l as u8,
                    zone: flex::zone_at(board, at).unwrap_or(0),
                    net: q.net,
                    at,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Board {
        let mut b = Board {
            stackup: crate::newdoc::stackup(4, 1.6),
            ..Default::default()
        };
        b.geometry.outline = flex::rect(0.0, 0.0, 4000.0, 2000.0);
        b
    }

    const IN: Depth = Depth {
        open: 2,
        from_below: false,
    };

    #[test]
    fn a_line_parts_the_board() {
        let b = board();
        let o = &b.geometry.outline;
        // Edge to edge; then inside the board, drawn out to its edges.
        for (line, reach) in [
            ([[0.0, 500.0], [4000.0, 500.0]], false),
            ([[1000.0, 500.0], [2000.0, 500.0]], true),
        ] {
            let p = split(o, &line, reach);
            assert_eq!(p.len(), 2);
            assert!((area2(&p[0]) / 2.0 - 4000.0 * 500.0).abs() < 50.0);
        }
        assert!(split(o, &[[1000.0, 500.0], [2000.0, 500.0]], false).is_empty());
        // A corner cut out by a bent line.
        let bent = [[3000.0, -50.0], [3000.0, 800.0], [4050.0, 800.0]];
        let p = split(o, &bent, false);
        assert_eq!(p.len(), 2);
        assert!((area2(&p[0]) / 2.0 - 1000.0 * 800.0).abs() < 50.0);
        let s = strip(o, 2, 300.0).unwrap();
        assert!((area2(&s) / 2.0 - 4000.0 * 300.0).abs() < 50.0);
        assert!(strip(o, 0, 5000.0).is_none());
    }

    #[test]
    fn a_step_opens_an_inner_layer() {
        let mut b = board();
        let ring = strip(&b.geometry.outline, 1, 400.0).unwrap();
        let z = zone(&b, &ring, IN).unwrap();
        assert_eq!(z.name, "Step 1");
        assert_eq!(depth(&b, &z), Some(IN));
        let below = Depth {
            open: 1,
            from_below: true,
        };
        assert_eq!(depth(&b, &zone(&b, &ring, below).unwrap()), Some(below));
        for (open, from_below) in [(0, false), (3, true), (9, false)] {
            assert!(layers(&b, Depth { open, from_below }).is_err());
        }
        let (left, gone) = thickness(&b, IN);
        let all: i64 = flex::body_layers(&b).iter().map(|l| l.thickness.0).sum();
        assert_eq!(left.0 + gone.0, all);
        assert!(left.0 > 0 && gone.0 > 0);
        b.zones.push(z);
        let o = ring_mil(&b.geometry.outline);
        assert_eq!(flex::steps(&b, &o, &[]).len(), 2);
        assert_eq!(zone(&b, &ring, IN).unwrap().name, "Step 2");
    }

    #[test]
    fn copper_on_the_layers_taken_away_is_found() {
        let mut b = board();
        let ring = strip(&b.geometry.outline, 1, 400.0).unwrap();
        b.zones.push(zone(&b, &ring, IN).unwrap());
        let area = |l: u8, x0: f64| crate::geometry::Polygon {
            layer: LayerRef::Copper(l),
            net: None,
            outline: flex::rect(x0, 100.0, 3900.0, 1900.0),
            holes: Vec::new(),
            pour: None,
            component: None,
            teardrop: false,
        };
        let g = &mut b.geometry;
        // Over the step on a layer it lacks, on one it has, and beside it.
        g.polygons.extend([area(1, 100.0), area(3, 100.0)]);
        let mut beside = area(0, 100.0);
        beside.outline = flex::rect(100.0, 100.0, 3600.0, 1900.0);
        g.polygons.push(beside);
        let via = |from_layer, to_layer, x: f64| crate::Via {
            net: None,
            from_layer,
            to_layer,
            at: Point::mil(x, 500.0),
            diameter: Length::from_mil(20.0),
            hole: Length::from_mil(10.0),
            rings: Vec::new(),
            fab: Default::default(),
        };
        g.vias
            .extend([via(0, 3, 3800.0), via(2, 3, 3800.0), via(0, 3, 1000.0)]);
        let lost: Vec<_> = (lost_copper(&b).iter())
            .map(|l| (l.what, l.layer))
            .collect();
        assert_eq!(lost, [("via", 0), ("copper area", 1)]);
    }
}
