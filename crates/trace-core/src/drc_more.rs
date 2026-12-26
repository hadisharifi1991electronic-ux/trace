//! More of Altium's rule kinds, each run only where the board has the
//! rule: Height, Net Antennae, SMD To Corner, SMD Neck-Down, Vias Under
//! SMD, Maximum Via Count, Acute Angle, Length, Routing Via Style and
//! Modified (unpoured) Polygon. Edge plating is checked whenever the board
//! has plated edges: copper of other nets must keep clear of the plating
//! band, and each run must lie on the board outline.

use super::fab::{viol, Rules, Who};
use super::{Area, Copper, Item, Kind, NetInfo, Obj, Violation, CELL};
use crate::route::{inside, land, pt, Shape, P};
use crate::{Board, LayerRef, Length};
use std::collections::HashMap;

/// A track or arc's two ends: item, layer, net, kind.
type End = (Item, u8, Option<u32>, Obj, [P; 2]);

/// A spot on a layer for a net, in 0.1 mil steps.
type Spot = (u8, Option<u32>, i64, i64);

/// The rule that decides for `who`, by priority (the last of those that
/// may take it, as the placement checks do).
fn rule_for(rules: &mut Rules, who: Who) -> Option<usize> {
    if rules.list.is_empty() {
        return None;
    }
    rules.deciding(|s, r| s.one(r, 0, who)).last().copied()
}

fn dist(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Copper items by layer and grid cell.
fn grid(items: &[Copper]) -> HashMap<(u8, i32, i32), Vec<usize>> {
    let mut g: HashMap<(u8, i32, i32), Vec<usize>> = HashMap::new();
    for (i, c) in items.iter().enumerate() {
        let Some(l) = c.layer else { continue };
        let b = c.shape.bbox();
        for x in (b[0] / CELL).floor() as i32..=(b[2] / CELL).floor() as i32 {
            for y in (b[1] / CELL).floor() as i32..=(b[3] / CELL).floor() as i32 {
                g.entry((l, x, y)).or_default().push(i);
            }
        }
    }
    g
}

pub(super) fn check(
    board: &Board,
    info: &NetInfo,
    items: &[Copper],
    areas: &[Area],
    out: &mut Vec<Violation>,
) {
    height(board, out);
    let cells = grid(items);
    antennae(board, info, items, areas, &cells, out);
    smd(board, info, out);
    vias(board, info, out);
    acute(board, info, out);
    lengths(board, info, out);
    unpoured(board, out);
    edge_plating(board, items, out);
    missing_layer(board, out);
}

/// Copper where a step or a rigid-flex zone has taken its layer away.
fn missing_layer(board: &Board, out: &mut Vec<Violation>) {
    for l in crate::step::lost_copper(board) {
        out.push(Violation {
            kind: Kind::MissingLayer,
            layer: Some(l.layer),
            at: l.at,
            nets: [l.net, None],
            items: [None, None],
            objects: [
                Some(match l.what {
                    "track" => Obj::Track,
                    "via" => Obj::Via,
                    "pad" => Obj::SmdPad,
                    _ => Obj::Region,
                }),
                None,
            ],
            found: 0.0,
            need: 0.0,
            rule: board.zones.get(l.zone).map_or("", |z| &z.name).into(),
        });
    }
}

/// Parts taller or lower than their Height rule allows, from the parts'
/// bodies (models where the board has them, else boxes from the pads).
fn height(board: &Board, out: &mut Vec<Violation>) {
    if !board
        .rules
        .iter()
        .any(|r| r.enabled && r.kind.eq_ignore_ascii_case("Height"))
    {
        return;
    }
    let rules = super::height_rules(board);
    let mut tall: HashMap<usize, f64> = HashMap::new();
    for s in crate::clear3d::solids(board, &[], true) {
        let h = tall.entry(s.component).or_insert(0.0);
        *h = h.max(s.z.1);
    }
    let mut parts: Vec<_> = tall.into_iter().collect();
    parts.sort_by_key(|p| p.0);
    let mil = |mm: f64| mm / 0.0254;
    for (c, h) in parts {
        let Some(Some(r)) = rules.get(c) else {
            continue;
        };
        let comp = &board.components[c];
        let at = [comp.x.mil(), comp.y.mil()];
        let mut push = |need: f64| {
            out.push(viol(
                Kind::Height,
                None,
                at,
                (None, Item::Part(c), Obj::Part),
                None,
                mil(h),
                mil(need),
                &r.name,
            ))
        };
        if let Some(max) = r.max.filter(|&m| h > m + 1e-3) {
            push(max);
        } else if let Some(min) = r.min.filter(|&m| m > 0.0 && h < m - 1e-3) {
            push(min);
        }
    }
}

/// Track and arc ends that touch nothing else of their net on their
/// layer (beyond the rule's tolerance): stubs left behind by edits.
fn antennae(
    board: &Board,
    info: &NetInfo,
    items: &[Copper],
    areas: &[Area],
    cells: &HashMap<(u8, i32, i32), Vec<usize>>,
    out: &mut Vec<Violation>,
) {
    let mut rules = Rules::new(board, info, "NetAntennae");
    let polys = &board.geometry.polygons;
    // Inside a copper area of its net (not in one of its holes).
    let in_area = |l: u8, net: Option<u32>, p: P| {
        areas.iter().any(|(al, i, rings, b)| {
            *al == l
                && polys[*i].net == net
                && p[0] >= b[0]
                && p[0] <= b[2]
                && p[1] >= b[1]
                && p[1] <= b[3]
                && inside(p, &rings[0])
                && !rings[1..].iter().any(|h| inside(p, h))
        })
    };
    if rules.list.is_empty() {
        return;
    }
    let g = &board.geometry;
    let mut ends: Vec<End> = Vec::new();
    for (i, t) in g.tracks.iter().enumerate() {
        if let (LayerRef::Copper(l), Some(_)) = (&t.layer, t.net) {
            ends.push((
                Item::Track(i),
                *l,
                t.net,
                Obj::Track,
                [pt(t.start), pt(t.end)],
            ));
        }
    }
    for (i, a) in g.arcs.iter().enumerate() {
        if let (LayerRef::Copper(l), Some(_)) = (&a.layer, a.net) {
            let (c, r) = (pt(a.center), a.radius.mil());
            let at = |d: f64| {
                let t = d.to_radians();
                [c[0] + r * t.cos(), c[1] + r * t.sin()]
            };
            ends.push((
                Item::Arc(i),
                *l,
                a.net,
                Obj::Arc,
                [at(a.start_deg), at(a.end_deg)],
            ));
        }
    }
    for (item, l, net, obj, pts) in ends {
        let Some(r) = rule_for(&mut rules, (net, obj, None)) else {
            continue;
        };
        let tol = rules.mil(r, "NETANTENNAETOLERANCE").unwrap_or(0.0);
        for p in pts {
            let key = (
                l,
                (p[0] / CELL).floor() as i32,
                (p[1] / CELL).floor() as i32,
            );
            let joined = cells.get(&key).is_some_and(|list| {
                list.iter().any(|&k| {
                    let c = &items[k];
                    // The track's own copper does not count; an arc's
                    // other pieces do not either.
                    c.item != item && c.net == net && c.shape.gap(p, p, 0.0) <= tol + 0.01
                })
            });
            if !joined && !in_area(l, net, p) {
                out.push(viol(
                    Kind::NetAntennae,
                    Some(l),
                    p,
                    (net, item, obj),
                    None,
                    0.0,
                    tol,
                    &rules.list[r].name,
                ));
            }
        }
    }
}

/// Surface pads and the tracks that leave them: SMD To Corner (the first
/// bend too close to the pad) and SMD Neck-Down (the track too wide for
/// the pad).
fn smd(board: &Board, info: &NetInfo, out: &mut Vec<Violation>) {
    let mut corner = Rules::new(board, info, "SMDToCorner");
    let mut neck = Rules::new(board, info, "SMDNeckDown");
    if corner.list.is_empty() && neck.list.is_empty() {
        return;
    }
    let g = &board.geometry;
    // Track ends by layer, net and spot (0.1 mil).
    let key = |l: u8, n: Option<u32>, p: P| {
        (
            l,
            n,
            (p[0] * 10.0).round() as i64,
            (p[1] * 10.0).round() as i64,
        )
    };
    let mut at_end: HashMap<Spot, Vec<usize>> = HashMap::new();
    let mut of_net: HashMap<(u8, Option<u32>), Vec<usize>> = HashMap::new();
    for (i, t) in g.tracks.iter().enumerate() {
        if let LayerRef::Copper(l) = t.layer {
            of_net.entry((l, t.net)).or_default().push(i);
            for p in [pt(t.start), pt(t.end)] {
                at_end.entry(key(l, t.net, p)).or_default().push(i);
            }
        }
    }
    for (pi, pad) in g.pads.iter().enumerate() {
        let (LayerRef::Copper(l), Some(_)) = (&pad.layer, pad.net) else {
            continue;
        };
        if pad.hole.0 > 0 {
            continue;
        }
        let l = *l;
        let c = pt(pad.at);
        let shape = land(
            c,
            pad.shape,
            pad.size_x.mil(),
            pad.size_y.mil(),
            pad.rotation_deg,
            &pad.outline,
        );
        let who = (pad.net, Obj::SmdPad, pad.component);
        let narrow = pad.size_x.mil().min(pad.size_y.mil());
        let reach = pad.size_x.mil().max(pad.size_y.mil());
        for &ti in of_net.get(&(l, pad.net)).into_iter().flatten() {
            let t = &g.tracks[ti];
            let (a, b) = (pt(t.start), pt(t.end));
            // The end in the pad, and the far end.
            let (near, far) = if shape.gap(a, a, 0.0) <= 0.0 && dist(a, c) <= reach {
                (a, b)
            } else if shape.gap(b, b, 0.0) <= 0.0 && dist(b, c) <= reach {
                (b, a)
            } else {
                continue;
            };
            if let Some(r) = rule_for(&mut neck, who) {
                let pct = neck.list[r]
                    .params
                    .get("PERCENT")
                    .and_then(|v| v.trim().trim_end_matches('%').parse::<f64>().ok())
                    .unwrap_or(50.0);
                let found = t.width.mil() / narrow.max(1e-6) * 100.0;
                if found > pct + 1e-6 {
                    out.push(viol(
                        Kind::SmdNeckDown,
                        Some(l),
                        near,
                        (pad.net, Item::Pad(pi), Obj::SmdPad),
                        Some((t.net, Item::Track(ti), Obj::Track)),
                        found,
                        pct,
                        &neck.list[r].name,
                    ));
                }
            }
            let Some(r) = rule_for(&mut corner, who) else {
                continue;
            };
            let need = corner.mil(r, "DISTANCE").unwrap_or(0.0);
            if need <= 0.0 {
                continue;
            }
            // One other track going on from the far end, at an angle.
            let next: Vec<usize> = at_end
                .get(&key(l, t.net, far))
                .map(|v| v.iter().copied().filter(|&k| k != ti).collect())
                .unwrap_or_default();
            let [k] = next[..] else { continue };
            let u = &g.tracks[k];
            let (ua, ub) = (pt(u.start), pt(u.end));
            let other = if dist(ua, far) < dist(ub, far) {
                ub
            } else {
                ua
            };
            let d1 = [far[0] - near[0], far[1] - near[1]];
            let d2 = [other[0] - far[0], other[1] - far[1]];
            let cross = d1[0] * d2[1] - d1[1] * d2[0];
            let dot = d1[0] * d2[0] + d1[1] * d2[1];
            if cross.atan2(dot).abs().to_degrees() < 1.0 {
                continue;
            }
            let found = shape.gap(far, far, 0.0).max(0.0);
            if found < need - 1e-6 {
                out.push(viol(
                    Kind::SmdToCorner,
                    Some(l),
                    far,
                    (pad.net, Item::Pad(pi), Obj::SmdPad),
                    Some((t.net, Item::Track(ti), Obj::Track)),
                    found,
                    need,
                    &corner.list[r].name,
                ));
            }
        }
    }
}

/// Vias Under SMD, Maximum Via Count and Routing Via Style.
fn vias(board: &Board, info: &NetInfo, out: &mut Vec<Violation>) {
    let g = &board.geometry;
    let mut under = Rules::new(board, info, "ViasUnderSMD");
    let mut style = Rules::new(board, info, "RoutingVias");
    let mut count = Rules::new(board, info, "MaximumViaCount");
    if !under.list.is_empty() {
        for (vi, v) in g.vias.iter().enumerate() {
            let Some(r) = rule_for(&mut under, (v.net, Obj::Via, None)) else {
                continue;
            };
            let allowed = under.list[r]
                .params
                .get("ALLOWED")
                .is_some_and(|a| a.eq_ignore_ascii_case("TRUE"));
            if allowed {
                continue;
            }
            let c = pt(v.at);
            let (lo, hi) = (v.from_layer.min(v.to_layer), v.from_layer.max(v.to_layer));
            for (pi, p) in g.pads.iter().enumerate() {
                let LayerRef::Copper(l) = p.layer else {
                    continue;
                };
                if p.hole.0 > 0 || l < lo || l > hi {
                    continue;
                }
                let reach = p.size_x.mil().max(p.size_y.mil());
                if dist(c, pt(p.at)) > reach {
                    continue;
                }
                let s = land(
                    pt(p.at),
                    p.shape,
                    p.size_x.mil(),
                    p.size_y.mil(),
                    p.rotation_deg,
                    &p.outline,
                );
                if s.gap(c, c, 0.0) <= 0.0 {
                    out.push(viol(
                        Kind::ViasUnderSmd,
                        Some(l),
                        c,
                        (v.net, Item::Via(vi), Obj::Via),
                        Some((p.net, Item::Pad(pi), Obj::SmdPad)),
                        1.0,
                        0.0,
                        &under.list[r].name,
                    ));
                }
            }
        }
    }
    if !style.list.is_empty() {
        for (vi, v) in g.vias.iter().enumerate() {
            let (c, e) = (pt(v.at), v.diameter.mil() / 2.0);
            style.place = Some([c[0] - e, c[1] - e, c[0] + e, c[1] + e]);
            let Some(r) = rule_for(&mut style, (v.net, Obj::Via, None)) else {
                continue;
            };
            let (d, h) = (v.diameter.mil(), v.hole.mil());
            let lim = |k: &str| style.mil(r, k);
            // Rules are written to 0.01 mil: 0.45 mm is 17.72 there.
            const TOL: f64 = 0.006;
            let bad = [
                (d, lim("MINWIDTH"), true),
                (d, lim("MAXWIDTH"), false),
                (h, lim("MINHOLEWIDTH"), true),
                (h, lim("MAXHOLEWIDTH"), false),
            ]
            .into_iter()
            .find(|&(x, l, min)| l.is_some_and(|l| if min { x < l - TOL } else { x > l + TOL }));
            if let Some((found, Some(need), _)) = bad {
                out.push(viol(
                    Kind::ViaStyle,
                    None,
                    pt(v.at),
                    (v.net, Item::Via(vi), Obj::Via),
                    None,
                    found,
                    need,
                    &style.list[r].name,
                ));
            }
        }
    }
    // Vias in each rule's scope, counted together.
    for r in 0..count.list.len() {
        let limit = count.list[r]
            .params
            .get("LIMIT")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .unwrap_or(1000.0);
        let mut n = 0usize;
        let mut first = None;
        for (vi, v) in g.vias.iter().enumerate() {
            if count.one(r, 0, (v.net, Obj::Via, None)) == Some(true) {
                n += 1;
                first.get_or_insert(vi);
            }
        }
        if n as f64 > limit {
            let vi = first.unwrap_or(0);
            out.push(viol(
                Kind::ViaCount,
                None,
                pt(g.vias[vi].at),
                (g.vias[vi].net, Item::Via(vi), Obj::Via),
                None,
                n as f64,
                limit,
                &count.list[r].name,
            ));
        }
    }
}

/// Two tracks of a net meeting at a sharper angle than the rule allows
/// (acid traps).
fn acute(board: &Board, info: &NetInfo, out: &mut Vec<Violation>) {
    let mut rules = Rules::new(board, info, "AcuteAngle");
    if rules.list.is_empty() {
        return;
    }
    let g = &board.geometry;
    let mut at: HashMap<Spot, Vec<(usize, P)>> = HashMap::new();
    for (i, t) in g.tracks.iter().enumerate() {
        let LayerRef::Copper(l) = t.layer else {
            continue;
        };
        let (a, b) = (pt(t.start), pt(t.end));
        if dist(a, b) < 1e-3 {
            continue;
        }
        for (p, q) in [(a, b), (b, a)] {
            let k = (
                l,
                t.net,
                (p[0] * 10.0).round() as i64,
                (p[1] * 10.0).round() as i64,
            );
            // The direction away from the joint.
            at.entry(k)
                .or_default()
                .push((i, [q[0] - p[0], q[1] - p[1]]));
        }
    }
    let mut keys: Vec<_> = at.keys().copied().collect();
    keys.sort();
    for k in keys {
        let list = &at[&k];
        for x in 0..list.len() {
            for y in x + 1..list.len() {
                let ((i, u), (j, v)) = (list[x], list[y]);
                let t = &g.tracks[i];
                let Some(r) = rule_for(&mut rules, (t.net, Obj::Track, None)) else {
                    continue;
                };
                let min = rules.list[r]
                    .params
                    .get("MINIMUM")
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .unwrap_or(90.0);
                let cos = (u[0] * v[0] + u[1] * v[1]) / (u[0].hypot(u[1]) * v[0].hypot(v[1]));
                let deg = cos.clamp(-1.0, 1.0).acos().to_degrees();
                // Collinear overlaps (a track drawn over another) are no
                // joint.
                if deg > 1.0 && deg < min - 1e-6 {
                    out.push(viol(
                        Kind::AcuteAngle,
                        Some(k.0),
                        [k.2 as f64 / 10.0, k.3 as f64 / 10.0],
                        (t.net, Item::Track(i), Obj::Track),
                        Some((g.tracks[j].net, Item::Track(j), Obj::Track)),
                        deg,
                        min,
                        &rules.list[r].name,
                    ));
                }
            }
        }
    }
}

/// Nets routed shorter or longer than their Length rule.
fn lengths(board: &Board, info: &NetInfo, out: &mut Vec<Violation>) {
    let mut rules = Rules::new(board, info, "Length");
    if rules.list.is_empty() {
        return;
    }
    for (n, net) in board.nets.iter().enumerate() {
        let len = net.total_length().mil();
        if len <= 0.0 {
            continue;
        }
        let Some(r) = rule_for(&mut rules, (Some(n as u32), Obj::Track, None)) else {
            continue;
        };
        let (min, max) = (rules.mil(r, "MINLIMIT"), rules.mil(r, "MAXLIMIT"));
        let need = match (min, max) {
            (Some(m), _) if len < m - 1e-3 => m,
            (_, Some(m)) if len > m + 1e-3 => m,
            _ => continue,
        };
        let at = board
            .geometry
            .tracks
            .iter()
            .find(|t| t.net == Some(n as u32))
            .map_or([0.0, 0.0], |t| pt(t.start));
        out.push(Violation {
            kind: Kind::Length,
            layer: None,
            at,
            nets: [Some(n as u32), None],
            items: [None, None],
            objects: [None, None],
            found: len,
            need,
            rule: rules.list[r].name.clone(),
        });
    }
}

/// Pours with an outline but no copper that are not shelved: changed or
/// never poured (Altium's Modified Polygon).
fn unpoured(board: &Board, out: &mut Vec<Violation>) {
    let Some(rule) = board
        .rules
        .iter()
        .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case("UnpouredPolygon"))
        .min_by_key(|r| r.priority)
    else {
        return;
    };
    let g = &board.geometry;
    for (i, p) in g.pours.iter().enumerate() {
        if p.shelved || p.outline.len() < 3 || g.polygons.iter().any(|q| q.pour == Some(i as u32)) {
            continue;
        }
        out.push(Violation {
            kind: Kind::Unpoured,
            layer: match p.layer {
                LayerRef::Copper(l) => Some(l),
                _ => None,
            },
            at: pt(p.outline[0]),
            nets: [p.net, None],
            items: [None, None],
            objects: [Some(Obj::Pour), None],
            found: i as f64,
            need: 0.0,
            rule: rule.name.clone(),
        });
    }
}

/// Plated edges: each run on the outline, and copper of other nets on
/// the outer layers clear of its band by the board's clearance.
fn edge_plating(board: &Board, items: &[Copper], out: &mut Vec<Violation>) {
    let runs = &board.edge_plating;
    if runs.is_empty() {
        return;
    }
    let outline = &board.geometry.outline;
    let last = board.stackup.copper_layers().count().max(1) as u8 - 1;
    let gap = crate::route::board_clearance(board);
    for run in runs {
        let mid = [
            (run.from.x.mil() + run.to.x.mil()) / 2.0,
            (run.from.y.mil() + run.to.y.mil()) / 2.0,
        ];
        let Some(q) = run.band_quad(outline, Length::from_mil(gap)) else {
            out.push(Violation {
                kind: Kind::EdgePlating,
                layer: None,
                at: mid,
                nets: [run.net, None],
                items: [None, None],
                objects: [None, None],
                found: -1.0,
                need: 0.0,
                rule: "plated edge off the board outline".into(),
            });
            continue;
        };
        let band = Shape::Poly(q.iter().map(|&p| pt(p)).collect());
        let bb = band.bbox();
        for c in items {
            let Some(l) = c.layer.filter(|&l| l == 0 || l == last) else {
                continue;
            };
            if c.net.is_some() && c.net == run.net {
                continue;
            }
            let b = c.shape.bbox();
            if b[0] > bb[2] || b[2] < bb[0] || b[1] > bb[3] || b[3] < bb[1] {
                continue;
            }
            if super::shape_gap(&c.shape, &band) <= 0.0 {
                out.push(Violation {
                    kind: Kind::EdgePlating,
                    layer: Some(l),
                    at: super::center(&c.shape),
                    nets: [c.net, run.net],
                    items: [Some(c.item), None],
                    objects: [Some(c.obj), None],
                    found: 0.0,
                    need: gap,
                    rule: "plated edge clearance".into(),
                });
            }
        }
    }
}

/// One line for one of these violations.
pub(super) fn describe(board: &Board, v: &Violation) -> String {
    let net = |n: Option<u32>| {
        n.and_then(|n| board.nets.get(n as usize))
            .map(|n| n.name.clone())
            .unwrap_or_else(|| "no net".into())
    };
    let part = |i: Option<Item>| match i {
        Some(Item::Part(c)) => board
            .components
            .get(c)
            .map_or("?".to_string(), |c| c.designator.clone()),
        _ => "?".into(),
    };
    let mm = |mil: f64| mil * 0.0254;
    match v.kind {
        Kind::Height => format!(
            "{}: {:.2} mm tall, rule allows {} {:.2} mm ({})",
            part(v.items[0]),
            mm(v.found),
            if v.found > v.need {
                "at most"
            } else {
                "at least"
            },
            mm(v.need),
            v.rule
        ),
        Kind::NetAntennae => format!(
            "{}: a {} end joined to nothing ({})",
            net(v.nets[0]),
            v.objects[0].map_or("track", Obj::label).to_lowercase(),
            v.rule
        ),
        Kind::SmdToCorner => format!(
            "{}: a bend {:.2} mil from the pad, needs {:.2} ({})",
            net(v.nets[0]),
            v.found,
            v.need,
            v.rule
        ),
        Kind::SmdNeckDown => format!(
            "{}: track {:.0}% of the pad's width, rule allows {:.0}% ({})",
            net(v.nets[0]),
            v.found,
            v.need,
            v.rule
        ),
        Kind::ViasUnderSmd => format!(
            "{} via inside a {} surface pad ({})",
            net(v.nets[0]),
            net(v.nets[1]),
            v.rule
        ),
        Kind::ViaCount => format!(
            "{:.0} vias, rule allows {:.0} ({})",
            v.found, v.need, v.rule
        ),
        Kind::ViaStyle => format!(
            "{} via: {:.2} mil, rule allows {} {:.2} ({})",
            net(v.nets[0]),
            v.found,
            if v.found > v.need {
                "at most"
            } else {
                "at least"
            },
            v.need,
            v.rule
        ),
        Kind::AcuteAngle => format!(
            "{}: tracks meet at {:.1}°, rule asks at least {:.0}° ({})",
            net(v.nets[0]),
            v.found,
            v.need,
            v.rule
        ),
        Kind::Length => format!(
            "{}: {:.1} mil long, rule allows {} {:.1} ({})",
            net(v.nets[0]),
            v.found,
            if v.found > v.need {
                "at most"
            } else {
                "at least"
            },
            v.need,
            v.rule
        ),
        Kind::Unpoured => format!(
            "{} pour {} has no copper: pour it again ({})",
            net(v.nets[0]),
            v.found as usize + 1,
            v.rule
        ),
        Kind::EdgePlating if v.found < 0.0 => {
            format!("{}: plated edge not on the board outline", net(v.nets[0]))
        }
        Kind::EdgePlating => format!(
            "{} {} on the {} plated edge's band (keep {:.2} mil clear)",
            net(v.nets[0]),
            v.objects[0].map_or("copper", Obj::label).to_lowercase(),
            net(v.nets[1]),
            v.need
        ),
        Kind::MissingLayer => format!(
            "{} {} on {}, a layer {} does not have",
            net(v.nets[0]),
            v.objects[0].map_or("copper", Obj::label).to_lowercase(),
            (v.layer
                .and_then(|l| board.stackup.copper_layers().nth(l as usize)))
            .map_or("?", |l| l.name.as_str()),
            v.rule
        ),
        _ => String::new(),
    }
}
