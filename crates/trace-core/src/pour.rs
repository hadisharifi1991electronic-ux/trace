//! Pouring copper again after edits: a pour fills its outline, keeps its
//! clearance from copper of other nets on its layer, and drops islands that
//! touch none of its own net's copper.
//!
//! Gaps, thermal reliefs and the board-edge gap come from the board's
//! clearance, polygon connect and board outline clearance rules.

use crate::drc::{Book, Item, Obj, Scopes, Thing};
use crate::edit::Edit;
use crate::{Board, LayerRef, Length, PadShape, Point, Polygon, Rule};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::mesh::outline::offset::OutlineOffset;
use i_overlay::mesh::style::{LineJoin, OutlineStyle};

type P = [f64; 2];

fn mil(p: Point) -> P {
    [p.x.mil(), p.y.mil()]
}

fn point(p: P) -> Point {
    Point {
        x: Length::from_mil(p[0]),
        y: Length::from_mil(p[1]),
    }
}

fn area(r: &[P]) -> f64 {
    let n = r.len();
    (0..n)
        .map(|i| {
            let (a, b) = (r[i], r[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

fn bbox(r: &[P]) -> [f64; 4] {
    r.iter()
        .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
            [
                b[0].min(p[0]),
                b[1].min(p[1]),
                b[2].max(p[0]),
                b[3].max(p[1]),
            ]
        })
}

fn overlaps(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// Straight pieces for an arc of radius `r` over `sweep`: none strays more
/// than a quarter mil from the arc.
fn steps(r: f64, sweep: f64) -> usize {
    let each = 2.0 * (1.0 - 0.25 / r.max(1.0)).acos();
    ((sweep / each).ceil() as usize).clamp(2, 48)
}

/// Polygon around the segment `a`-`b` at distance `r`, circumscribing the
/// true round ends so the cut is never short of the clearance.
fn capsule(a: P, b: P, r: f64) -> Vec<P> {
    let n = steps(r, std::f64::consts::PI);
    let r = r / (std::f64::consts::PI / (2.0 * n as f64)).cos();
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let base = dy.atan2(dx);
    let mut out = Vec::with_capacity(2 * n + 2);
    for (c, from) in [
        (b, base - std::f64::consts::FRAC_PI_2),
        (a, base + std::f64::consts::FRAC_PI_2),
    ] {
        for k in 0..=n {
            let t = from + std::f64::consts::PI * k as f64 / n as f64;
            out.push([c[0] + r * t.cos(), c[1] + r * t.sin()]);
        }
    }
    out
}

/// A rectangle `sx` by `sy` around `c`, turned by `deg`.
fn rect(c: P, sx: f64, sy: f64, deg: f64) -> Vec<P> {
    let (s, co) = deg.to_radians().sin_cos();
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .iter()
        .map(|&(u, v)| {
            let (x, y) = (u * sx / 2.0, v * sy / 2.0);
            [c[0] + x * co - y * s, c[1] + x * s + y * co]
        })
        .collect()
}

/// A rectangle grown by `e` on every side, its corners round, and never
/// nearer than `e`.
fn round_rect(c: P, sx: f64, sy: f64, deg: f64, e: f64) -> Vec<P> {
    if e < 0.5 {
        return rect(c, sx + 2.0 * e, sy + 2.0 * e, deg);
    }
    let quarter = std::f64::consts::FRAC_PI_2;
    let n = steps(e, quarter);
    let half = quarter / (2.0 * n as f64);
    // The corners lie outside the arc, their edges on it; the sides start
    // and end where the arc meets them.
    let out = e / half.cos();
    let (s, co) = deg.to_radians().sin_cos();
    let mut ring = Vec::with_capacity(4 * (n + 2));
    for (k, (u, v)) in [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)]
        .into_iter()
        .enumerate()
    {
        let from = quarter * k as f64;
        let mut put = |r: f64, t: f64| {
            let (x, y) = (u * sx / 2.0 + r * t.cos(), v * sy / 2.0 + r * t.sin());
            ring.push([c[0] + x * co - y * s, c[1] + x * s + y * co]);
        };
        put(e, from);
        for i in 0..n {
            put(out, from + half * (2 * i + 1) as f64);
        }
        put(e, from + quarter);
    }
    ring
}

/// Land of a pad grown by `e`, with round corners.
fn land(c: P, sx: f64, sy: f64, deg: f64, shape: PadShape, e: f64) -> Vec<P> {
    match shape {
        PadShape::Round => {
            let along = (sx - sy).abs() / 2.0;
            let (s, co) = deg.to_radians().sin_cos();
            let (ux, uy) = if sx >= sy { (co, s) } else { (-s, co) };
            capsule(
                [c[0] - ux * along, c[1] - uy * along],
                [c[0] + ux * along + 1e-6, c[1] + uy * along],
                sx.min(sy) / 2.0 + e,
            )
        }
        _ => round_rect(c, sx, sy, deg, e),
    }
}

/// Copper without what is thinner than `width`: drawn in by half of it and
/// out again, as KiCad does, never beyond where it was.
fn without_slivers(shapes: Vec<Vec<Vec<P>>>, width: f64) -> Vec<Vec<Vec<P>>> {
    // A hair less, so that what has just this width stays: gaps round
    // arcs are up to 0.1 mil wide of the true curve on either side.
    let half = width / 2.0 - 0.15;
    let join = |e: f64| OutlineStyle::new(e).line_join(LineJoin::Round(0.25));
    (shapes.into_iter())
        .flat_map(|s| {
            let thin: Vec<Vec<P>> = s.outline(&join(-half)).concat();
            let back: Vec<Vec<P>> = thin.outline(&join(half)).concat();
            back.overlay(&s, OverlayRule::Intersect, FillRule::NonZero)
        })
        .collect()
}

/// Cuts that lie over one another in their thousands (wide gaps round
/// dense tracks) made one, neighbours first: all at once, every pair of
/// edges that cross costs. Each shape keeps its holes with it.
fn merged(mut shapes: Vec<Vec<Vec<P>>>) -> Vec<Vec<P>> {
    const FEW: usize = 1500;
    const BATCH: usize = 48;
    let mut was = usize::MAX;
    while shapes.len() > FEW && shapes.len() < was / 4 * 3 {
        was = shapes.len();
        // In the order of a curve that keeps neighbours together.
        shapes.sort_by_cached_key(|s| {
            let b = bbox(&s[0]);
            let at = |lo: f64, hi: f64| (((lo + hi) / 2.0 + 1e6) / 20.0) as u64;
            let (x, y) = (at(b[0], b[2]), at(b[1], b[3]));
            (0..20).fold(0u64, |k, i| {
                k | (x >> i & 1) << (2 * i) | (y >> i & 1) << (2 * i + 1)
            })
        });
        let none: Vec<Vec<P>> = Vec::new();
        shapes = (shapes.chunks(BATCH))
            .flat_map(|c| {
                c.concat()
                    .overlay(&none, OverlayRule::Union, FillRule::NonZero)
            })
            .filter(|s| !s.is_empty())
            .collect();
    }
    shapes.concat()
}

/// A pad's own outline, wound as cuts are; `None` for a plain shape.
fn own_ring(outline: &[Point]) -> Option<Vec<P>> {
    let mut ring: Vec<P> = outline.iter().map(|&q| mil(q)).collect();
    if ring.len() < 3 {
        return None;
    }
    if area(&ring) < 0.0 {
        ring.reverse();
    }
    Some(ring)
}

/// An outline grown by `gap`, its corners round.
fn grown(ring: &[P], gap: f64) -> Vec<Vec<P>> {
    // Arcs of 0.25 rad, drawn inside the true ones by this much.
    let style = OutlineStyle::new(gap / 0.125f64.cos()).line_join(LineJoin::Round(0.25));
    let shapes = vec![ring.to_vec()].outline(&style);
    shapes.into_iter().flatten().collect()
}

/// Does a rule scope apply to a net, as far as its `InNet('...')` terms
/// say? `not InNet('X')` leaves X out; a plain `InNet` names the only nets.
fn scope_has_net(scope: &str, net: &str) -> bool {
    let low = scope.to_ascii_lowercase();
    let mut named = Vec::new();
    let mut excluded = Vec::new();
    let mut rest = low.as_str();
    while let Some(i) = rest.find("innet('") {
        let before = rest[..i].trim_end();
        let tail = &rest[i + 7..];
        let Some(j) = tail.find('\'') else { break };
        let name = &tail[..j];
        if before.ends_with("not") || before.ends_with("not (") || before.ends_with('!') {
            excluded.push(name.to_string());
        } else {
            named.push(name.to_string());
        }
        rest = &tail[j..];
    }
    let net = net.to_ascii_lowercase();
    !excluded.contains(&net) && (named.is_empty() || named.contains(&net))
}

/// Gaps a pour keeps from each kind of copper of other nets, in mil.
#[derive(Clone, Copy, Debug)]
pub struct Gaps {
    pub track: f64,
    pub arc: f64,
    pub smd: f64,
    pub th: f64,
    pub via: f64,
    pub area: f64,
    pub hole: f64,
}

impl Gaps {
    fn max(&self) -> f64 {
        [
            self.track, self.arc, self.smd, self.th, self.via, self.area, self.hole,
        ]
        .into_iter()
        .fold(0.0, f64::max)
    }
}

/// The clearance round other nets on an Altium internal plane layer (its
/// PlaneClearance rule, 20 mil when there is none); `None` on other layers.
pub fn plane_gap(board: &Board, layer: &LayerRef) -> Option<f64> {
    let LayerRef::Copper(i) = layer else {
        return None;
    };
    let id = board.stackup.copper_layers().nth(*i as usize)?.altium_id?;
    if !(39..=54).contains(&id) {
        return None;
    }
    let mut rules: Vec<_> = board
        .rules
        .iter()
        .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case("PlaneClearance"))
        .collect();
    rules.sort_by_key(|r| r.priority);
    let gap = rules
        .first()
        .and_then(|r| {
            r.params
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("CLEARANCE"))
                .and_then(|(_, v)| Length::parse(v))
        })
        .map_or(20.0, |l| l.mil());
    Some(gap)
}

/// What a clearance rule of the board asks round keepouts, if one does:
/// nothing on KiCad's boards, whose pours fill right up to them.
fn keepout_gap(board: &Board) -> Option<f64> {
    let keep = |s: &String| s.trim().eq_ignore_ascii_case("IsKeepout");
    let rule = (board.rules.iter())
        .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case("Clearance"))
        .filter(|r| r.scope.iter().any(keep))
        .min_by_key(|r| r.priority)?;
    let gap = |k: &str| (rule.params.iter()).find(|p| p.0.eq_ignore_ascii_case(k));
    let v = &gap("GENERICCLEARANCE").or_else(|| gap("GAP"))?.1;
    Length::parse(v).map(|l| l.mil())
}

/// The gaps for a pour of `net`: from the highest-priority clearance rule
/// scoped to polygons that covers the net, else the board's catch-all
/// clearance rule (the lowest priority). A rule's per-object polygon gaps
/// (`OBJECTCLEARANCES`, 1/10,000 mil) override its plain gap.
pub fn pour_gaps(board: &Board, net: Option<u32>) -> Gaps {
    let name = net
        .and_then(|n| board.nets.get(n as usize))
        .map(|n| n.name.as_str())
        .unwrap_or("");
    let mut rules: Vec<_> = board
        .rules
        .iter()
        .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case("Clearance"))
        .collect();
    rules.sort_by_key(|r| r.priority);
    let poly = |r: &&&Rule| {
        r.scope
            .iter()
            .any(|s| s.to_ascii_lowercase().contains("polygon"))
            && r.scope.iter().all(|s| scope_has_net(s, name))
    };
    // First those for pours against anything: one against a class of nets
    // says nothing of the rest (`PourNeeds` asks for each object).
    let to_all = |r: &&&Rule| {
        r.scope.len() < 2 || r.scope.iter().any(|s| s.trim().eq_ignore_ascii_case("all"))
    };
    let rule = (rules.iter().filter(poly).find(to_all))
        .or(rules.iter().find(poly))
        .or(rules.last());
    let base = crate::route::board_clearance(board);
    let Some(r) = rule else {
        return Gaps {
            track: base,
            arc: base,
            smd: base,
            th: base,
            via: base,
            area: base,
            hole: base,
        };
    };
    let param = |k: &str| {
        r.params
            .iter()
            .find(|(pk, _)| pk.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.as_str())
    };
    let gap = param("GAP")
        .and_then(Length::parse)
        .map(Length::mil)
        .unwrap_or(base);
    let objects = param("OBJECTCLEARANCES").unwrap_or("");
    let with = |kind: &str| {
        objects
            .split(';')
            .filter_map(|item| {
                let (pair, value) = item.split_once(':')?;
                let mut parts = pair
                    .split('-')
                    .map(|o| o.trim_start_matches("ClearanceObj_"));
                let (a, b) = (parts.next()?, parts.next()?);
                let hit = (a == "Poly" && b == kind) || (b == "Poly" && a == kind);
                hit.then(|| value.trim().parse::<f64>().ok().map(|v| v / 10_000.0))?
            })
            .next()
            .unwrap_or(gap)
    };
    Gaps {
        track: with("Track"),
        arc: with("Arc"),
        smd: with("SMDPad"),
        th: with("THPad"),
        via: with("Via"),
        area: with("Fill").max(with("Region")).max(with("Poly")),
        hole: with("Hole"),
    }
}

/// How a pour joins a pad or via of its own net.
#[derive(Clone, Copy, Debug)]
enum Style {
    Direct,
    Relief {
        gap: f64,
        width: f64,
        entries: u32,
        diagonal: bool,
    },
}

/// What a connect style depends on: object kind, part, hole size, and
/// where it is when the board has rooms.
type Asked = (Obj, Option<u32>, u64, Option<[i64; 2]>);

/// Polygon connect styles from the board's `PolygonConnect` rules, judged
/// for each pad and via: the first rule by priority whose scopes take the
/// pour and the object. Rules that ask what Trace cannot tell (a room) are
/// passed over.
struct Connect<'a> {
    /// The pour's own setting, before any rule.
    own: Option<crate::PourConnect>,
    rules: Vec<&'a Rule>,
    scopes: Scopes,
    pour: Thing,
    /// Whether the board has rooms, so answers depend on place.
    rooms: bool,
    /// Answers so far, by object kind, part and hole.
    seen: std::cell::RefCell<std::collections::HashMap<Asked, Style>>,
}

impl Style {
    /// The pad's own way of joining over the pour's; `clear` is the pour's
    /// clearance, for a pad it is not to join.
    fn for_pad(self, own: Option<crate::Join>, clear: f64) -> Style {
        use crate::Join;
        // KiCad's own relief where the pour has none: 0.5 mm.
        let (g, w) = match self {
            Style::Relief { gap, width, .. } if width > 0.0 => (gap, width),
            _ => (19.685, 19.685),
        };
        let or = |v: f64, other: f64| if v > 0.0 { v } else { other };
        match own {
            None => self,
            Some(Join::Direct) => Style::Direct,
            Some(Join::None { gap }) => Style::Relief {
                gap: or(gap, clear),
                width: 0.0,
                entries: 0,
                diagonal: false,
            },
            Some(Join::Relief {
                gap,
                width,
                spokes,
                diagonal,
            }) => Style::Relief {
                gap: or(gap, g),
                width: or(width, w),
                entries: spokes.clamp(1, 8),
                diagonal,
            },
        }
    }
}

impl<'a> Connect<'a> {
    fn of(
        board: &'a Board,
        own: Option<crate::PourConnect>,
        net: Option<u32>,
        layer: u8,
        extent: [f64; 4],
    ) -> Connect<'a> {
        let mut rules: Vec<&Rule> = board
            .rules
            .iter()
            .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case("PolygonConnect"))
            .collect();
        rules.sort_by_key(|r| r.priority);
        Connect {
            own,
            rules,
            scopes: Scopes::new(board),
            pour: Thing {
                net,
                obj: Obj::Pour,
                component: None,
                hole: None,
                layer: Some(layer),
                bbox: Some(extent),
            },
            rooms: board
                .rules
                .iter()
                .any(|r| r.kind.eq_ignore_ascii_case("RoomDefinition")),
            seen: Default::default(),
        }
    }

    fn style(&self, t: &Thing) -> Style {
        if let Some(own) = self.own {
            let j = match t.obj {
                Obj::Via => own.vias,
                Obj::SmdPad => own.smd_pads,
                _ => own.th_pads,
            };
            return match j {
                crate::Join::Direct => Style::Direct,
                crate::Join::Relief {
                    gap,
                    width,
                    spokes,
                    diagonal,
                } => Style::Relief {
                    gap,
                    width,
                    entries: spokes.clamp(1, 8),
                    diagonal,
                },
                // An air gap with no spokes across it.
                crate::Join::None { gap } => Style::Relief {
                    gap,
                    width: 0.0,
                    entries: 0,
                    diagonal: false,
                },
            };
        }
        let at = t
            .bbox
            .filter(|_| self.rooms)
            .map(|b| [(b[0] * 100.0) as i64, (b[1] * 100.0) as i64]);
        let key = (t.obj, t.component, t.hole.unwrap_or(-1.0).to_bits(), at);
        if let Some(s) = self.seen.borrow().get(&key) {
            return *s;
        }
        let s = self.judge(t);
        self.seen.borrow_mut().insert(key, s);
        s
    }

    fn judge(&self, t: &Thing) -> Style {
        fn scope(r: &Rule, k: usize) -> &str {
            r.scope.get(k).map(String::as_str).unwrap_or("All")
        }
        let takes = |r: &Rule| {
            let (a, b) = (scope(r, 0), scope(r, 1));
            let j = |s: &str, t: &Thing| self.scopes.judge(s, t);
            j(a, &self.pour) == Some(true) && j(b, t) == Some(true)
                || j(a, t) == Some(true) && j(b, &self.pour) == Some(true)
        };
        let Some(r) = self.rules.iter().find(|r| takes(r)) else {
            return Style::Direct;
        };
        let prefix = match t.obj {
            Obj::Via => "VIA",
            Obj::SmdPad => "SMDPAD",
            _ => "THPAD",
        };
        let get = |key: &str| {
            r.params
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(&format!("{prefix}.{key}")))
                .or_else(|| r.params.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)))
                .map(|(_, v)| v.as_str())
        };
        if !get("CONNECTSTYLE").is_some_and(|s| s.eq_ignore_ascii_case("Relief")) {
            return Style::Direct;
        }
        let len = |k: &str, d: f64| get(k).and_then(Length::parse).map(Length::mil).unwrap_or(d);
        Style::Relief {
            gap: len("AIRGAPWIDTH", 10.0),
            width: len("RELIEFCONDUCTORWIDTH", 10.0),
            entries: get("RELIEFENTRIES")
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(4),
            diagonal: get("POLYGONRELIEFANGLE").is_some_and(|v| v.contains("45")),
        }
    }
}

/// Gap between pours and the board edge, from the board outline
/// clearance rule; 0 when there is none.
pub(crate) fn outline_clearance(board: &Board, net: Option<u32>) -> f64 {
    let name = net
        .and_then(|n| board.nets.get(n as usize))
        .map(|n| n.name.as_str())
        .unwrap_or("");
    let mut rules: Vec<_> = board
        .rules
        .iter()
        .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case("BoardOutlineClearance"))
        .filter(|r| r.scope.iter().all(|s| scope_has_net(s, name)))
        .collect();
    rules.sort_by_key(|r| r.priority);
    rules
        .iter()
        .find_map(|r| {
            r.params
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("GAP"))
                .and_then(|(_, v)| Length::parse(v))
        })
        .map(Length::mil)
        .unwrap_or(0.0)
}

/// Pours the pour at `index` again and returns its new copper.
pub fn pour(board: &Board, index: usize) -> Vec<Polygon> {
    pour_among(board, &Book::new(board), &board.geometry.polygons, index)
}

/// Pours every pour that has an outline but no copper on the board, the
/// way a file saved with its pours unpoured or shelved needs. Earlier
/// pours first, as Altium pours them. Returns how many pours got copper.
pub fn pour_missing(board: &mut Board) -> usize {
    let g = &board.geometry;
    let has: std::collections::HashSet<u32> = g.polygons.iter().filter_map(|p| p.pour).collect();
    let mut todo: Vec<usize> = (0..g.pours.len())
        .filter(|&i| {
            g.pours[i].outline.len() >= 3 && !g.pours[i].shelved && !has.contains(&(i as u32))
        })
        .collect();
    if todo.is_empty() {
        return 0;
    }
    todo.sort_by_key(|&i| (g.pours[i].order, i));
    // Pours on different layers do not meet: each layer is poured on its
    // own thread, its pours in order.
    let mut layers: Vec<(LayerRef, Vec<usize>)> = Vec::new();
    for i in todo {
        let l = &g.pours[i].layer;
        match layers.iter_mut().find(|(k, _)| k == l) {
            Some((_, v)) => v.push(i),
            None => layers.push((l.clone(), vec![i])),
        }
    }
    let b: &Board = board;
    let book = &Book::new(b);
    let poured: Vec<(usize, Vec<Polygon>)> = std::thread::scope(|s| {
        let jobs: Vec<_> = layers
            .iter()
            .map(|(l, todo)| {
                s.spawn(move || {
                    let mut after: Vec<Polygon> = b
                        .geometry
                        .polygons
                        .iter()
                        .filter(|p| p.layer == *l)
                        .cloned()
                        .collect();
                    let had = after.len();
                    let mut filled = 0;
                    for &i in todo {
                        let new = pour_among(b, book, &after, i);
                        filled += usize::from(!new.is_empty());
                        after.extend(new);
                    }
                    (filled, after.split_off(had))
                })
            })
            .collect();
        jobs.into_iter()
            .map(|j| j.join().expect("pour thread"))
            .collect()
    });
    let mut filled = 0;
    for (n, new) in poured {
        filled += n;
        board.geometry.polygons.extend(new);
    }
    filled
}

/// Marks the nets whose connections run through a pour that has no
/// copper on the board (hatched, shelved or never poured), so checks that
/// need the copper leave them out; nets whose pours are poured are
/// checked like any other.
pub fn mark_unpoured(board: &mut Board) {
    let has: std::collections::HashSet<u32> = board
        .geometry
        .polygons
        .iter()
        .filter_map(|p| p.pour)
        .collect();
    for n in &mut board.nets {
        n.has_pour = false;
    }
    for (i, p) in board.geometry.pours.iter().enumerate() {
        if has.contains(&(i as u32)) {
            continue;
        }
        if let Some(n) = p.net.and_then(|n| board.nets.get_mut(n as usize)) {
            n.has_pour = true;
        }
    }
}

/// As `pour`, with `areas` standing for the board's copper areas.
fn pour_among(board: &Board, book: &Book, areas: &[Polygon], index: usize) -> Vec<Polygon> {
    let g = &board.geometry;
    let Some(def) = g.pours.get(index).filter(|d| !d.shelved) else {
        return Vec::new();
    };
    let plane = plane_gap(board, &def.layer);
    let gaps = match plane {
        Some(g) => Gaps {
            track: g,
            arc: g,
            smd: g,
            th: g,
            via: g,
            area: g,
            hole: g,
        },
        None => pour_gaps(board, def.net),
    };
    let clearance = gaps.max();
    let LayerRef::Copper(layer) = def.layer else {
        return Vec::new();
    };
    if def.outline.len() < 3 {
        return Vec::new();
    }
    let outline: Vec<P> = def.outline.iter().map(|&p| mil(p)).collect();
    let b = bbox(&outline);
    let reach = [
        b[0] - clearance - 500.0,
        b[1] - clearance - 500.0,
        b[2] + clearance + 500.0,
        b[3] + clearance + 500.0,
    ];
    // Whether what goes through `pts` comes near the pour at all.
    let near = |pts: &[P], wide: f64| {
        let b = bbox(pts);
        let b = [b[0] - wide, b[1] - wide, b[2] + wide, b[3] + wide];
        overlaps(b, reach)
    };
    let net = def.net;
    // Each object's own gap by the rules, as the design rule check asks.
    let needs = book.pour(net, layer);
    let need = |item, obj, other, part, ends, usual: f64| match plane {
        Some(g) => g,
        None => (needs.of(item, obj, other, part, ends)).unwrap_or(usual),
    };
    let mut cuts: Vec<Vec<P>> = Vec::new();
    // Areas with their holes.
    let mut groups: Vec<Vec<Vec<P>>> = Vec::new();
    // Copper of the pour's own net inside the pour: what live islands touch.
    let mut anchors: Vec<P> = Vec::new();
    let add = |mut ring: Vec<P>, cuts: &mut Vec<Vec<P>>| {
        if ring.len() >= 3 && overlaps(bbox(&ring), reach) {
            if area(&ring) < 0.0 {
                ring.reverse();
            }
            cuts.push(ring);
        }
    };
    let connect = Connect::of(board, def.connect, def.net, layer, b);
    let mut reliefs: Vec<Vec<P>> = Vec::new();
    let mut spokes: Vec<Vec<P>> = Vec::new();
    // Reliefs round pads of their own outline.
    let mut more: Vec<Vec<P>> = Vec::new();
    let mut relieve =
        |c: P, sx: f64, sy: f64, deg: f64, shape: PadShape, style: &Style, cut: bool| {
            if let Style::Relief {
                gap,
                width,
                entries,
                diagonal,
            } = *style
            {
                if cut {
                    reliefs.push(land(c, sx, sy, deg, shape, gap));
                }
                // Long enough to cross the gap at the land's corners too.
                let reach = sx.hypot(sy) / 2.0 + gap + 2.0;
                for k in 0..entries {
                    let a =
                        deg + if diagonal { 45.0 } else { 0.0 } + 360.0 / entries as f64 * k as f64;
                    let (s, co) = a.to_radians().sin_cos();
                    spokes.push(rect(
                        [c[0] + co * reach / 2.0, c[1] + s * reach / 2.0],
                        reach,
                        width,
                        a,
                    ));
                }
            }
        };
    let on = |l: &LayerRef| *l == LayerRef::Copper(layer);
    // Copper on the layer, and keepouts that count there.
    let bars = |l: &LayerRef| on(l) || l.keeps_out(layer);

    for (i, t) in g.tracks.iter().enumerate().filter(|(_, t)| bars(&t.layer)) {
        let (a, z) = (mil(t.start), mil(t.end));
        if !near(&[a, z], t.width.mil()) {
            continue;
        }
        if t.net.is_some() && t.net == net {
            anchors.extend([a, z, [(a[0] + z[0]) / 2.0, (a[1] + z[1]) / 2.0]]);
        } else {
            let gap = match t.layer.keepout() {
                Some(_) => gaps.track,
                None => need(
                    Item::Track(i),
                    Obj::Track,
                    t.net,
                    t.component,
                    [a, z],
                    gaps.track,
                ),
            };
            add(capsule(a, z, t.width.mil() / 2.0 + gap), &mut cuts);
        }
    }
    for (i, a) in g.arcs.iter().enumerate().filter(|(_, a)| bars(&a.layer)) {
        let c = mil(a.center);
        let r = a.radius.mil();
        let mut sweep = a.end_deg - a.start_deg;
        if sweep <= 0.0 {
            sweep += 360.0;
        }
        // Chords no more than 0.1 mil inside the arc.
        let step = 2.0 * (1.0 - 0.1 / r.max(0.2)).acos().to_degrees();
        let n = ((sweep / step.min(10.0)).ceil() as usize).max(1);
        let pts: Vec<P> = (0..=n)
            .map(|k| {
                let t = (a.start_deg + sweep * k as f64 / n as f64).to_radians();
                [c[0] + r * t.cos(), c[1] + r * t.sin()]
            })
            .collect();
        if !near(&pts, a.width.mil()) {
            continue;
        }
        if a.net.is_some() && a.net == net {
            anchors.extend(pts);
        } else {
            let ends = [pts[0], pts[n]];
            let gap = match a.layer.keepout() {
                Some(_) => gaps.arc,
                None => need(Item::Arc(i), Obj::Arc, a.net, a.component, ends, gaps.arc),
            };
            for w in pts.windows(2) {
                add(
                    capsule(w[0], w[1], a.width.mil() / 2.0 + gap + 0.1),
                    &mut cuts,
                );
            }
        }
    }
    for (i, v) in g.vias.iter().enumerate() {
        let (lo, hi) = (v.from_layer.min(v.to_layer), v.from_layer.max(v.to_layer));
        if layer < lo || layer > hi {
            continue;
        }
        let c = mil(v.at);
        if !near(&[c], v.diameter.mil()) {
            continue;
        }
        // Where the via is backdrilled its barrel is gone: no copper to
        // join, and the larger drill to keep clear of.
        let drilled = v
            .drilled(layer)
            .map(|d| d.mil() / 2.0 + gaps.via.max(gaps.hole));
        if let Some(r) = drilled {
            add(capsule(c, [c[0] + 1e-6, c[1]], r), &mut cuts);
            continue;
        }
        if v.net.is_some() && v.net == net {
            anchors.push(c);
            let d = v
                .rings
                .iter()
                .find(|(l, _)| *l == layer)
                .map(|(_, d)| *d)
                .unwrap_or(v.diameter)
                .mil();
            let style = connect.style(&Thing {
                net,
                obj: Obj::Via,
                component: None,
                hole: Some(v.hole.mil()),
                layer: Some(layer),
                bbox: Some([
                    c[0] - d / 2.0,
                    c[1] - d / 2.0,
                    c[0] + d / 2.0,
                    c[1] + d / 2.0,
                ]),
            });
            relieve(c, d, d, 0.0, PadShape::Round, &style, true);
            continue;
        }
        // The pad on this layer, if Altium kept one there, and the hole:
        // each kept back by its own gap.
        let pad = v
            .rings
            .iter()
            .find(|(l, _)| *l == layer)
            .map(|(_, d)| *d)
            .unwrap_or(if v.rings.is_empty() {
                v.diameter
            } else {
                v.hole
            });
        let r = if pad.0 > v.hole.0 {
            pad.mil() / 2.0 + need(Item::Via(i), Obj::Via, v.net, None, [c, c], gaps.via)
        } else {
            0.0
        }
        .max(v.hole.mil() / 2.0 + gaps.hole);
        add(capsule(c, [c[0] + 1e-6, c[1]], r), &mut cuts);
    }
    for (i, p) in g.pads.iter().enumerate() {
        let through = p.layer == LayerRef::AllCopper;
        if !through && !on(&p.layer) {
            continue;
        }
        let c = mil(p.at);
        // An outline of its own may lie off its middle: a wide berth.
        if !near(&[c], 1000.0 + p.size_x.mil().max(p.size_y.mil())) {
            continue;
        }
        let ours = p.net.is_some() && p.net == net;
        // The land on this layer, or only the hole where a through pad
        // has no land here.
        let shape = if !p.stack.is_empty() {
            p.stack.iter().find(|l| l.layer == layer).map(|l| {
                let size = (l.size_x.mil(), l.size_y.mil(), l.rotation_deg, l.shape);
                (size, &l.outline)
            })
        } else {
            let size = (p.size_x.mil(), p.size_y.mil(), p.rotation_deg, p.shape);
            Some((size, &p.outline))
        };
        let ring = shape.as_ref().and_then(|(_, o)| own_ring(o));
        let shape = shape.map(|(size, _)| size);
        if ours {
            if let Some((sx, sy, deg, sh)) = shape {
                anchors.push(c);
                let style = connect.style(&Thing {
                    net,
                    obj: if p.hole.0 > 0 {
                        Obj::ThPad
                    } else {
                        Obj::SmdPad
                    },
                    component: p.component,
                    hole: (p.hole.0 > 0).then(|| p.hole.mil()),
                    layer: Some(layer),
                    bbox: Some({
                        let r = sx.max(sy) / 2.0;
                        [c[0] - r, c[1] - r, c[0] + r, c[1] + r]
                    }),
                });
                let mut style = style.for_pad(p.fab.join, gaps.smd);
                if let Style::Relief { diagonal, .. } = &mut style {
                    *diagonal |= def.kicad && sh == PadShape::Round && (sx - sy).abs() < 0.01;
                }
                match (&ring, &style) {
                    (Some(r), Style::Relief { gap, .. }) => {
                        // Spokes long enough to leave the farthest corner.
                        let far = r.iter().map(|q| (q[0] - c[0]).hypot(q[1] - c[1]));
                        let far = far.fold(0.0, f64::max) * std::f64::consts::SQRT_2;
                        more.extend(grown(r, *gap));
                        relieve(c, far, far, deg, sh, &style, false);
                    }
                    _ => relieve(c, sx, sy, deg, sh, &style, true),
                }
            }
            continue;
        }
        let (obj, usual) = match p.hole.0 > 0 {
            true => (Obj::ThPad, gaps.th),
            false => (Obj::SmdPad, gaps.smd),
        };
        let gap = need(Item::Pad(i), obj, p.net, p.component, [c, c], usual);
        // The land, and the hole kept back by its own gap.
        if let Some(r) = &ring {
            if overlaps(bbox(r), reach) {
                cuts.extend(grown(r, gap));
            }
        } else if let Some((sx, sy, deg, sh)) = shape {
            add(land(c, sx, sy, deg, sh, gap), &mut cuts)
        }
        if p.hole.0 > 0 {
            add(
                capsule(c, [c[0] + 1e-6, c[1]], p.hole.mil() / 2.0 + gaps.hole),
                &mut cuts,
            )
        }
    }
    // Other copper areas on the layer: other pours' copper and fixed
    // regions, kept clear by growing their outlines; and keepout areas.
    // Other pours of the same net: what lies on them is joined.
    let mut kin: Vec<Vec<P>> = Vec::new();
    let keepouts = g.areas.iter().filter(|f| f.layer.keeps_out(layer));
    let others = (areas.iter()).filter(|f| bars(&f.layer) && f.pour != Some(index as u32));
    for (i, f) in others.chain(keepouts).enumerate() {
        let ring: Vec<P> = f.outline.iter().map(|&q| mil(q)).collect();
        if ring.len() < 3 || !overlaps(bbox(&ring), reach) {
            continue;
        }
        if f.net.is_some() && f.net == net {
            if def.kicad && f.pour.is_some() {
                kin.push(ring);
            }
            continue;
        }
        // The area grown by the clearance; holes wound the other way, so
        // what is left of them stays open.
        let mut shape = vec![ring];
        if area(&shape[0]) < 0.0 {
            shape[0].reverse();
        }
        for h in &f.holes {
            let mut h: Vec<P> = h.iter().map(|&q| mil(q)).collect();
            if h.len() >= 3 {
                if area(&h) > 0.0 {
                    h.reverse();
                }
                shape.push(h);
            }
        }
        let gap = match f.layer.keepout() {
            Some(_) => keepout_gap(board).unwrap_or(gaps.area),
            None => {
                let obj = match f.pour {
                    Some(_) => Obj::Pour,
                    None => Obj::Region,
                };
                // A room's rule may take only a part of the area: the
                // widest gap asked along it, at up to 64 places.
                let near_by: Vec<P> = (shape[0].iter().copied())
                    .filter(|&q| near(&[q], 40.0))
                    .collect();
                let step = near_by.len() / 64 + 1;
                let at = |q: P| need(Item::Polygon(i), obj, f.net, f.component, [q, q], gaps.area);
                (near_by.iter().step_by(step).map(|&q| at(q)))
                    .reduce(f64::max)
                    .unwrap_or_else(|| at(shape[0][0]))
            }
        };
        if gap <= 0.0 {
            groups.push(shape);
            continue;
        }
        let style = OutlineStyle::new(gap / 0.05f64.cos()).line_join(LineJoin::Round(0.1));
        groups.extend(shape.outline(&style));
    }
    // Polygon cutouts leave their area empty, with no clearance.
    for f in g
        .cutouts
        .iter()
        .filter(|f| on(&f.layer) || f.layer == LayerRef::AllCopper)
    {
        let Some(ring) = own_ring(&f.outline).filter(|r| overlaps(bbox(r), reach)) else {
            continue;
        };
        let holes = f.holes.iter().filter_map(|h| own_ring(h));
        let holes = holes.map(|h| h.into_iter().rev().collect());
        groups.push(std::iter::once(ring).chain(holes).collect());
    }
    // Where a zone of the board lacks this layer there is nothing to pour
    // on; the end of the layer there is a board edge like any other.
    let bare = match def.layer {
        LayerRef::Copper(l) => crate::step::missing(board, l),
        _ => Vec::new(),
    };
    let ends: Vec<Vec<P>> = bare.iter().flatten().cloned().collect();
    groups.extend(bare);
    // Keep back from the board edge, and from its cutouts: no copper over a
    // hole in the board, whatever the rule.
    let edge = outline_clearance(board, def.net);
    let holes = (g.slots.iter()).map(|s| s.iter().map(|&q| mil(q)).collect::<Vec<P>>());
    let holes: Vec<Vec<P>> = holes
        .filter(|r| r.len() >= 3 && overlaps(bbox(r), reach))
        .collect();
    if edge > 0.0 {
        let ring: Vec<P> = g.outline.iter().map(|&q| mil(q)).collect();
        for ring in std::iter::once(&ring).chain(&holes).chain(&ends) {
            let n = ring.len();
            for i in 0..n {
                add(capsule(ring[i], ring[(i + 1) % n], edge), &mut cuts);
            }
        }
    }
    for h in holes {
        add(h, &mut cuts);
    }

    // Only on the board: a pour drawn past its edge stops there.
    let board_ring: Vec<P> = g.outline.iter().map(|&q| mil(q)).collect();
    let subject: Vec<Vec<P>> = if board_ring.len() >= 3 {
        vec![outline.clone()]
            .overlay(&vec![board_ring], OverlayRule::Intersect, FillRule::NonZero)
            .into_iter()
            .flatten()
            .collect()
    } else {
        vec![outline.clone()]
    };
    let one = cuts.into_iter().map(|r| vec![r]);
    let cuts = merged(one.chain(groups).collect());
    let mut clip = cuts.clone();
    clip.extend(reliefs);
    clip.extend(more);
    let mut shapes = subject.overlay(&clip, OverlayRule::Difference, FillRule::NonZero);
    if !spokes.is_empty() {
        // Spokes join own-net pads across their air gaps, where they stay
        // clear of everything else.
        let spokes = spokes.overlay(&cuts, OverlayRule::Difference, FillRule::NonZero);
        let spokes: Vec<Vec<P>> = spokes.into_iter().flatten().collect();
        let spokes = spokes.overlay(&subject, OverlayRule::Intersect, FillRule::NonZero);
        let base: Vec<Vec<P>> = shapes.into_iter().flatten().collect();
        let add: Vec<Vec<P>> = spokes.into_iter().flatten().collect();
        shapes = base.overlay(&add, OverlayRule::Union, FillRule::NonZero);
    }

    let inside = |p: P, r: &[P]| {
        let mut odd = false;
        let n = r.len();
        for i in 0..n {
            let (a, b) = (r[i], r[(i + n - 1) % n]);
            if (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
            {
                odd = !odd;
            }
        }
        odd
    };
    if def.min_width > 0.1 {
        shapes = without_slivers(shapes, def.min_width);
    }
    // Whether a piece holds something of the pour's own net.
    let joined = |s: &[Vec<P>]| {
        let within =
            |a: P, b: [f64; 4]| a[0] >= b[0] && a[0] <= b[2] && a[1] >= b[1] && a[1] <= b[3];
        let boxes: Vec<[f64; 4]> = s.iter().map(|r| bbox(r)).collect();
        let on_kin = |k: &Vec<P>| {
            overlaps(bbox(k), boxes[0])
                && (k.iter().any(|&q| within(q, boxes[0]) && inside(q, &s[0]))
                    || s[0].iter().any(|&q| inside(q, k)))
        };
        kin.iter().any(on_kin)
            || anchors.iter().any(|&a| {
                within(a, boxes[0])
                    && inside(a, &s[0])
                    && !s[1..]
                        .iter()
                        .zip(&boxes[1..])
                        .any(|(h, &b)| within(a, b) && inside(a, h))
            })
    };
    shapes
        .into_iter()
        .filter(|s| {
            let size = s.first().map_or(0.0, |r| area(r).abs());
            if size <= 4.0 {
                return false;
            }
            let small = size <= def.min_island;
            if small && !def.kicad {
                return false;
            }
            !(small || def.remove_dead) || net.is_none() || joined(s)
        })
        .flat_map(|s| match &def.hatch {
            Some(h) => hatched(s, h),
            None => vec![s],
        })
        .map(|s| {
            let mut rings = s.into_iter();
            let outer = rings.next().unwrap_or_default();
            Polygon {
                teardrop: false,
                layer: def.layer.clone(),
                net,
                outline: outer.into_iter().map(point).collect(),
                holes: rings
                    .filter(|h| h.len() >= 3)
                    .map(|h| h.into_iter().map(point).collect())
                    .collect(),
                pour: Some(index as u32),
                component: None,
            }
        })
        .collect()
}

/// A poured area (outer ring and holes) as hatched copper: a border
/// `width` wide inside every ring, and lines `width` wide on a `grid`
/// pitch at the style's angles, the grid fixed to the board's origin so
/// neighbouring pours line up.
fn hatched(shape: Vec<Vec<P>>, h: &crate::Hatch) -> Vec<Vec<Vec<P>>> {
    let w = h.width.max(0.1);
    let grid = h.grid.max(w * 1.01);
    let Some(outer) = shape.first() else {
        return Vec::new();
    };
    let b = bbox(outer);
    let mut pattern: Vec<Vec<P>> = Vec::new();
    // The border: each edge swept by a capsule as wide as the band, so
    // what lies inside the area is a band `w` wide.
    for ring in &shape {
        let n = ring.len();
        for i in 0..n {
            let mut c = capsule(ring[i], ring[(i + 1) % n], w);
            if area(&c) < 0.0 {
                c.reverse();
            }
            pattern.push(c);
        }
    }
    let corners = [[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]]];
    for &deg in h.style.angles() {
        let (s, c) = deg.to_radians().sin_cos();
        let (u, nrm) = ([c, s], [-s, c]);
        let dot = |p: P, d: P| p[0] * d[0] + p[1] * d[1];
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        let (mut t0, mut t1) = (f64::MAX, f64::MIN);
        for &q in &corners {
            lo = lo.min(dot(q, nrm));
            hi = hi.max(dot(q, nrm));
            t0 = t0.min(dot(q, u));
            t1 = t1.max(dot(q, u));
        }
        let len = t1 - t0 + 2.0 * w;
        let tm = (t0 + t1) / 2.0;
        let mut k = (lo / grid).floor() as i64;
        while (k as f64) * grid <= hi + grid {
            let at = k as f64 * grid;
            pattern.push(rect(
                [at * nrm[0] + tm * u[0], at * nrm[1] + tm * u[1]],
                len,
                w,
                deg,
            ));
            k += 1;
        }
    }
    pattern.overlay(&shape, OverlayRule::Intersect, FillRule::NonZero)
}

/// Board area an edit changes, in mil, and the copper layers it is on.
fn touched(board: &Board, e: &Edit) -> Option<([f64; 4], Vec<u8>)> {
    let n = board.stackup.copper_layers().count().max(1) as u8;
    let one = |l: &LayerRef| match l {
        LayerRef::Copper(i) => vec![*i],
        LayerRef::AllCopper => (0..n).collect(),
        // A keepout line or arc cuts the pours it counts on.
        l => (0..n).filter(|&i| l.keeps_out(i)).collect(),
    };
    match e {
        Edit::InsertTrack { track: t, .. } | Edit::RemoveTrack { track: t, .. } => {
            let w = t.width.mil();
            let b = bbox(&[mil(t.start), mil(t.end)]);
            Some(([b[0] - w, b[1] - w, b[2] + w, b[3] + w], one(&t.layer)))
        }
        Edit::InsertArc { arc: a, .. } | Edit::RemoveArc { arc: a, .. } => {
            let c = mil(a.center);
            let r = a.radius.mil() + a.width.mil();
            Some(([c[0] - r, c[1] - r, c[0] + r, c[1] + r], one(&a.layer)))
        }
        Edit::InsertVia { via: v, .. } | Edit::RemoveVia { via: v, .. } => {
            let c = mil(v.at);
            let r = v.diameter.mil();
            let (lo, hi) = (v.from_layer.min(v.to_layer), v.from_layer.max(v.to_layer));
            Some((
                [c[0] - r, c[1] - r, c[0] + r, c[1] + r],
                (lo..=hi).collect(),
            ))
        }
        Edit::InsertPad { pad: p, .. } | Edit::RemovePad { pad: p, .. } => {
            let c = mil(p.at);
            let r = p.size_x.mil().max(p.size_y.mil()).max(p.hole.mil());
            let on = if p.hole.0 > 0 {
                (0..n).collect()
            } else {
                one(&p.layer)
            };
            Some(([c[0] - r, c[1] - r, c[0] + r, c[1] + r], on))
        }
        Edit::PlaceComponent { index, from, to } => {
            let b = crate::place::area(board, *index, *from, *to)?;
            Some((b, (0..n).collect()))
        }
        Edit::Flex { before, after } => {
            // Where layers come or go.
            let (b, a) = (&before.0, &after.0);
            let changed = (b.iter().filter(|z| !a.contains(z)))
                .chain(a.iter().filter(|z| !b.contains(z)))
                .flat_map(|z| z.outline.iter().map(|&q| mil(q)));
            let ring: Vec<P> = changed.collect();
            (!ring.is_empty()).then(|| (bbox(&ring), (0..n).collect()))
        }
        Edit::Fab { .. }
        | Edit::Mechanical { .. }
        | Edit::Rules { .. }
        | Edit::Classes { .. }
        | Edit::Unions { .. }
        | Edit::Locks { .. }
        | Edit::Notes { .. }
        | Edit::OutputJob { .. } => None,
        Edit::Netlist { pads, .. } => {
            // Pads that change net: pours about them connect differently.
            let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
            for p in pads
                .iter()
                .filter_map(|&(i, ..)| board.geometry.pads.get(i))
            {
                let c = mil(p.at);
                let r = p.size_x.mil().max(p.size_y.mil());
                b = [
                    b[0].min(c[0] - r),
                    b[1].min(c[1] - r),
                    b[2].max(c[0] + r),
                    b[3].max(c[1] + r),
                ];
            }
            (b[0] <= b[2]).then(|| (b, (0..n).collect()))
        }
        Edit::Parts { area, .. } | Edit::Shapes { area, .. } => area.map(|b| (b, (0..n).collect())),
        Edit::SetPolygons { before, after } => {
            // Teardrops added or taken away: pours about them clear them
            // or fill where they were. Other area changes (pouring) don't
            // pour again.
            let key = |p: &Polygon| (format!("{:?}", p.layer), p.outline.first().copied());
            let old: std::collections::HashSet<_> =
                before.iter().filter(|p| p.teardrop).map(key).collect();
            let new: std::collections::HashSet<_> =
                after.iter().filter(|p| p.teardrop).map(key).collect();
            let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
            let mut layers = Vec::new();
            for p in before
                .iter()
                .filter(|p| p.teardrop && !new.contains(&key(p)))
                .chain(
                    after
                        .iter()
                        .filter(|p| p.teardrop && !old.contains(&key(p))),
                )
            {
                let r: Vec<P> = p.outline.iter().map(|&q| mil(q)).collect();
                let pb = bbox(&r);
                b = [
                    b[0].min(pb[0]),
                    b[1].min(pb[1]),
                    b[2].max(pb[2]),
                    b[3].max(pb[3]),
                ];
                for l in one(&p.layer) {
                    if !layers.contains(&l) {
                        layers.push(l);
                    }
                }
            }
            (b[0] <= b[2]).then_some((b, layers))
        }
        Edit::MoveComponent { .. } => None,
    }
}

/// After `edits` have been applied: pours the pours they touch again, as
/// one edit that replaces the board's copper areas (so undo restores the
/// old ones). `None` when no pour is touched.
pub fn repour_after(board: &Board, edits: &[Edit]) -> Option<Edit> {
    let g = &board.geometry;
    let clearance = 50.0;
    let areas: Vec<([f64; 4], Vec<u8>)> = edits.iter().filter_map(|e| touched(board, e)).collect();
    let mut hit: Vec<usize> = g
        .pours
        .iter()
        .enumerate()
        .filter(|(_, p)| p.outline.len() >= 3)
        .filter(|(_, p)| {
            let LayerRef::Copper(l) = p.layer else {
                return false;
            };
            let ring: Vec<P> = p.outline.iter().map(|&q| mil(q)).collect();
            let b = bbox(&ring);
            let b = [
                b[0] - clearance,
                b[1] - clearance,
                b[2] + clearance,
                b[3] + clearance,
            ];
            areas
                .iter()
                .any(|(a, ls)| ls.contains(&l) && overlaps(*a, b))
        })
        .map(|(i, _)| i)
        .collect();
    if hit.is_empty() {
        return None;
    }
    // Earlier pours first, so later ones keep clear of their new copper.
    hit.sort_by_key(|&i| g.pours[i].order);
    let mut after = g.polygons.clone();
    let book = Book::new(board);
    for i in hit {
        let new = pour_among(board, &book, &after, i);
        after.retain(|f| f.pour != Some(i as u32));
        after.extend(new);
    }
    Some(Edit::SetPolygons {
        before: g.polygons.clone(),
        after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_lands_keep_the_gap_and_no_more() {
        let c = [100.0, 50.0];
        for e in [0.2, 4.0, 8.0, 60.0] {
            let ring = super::round_rect(c, 40.0, 20.0, 30.0, e);
            // Distance from the pad to each corner and edge of the ring.
            let (s, co) = 30f64.to_radians().sin_cos();
            let far = |p: P| {
                let d = [p[0] - c[0], p[1] - c[1]];
                let (x, y) = ((d[0] * co + d[1] * s).abs(), (d[1] * co - d[0] * s).abs());
                (x - 20.0).max(0.0).hypot((y - 10.0).max(0.0))
            };
            for i in 0..ring.len() {
                let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                for t in [0.0, 0.5] {
                    let d = far([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
                    assert!(d > e - 1e-6 && d < e + 0.3, "{e}: {d}");
                }
            }
            assert!(area(&ring) > 0.0);
        }
    }
    use crate::*;

    fn p(x: f64, y: f64) -> Point {
        Point {
            x: Length::from_mil(x),
            y: Length::from_mil(y),
        }
    }

    fn board() -> Board {
        let mut b = Board {
            nets: vec![
                Net {
                    name: "GND".into(),
                    ..Default::default()
                },
                Net {
                    name: "SIG".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        b.geometry.pours.push(Pour {
            layer: LayerRef::Copper(0),
            net: Some(0),
            outline: vec![
                p(0.0, 0.0),
                p(1000.0, 0.0),
                p(1000.0, 1000.0),
                p(0.0, 1000.0),
            ],
            remove_dead: true,
            order: 0,
            min_island: 0.0,
            kicad: false,
            min_width: 0.0,
            connect: None,
            hatch: None,
            shelved: false,
        });
        // A GND pad so the pour is live.
        b.geometry.pads.push(Pad {
            layer: LayerRef::Copper(0),
            net: Some(0),
            component: None,
            name: "1".into(),
            at: p(100.0, 100.0),
            size_x: Length::from_mil(40.0),
            size_y: Length::from_mil(40.0),
            hole: Length(0),
            shape: PadShape::Rect,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        });
        b
    }

    fn copper(polys: &[Polygon]) -> f64 {
        polys
            .iter()
            .map(|f| {
                let o: Vec<P> = f.outline.iter().map(|&q| mil(q)).collect();
                area(&o).abs()
                    - f.holes
                        .iter()
                        .map(|h| area(&h.iter().map(|&q| mil(q)).collect::<Vec<_>>()).abs())
                        .sum::<f64>()
            })
            .sum()
    }

    fn clearance(b: &mut Board, priority: i32, scope: [&str; 2], gap: &str) {
        b.rules.push(Rule {
            name: format!("C{priority}"),
            kind: "Clearance".into(),
            enabled: true,
            priority: priority as _,
            scope: scope.map(String::from).to_vec(),
            params: [("GAP".to_string(), gap.to_string())].into_iter().collect(),
        });
    }

    fn wall(x: f64, net: u32) -> Track {
        Track {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(net),
            start: p(x, -50.0),
            end: p(x, 1050.0),
            width: Length::from_mil(10.0),
            text: false,
        }
    }

    /// The copper's reach from a line at `x` to its left.
    fn left_of(polys: &[Polygon], x: f64) -> f64 {
        let xs = polys.iter().flat_map(|f| &f.outline).map(|q| q.x.mil());
        x - xs.filter(|&v| v < x).fold(f64::MIN, f64::max)
    }

    #[test]
    fn a_small_piece_that_joins_something_stays_the_kicad_way() {
        let mut b = board();
        // Cuts off a strip on the left with a pad in it, one on the right
        // with none.
        b.geometry.tracks.extend([wall(130.0, 1), wall(900.0, 1)]);
        b.geometry.pours[0].min_island = 200_000.0;
        let altium = pour(&b, 0);
        b.geometry.pours[0].kicad = true;
        let kicad = pour(&b, 0);
        let has = |v: &[Polygon], x: f64| {
            let within = |f: &Polygon| {
                let xs = || f.outline.iter().map(|q| q.x.mil());
                xs().fold(f64::MAX, f64::min) < x && xs().fold(f64::MIN, f64::max) > x
            };
            v.iter().any(within)
        };
        assert!(!has(&altium, 50.0) && !has(&altium, 950.0));
        assert!(has(&kicad, 50.0) && !has(&kicad, 950.0));
    }

    #[test]
    fn a_rule_for_one_net_leaves_the_others_their_gap() {
        let mut b = board();
        b.nets.push(Net {
            name: "FAST".into(),
            ..Default::default()
        });
        b.geometry.pours[0].remove_dead = false;
        b.geometry.tracks.extend([wall(300.0, 1), wall(700.0, 2)]);
        clearance(&mut b, 1, ["InPolygon", "InNet('FAST')"], "40mil");
        clearance(&mut b, 2, ["InPolygon", "All"], "8mil");
        let v = pour(&b, 0);
        // Half the track, the rule's gap and the 0.25 mil put on top of it.
        let (slow, fast) = (left_of(&v, 300.0), left_of(&v, 700.0));
        assert!((slow - 13.25).abs() < 0.02, "{slow} {fast}");
        assert!((fast - 45.25).abs() < 0.02, "{fast}");
    }

    #[test]
    fn necks_thinner_than_the_pour_allows_go() {
        let mut b = board();
        b.geometry.pours[0].remove_dead = false;
        // Two walls with 3.5 mil of copper left between them.
        b.geometry.tracks.extend([wall(500.0, 1), wall(530.0, 1)]);
        clearance(&mut b, 1, ["All", "All"], "8mil");
        let all = pour(&b, 0);
        assert_eq!(all.len(), 3);
        b.geometry.pours[0].min_width = 6.0;
        let kept = pour(&b, 0);
        assert_eq!(kept.len(), 2);
        let gone = copper(&all) - copper(&kept);
        assert!((gone - 3500.0).abs() < 20.0, "{gone}");
    }

    #[test]
    fn a_pad_can_choose_how_it_joins() {
        let mut b = board();
        let relief = Join::Relief {
            gap: 10.0,
            width: 8.0,
            spokes: 4,
            diagonal: false,
        };
        b.geometry.pours[0].connect = Some(PourConnect {
            th_pads: relief,
            smd_pads: relief,
            vias: relief,
        });
        let open = |b: &Board| 1_000_000.0 - copper(&pour(b, 0));
        // 60 mil square with round corners, less the 8 mil cross of spokes.
        let usual = open(&b);
        assert!((usual - 2620.0).abs() < 10.0, "{usual}");
        b.geometry.pads[0].fab.join = Some(Join::Direct);
        assert!(open(&b).abs() < 1.0);
        b.geometry.pads[0].fab.join = Some(Join::None { gap: 0.0 });
        assert!(open(&b) > usual);
    }

    #[test]
    fn large_arcs_keep_their_whole_gap() {
        let mut b = board();
        clearance(&mut b, 1, ["All", "All"], "6mil");
        b.geometry.arcs.push(Arc {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(1),
            center: p(500.0, 500.0),
            radius: Length::from_mil(350.0),
            start_deg: 0.0,
            end_deg: 360.0,
            width: Length::from_mil(8.0),
        });
        b.geometry.pours[0].remove_dead = false;
        for f in pour(&b, 0) {
            for r in std::iter::once(&f.outline).chain(&f.holes) {
                let r: Vec<P> = r.iter().map(|&q| mil(q)).collect();
                for (i, a) in r.iter().enumerate() {
                    let z = r[(i + 1) % r.len()];
                    let m = [(a[0] + z[0]) / 2.0 - 500.0, (a[1] + z[1]) / 2.0 - 500.0];
                    let gap = (m[0].hypot(m[1]) - 350.0).abs() - 4.0;
                    assert!(gap > 5.99, "{gap}");
                }
            }
        }
    }

    #[test]
    fn a_track_of_another_net_is_cleared_and_given_back() {
        let mut b = board();
        let full = pour(&b, 0);
        assert_eq!(full.len(), 1);
        assert!((copper(&full) - 1_000_000.0).abs() < 1.0);
        b.geometry.polygons = full;
        let track = Track {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(1),
            start: p(500.0, 200.0),
            end: p(500.0, 800.0),
            width: Length::from_mil(10.0),
            text: false,
        };
        let add = Edit::InsertTrack { index: 0, track };
        add.apply(&mut b);
        let e = repour_after(&b, std::slice::from_ref(&add)).expect("pour touched");
        e.apply(&mut b);
        let cut = copper(&b.geometry.polygons);
        // 600 long, 10 wide plus the clearance each side, round ends.
        let w = 10.0 + 2.0 * pour_gaps(&b, Some(0)).track;
        let gone = 1_000_000.0 - cut;
        assert!(gone > w * 600.0 && gone < w * 1.05 * (600.0 + w), "{gone}");
        // Taking the track away fills the gap again.
        let del = add.inverse();
        del.apply(&mut b);
        let e = repour_after(&b, std::slice::from_ref(&del)).unwrap();
        e.apply(&mut b);
        assert!((copper(&b.geometry.polygons) - 1_000_000.0).abs() < 1.0);
    }

    #[test]
    fn a_board_cutout_has_no_copper_over_it() {
        let mut b = board();
        let ring = vec![
            p(400.0, 400.0),
            p(400.0, 600.0),
            p(600.0, 600.0),
            p(600.0, 400.0),
        ];
        b.geometry.slots.push(ring);
        assert!((copper(&pour(&b, 0)) - 960_000.0).abs() < 1.0);
        // The edge clearance rule holds round it too.
        b.rules.push(crate::Rule {
            kind: "BoardOutlineClearance".into(),
            name: "Edge".into(),
            enabled: true,
            priority: 1,
            scope: Vec::new(),
            params: [("GAP".to_string(), "10mil".to_string())].into(),
        });
        b.geometry.outline.clear();
        let left = copper(&pour(&b, 0));
        assert!(
            (left - (1_000_000.0 - 220.0 * 220.0)).abs() < 100.0,
            "{left}"
        );
    }

    #[test]
    fn a_step_without_the_layer_has_no_copper() {
        let mut b = board();
        let LayerRef::Copper(l) = b.geometry.pours[0].layer else {
            panic!("a copper pour");
        };
        b.stackup = crate::newdoc::stackup(4, 1.6);
        let open = crate::step::Depth {
            open: l + 1,
            from_below: false,
        };
        let ring = [
            [800.0, 0.0],
            [1000.0, 0.0],
            [1000.0, 1000.0],
            [800.0, 1000.0],
        ];
        let z = crate::step::zone(&b, &ring, open).unwrap();
        let whole = copper(&pour(&b, 0));
        let e = Edit::Flex {
            before: Box::default(),
            after: Box::new((vec![z.clone()], Vec::new())),
        };
        b.zones.push(z);
        let got = pour(&b, 0);
        assert!(got
            .iter()
            .all(|f| f.outline.iter().all(|q| q.x.mil() < 800.1)));
        assert!(copper(&got) > 0.7 * whole && copper(&got) < 0.81 * whole);
        // Making the step pours again by itself.
        assert!(repour_after(&b, &[e]).is_some());
    }

    #[test]
    fn hatched_pour_is_a_border_and_a_grid() {
        let mut b = board();
        b.geometry.pours[0].hatch = Some(Hatch {
            style: HatchStyle::Grid90,
            width: 10.0,
            grid: 50.0,
        });
        let h = pour(&b, 0);
        assert_eq!(h.len(), 1, "one connected piece");
        let cu = copper(&h);
        // 20 lines each way 10 wide over 1000, less the crossings, plus a
        // 10 wide border: about 36-40% copper.
        assert!(cu > 300_000.0 && cu < 450_000.0, "{cu}");
        // The openings are holes: (1000 - 2 * 10) / 50 gives about 19 x 19.
        assert!(
            h[0].holes.len() > 300 && h[0].holes.len() < 420,
            "{}",
            h[0].holes.len()
        );
        b.geometry.pours[0].hatch = Some(Hatch {
            style: HatchStyle::Outline,
            width: 10.0,
            grid: 50.0,
        });
        let o = copper(&pour(&b, 0));
        // The band comes out a little wider: the capsules circumscribe.
        assert!((o - (1_000_000.0 - 980.0 * 980.0)).abs() < 1200.0, "{o}");
    }

    #[test]
    fn islands_without_own_copper_are_dropped() {
        let mut b = board();
        // A wall of another net cuts the pour in two; only the half with
        // the GND pad stays.
        b.geometry.tracks.push(Track {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(1),
            start: p(500.0, -100.0),
            end: p(500.0, 1100.0),
            width: Length::from_mil(10.0),
            text: false,
        });
        let f = pour(&b, 0);
        assert_eq!(f.len(), 1);
        let c = copper(&f);
        assert!(c < 500_000.0 && c > 480_000.0, "{c}");
    }

    #[test]
    fn pours_saved_without_copper_are_poured_and_their_nets_checked() {
        let mut b = board();
        // A hatched pour, which Trace cannot pour: its net stays unchecked.
        b.geometry.pours.push(Pour {
            layer: LayerRef::Copper(0),
            net: Some(1),
            outline: Vec::new(),
            remove_dead: true,
            order: 1,
            min_island: 0.0,
            kicad: false,
            min_width: 0.0,
            connect: None,
            hatch: None,
            shelved: false,
        });
        assert_eq!(pour_missing(&mut b), 1);
        assert!(b.geometry.polygons.iter().all(|p| p.pour == Some(0)));
        assert_eq!(pour_missing(&mut b), 0, "already poured");
        mark_unpoured(&mut b);
        assert!(!b.nets[0].has_pour);
        assert!(b.nets[1].has_pour);
    }

    #[test]
    fn cutouts_holes_and_connect_rules() {
        let mut b = board();
        // A cutout takes its area and no more.
        b.geometry.cutouts.push(Polygon {
            teardrop: false,
            layer: LayerRef::Copper(0),
            net: None,
            outline: vec![
                p(600.0, 600.0),
                p(700.0, 600.0),
                p(700.0, 700.0),
                p(600.0, 700.0),
            ],
            holes: Vec::new(),
            pour: None,
            component: None,
        });
        let c = copper(&pour(&b, 0));
        assert!((c - 990_000.0).abs() < 1.0, "{c}");
        b.geometry.cutouts.clear();
        // A via of another net with its pad removed on this layer keeps the
        // pour back from its hole by the hole gap.
        b.rules.push(Rule {
            kind: "Clearance".into(),
            name: "Clearance_Poly".into(),
            enabled: true,
            priority: 1,
            scope: vec!["InPolygon".into(), "All".into()],
            params: [
                ("GAP".to_string(), "5mil".to_string()),
                (
                    "OBJECTCLEARANCES".to_string(),
                    "ClearanceObj_Poly-ClearanceObj_Hole:80000".to_string(),
                ),
            ]
            .into(),
        });
        b.geometry.vias.push(Via {
            net: Some(1),
            from_layer: 0,
            to_layer: 1,
            at: p(300.0, 300.0),
            diameter: Length::from_mil(18.0),
            hole: Length::from_mil(8.0),
            rings: vec![(0, Length::from_mil(8.0)), (1, Length::from_mil(18.0))],
            fab: Default::default(),
        });
        let void = 1_000_000.0 - copper(&pour(&b, 0));
        let r = (void / std::f64::consts::PI).sqrt();
        assert!((r - 12.0).abs() < 0.3, "{r}");
        b.geometry.vias.clear();
        // A small-holed GND pad: a rule for such pads connects it directly
        // where the board-wide rule asks for a relief.
        let relief = |b: &Board| 1_000_000.0 - copper(&pour(b, 0));
        b.geometry.pads.push(Pad {
            layer: LayerRef::AllCopper,
            net: Some(0),
            component: None,
            name: "2".into(),
            at: p(500.0, 500.0),
            size_x: Length::from_mil(60.0),
            size_y: Length::from_mil(60.0),
            hole: Length::from_mil(30.0),
            shape: PadShape::Round,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        });
        let rule = |name: &str, priority, scope: &str, style: &str| Rule {
            kind: "PolygonConnect".into(),
            name: name.into(),
            enabled: true,
            priority,
            scope: vec!["All".into(), scope.into()],
            params: [
                ("CONNECTSTYLE".to_string(), style.to_string()),
                ("AIRGAPWIDTH".to_string(), "10mil".to_string()),
                ("RELIEFCONDUCTORWIDTH".to_string(), "10mil".to_string()),
            ]
            .into(),
        };
        b.rules.push(rule("PolygonConnect", 3, "All", "Relief"));
        let both = relief(&b);
        b.rules.push(rule(
            "Thermal Pads",
            2,
            "IsPad and HoleSize <= 39",
            "Direct",
        ));
        // Only the surface pad, which has no hole, keeps its relief.
        let one = relief(&b);
        assert!(one > 1000.0 && both - one > 2000.0, "{both} {one}");
    }

    #[test]
    fn a_pour_stays_out_of_a_keepout_area() {
        let mut b = board();
        let size = |b: &Board| -> f64 {
            let ring = |r: &Vec<Point>| area(&r.iter().map(|&q| mil(q)).collect::<Vec<_>>()).abs();
            (pour(b, 0).iter())
                .map(|p| ring(&p.outline) - p.holes.iter().map(ring).sum::<f64>())
                .sum()
        };
        let before = size(&b);
        let at = |x, y| Point::mil(x, y);
        b.geometry.areas.push(Polygon {
            layer: LayerRef::KeepoutOn(0),
            outline: vec![
                at(400.0, 400.0),
                at(600.0, 400.0),
                at(600.0, 600.0),
                at(400.0, 600.0),
            ],
            net: None,
            holes: Vec::new(),
            pour: None,
            component: None,
            teardrop: false,
        });
        assert!(before - size(&b) >= 200.0 * 200.0 - 1.0);
        // One that bars only tracks lets it by.
        b.geometry.areas[0].layer = LayerRef::keep(Some(0), crate::geometry::bars::TRACK);
        assert!((before - size(&b)).abs() < 1.0);
    }

    #[test]
    fn a_keepout_line_refills_the_pour_under_it() {
        let mut b = board();
        for layer in [LayerRef::TopSilk, LayerRef::Keepout] {
            let e = crate::dxf::drawn(
                &b,
                &[crate::dxf::Item::Line([200.0, 500.0], [800.0, 500.0])],
                &layer,
                10.0,
            );
            crate::edit::apply_all(&mut b, &e);
            let cut = repour_after(&b, &e);
            assert_eq!(cut.is_some(), layer == LayerRef::Keepout, "{layer:?}");
        }
    }
}
