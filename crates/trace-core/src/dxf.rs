//! Reads DXF drawings (text DXF, any release): lines, arcs, circles,
//! polylines with bulges, ellipses, splines and blocks, each on its layer,
//! to use as the board's outline and cutouts or as lines on a layer.

use crate::edit::Edit;
use crate::route::P;
use crate::{Arc, Board, LayerRef, Length, Point, Track};
use std::collections::HashMap;

/// One piece of a drawing, in the drawing's units.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Line(P, P),
    /// Centre, radius, start and end in degrees, counter-clockwise; a whole
    /// circle when they are 360 apart.
    Arc(P, f64, f64, f64),
}

#[derive(Clone, Debug, Default)]
pub struct Drawing {
    pub items: Vec<(String, Item)>,
    /// Millimetres in one unit, when the file says.
    pub unit_mm: Option<f64>,
    /// Entities left out, by kind: texts, hatches, dimensions.
    pub left: std::collections::BTreeMap<String, usize>,
}

/// A POLYLINE being read: layer, placement, closed, corners with bulges.
type Open = (String, Map, bool, Vec<(P, f64)>);

type Pairs<'a> = Vec<(i32, &'a str)>;

/// An entity: its kind and its group codes.
struct Entity<'a> {
    kind: &'a str,
    codes: Pairs<'a>,
}

impl Entity<'_> {
    fn num(&self, code: i32) -> Option<f64> {
        let v = self.codes.iter().find(|c| c.0 == code)?;
        v.1.parse().ok().filter(|v: &f64| v.is_finite())
    }
    fn or(&self, code: i32, d: f64) -> f64 {
        self.num(code).unwrap_or(d)
    }
    fn all(&self, code: i32) -> Vec<f64> {
        (self.codes.iter().filter(|c| c.0 == code))
            .filter_map(|c| c.1.parse().ok())
            .filter(|v: &f64| v.is_finite())
            .collect()
    }
    fn text(&self, code: i32) -> &str {
        let v = self.codes.iter().find(|c| c.0 == code);
        v.map_or("", |c| c.1)
    }
    fn point(&self, x: i32) -> Option<P> {
        Some([self.num(x)?, self.num(x + 10)?])
    }
    /// Polyline corners: (point, bulge to the next).
    fn corners(&self) -> Vec<(P, f64)> {
        let mut out: Vec<(P, f64)> = Vec::new();
        for &(code, v) in &self.codes {
            let Ok(v) = v.parse::<f64>() else { continue };
            match (code, out.last_mut()) {
                (10, _) => out.push(([v, 0.0], 0.0)),
                (20, Some(p)) => p.0[1] = v,
                (42, Some(p)) => p.1 = v,
                _ => {}
            }
        }
        out
    }
    /// Drawn seen from below: x runs the other way.
    fn mirrored(&self) -> bool {
        self.or(230, 1.0) < 0.0
    }
}

/// A placement: x' = a x + c y + e, y' = b x + d y + f.
#[derive(Clone, Copy)]
struct Map([f64; 6]);

impl Map {
    const SAME: Map = Map([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    fn of(&self, p: P) -> P {
        let [a, b, c, d, e, f] = self.0;
        [a * p[0] + c * p[1] + e, b * p[0] + d * p[1] + f]
    }
    /// `self` after `inner`.
    fn after(&self, inner: Map) -> Map {
        let o = self.of([inner.0[4], inner.0[5]]);
        let v = |x: f64, y: f64| {
            let [a, b, c, d, ..] = self.0;
            [a * x + c * y, b * x + d * y]
        };
        let (x, y) = (v(inner.0[0], inner.0[1]), v(inner.0[2], inner.0[3]));
        Map([x[0], x[1], y[0], y[1], o[0], o[1]])
    }
    /// The scale and whether it mirrors, when circles stay circles.
    fn round(&self) -> Option<(f64, bool)> {
        let [a, b, c, d, ..] = self.0;
        let (x, y) = (a.hypot(b), c.hypot(d));
        let even = (x - y).abs() < 1e-6 * x.max(y) && (a * c + b * d).abs() < 1e-6 * x * y;
        even.then_some((x, a * d - b * c < 0.0))
    }
}

const FULL: f64 = 360.0;
/// A nested block deeper than this is a file that includes itself.
const DEEP: usize = 16;
/// More pieces than any board drawing has.
const MOST: usize = 2_000_000;

struct Reader<'a> {
    blocks: HashMap<String, (P, Vec<Entity<'a>>)>,
    out: Drawing,
}

fn degrees(c: P, p: P) -> f64 {
    (p[1] - c[1])
        .atan2(p[0] - c[0])
        .to_degrees()
        .rem_euclid(FULL)
}

/// The arc from `a` to `b` with a polyline's `bulge` (the tangent of a
/// quarter of its turn; below zero clockwise).
fn bulged(a: P, b: P, bulge: f64) -> Item {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let chord = dx.hypot(dy);
    if bulge.abs() < 1e-9 || chord < 1e-12 {
        return Item::Line(a, b);
    }
    let r = chord * (1.0 + bulge * bulge) / (4.0 * bulge.abs());
    let k = (1.0 - bulge * bulge) / (4.0 * bulge);
    let c = [(a[0] + b[0]) / 2.0 - dy * k, (a[1] + b[1]) / 2.0 + dx * k];
    let (s, e) = match bulge > 0.0 {
        true => (degrees(c, a), degrees(c, b)),
        false => (degrees(c, b), degrees(c, a)),
    };
    Item::Arc(c, r, s, if e > s { e } else { e + FULL })
}

impl<'a> Reader<'a> {
    fn put(&mut self, layer: &str, m: &Map, item: Item) {
        if self.out.items.len() >= MOST {
            return;
        }
        match item {
            Item::Line(a, b) => {
                let (a, b) = (m.of(a), m.of(b));
                if a != b {
                    self.out.items.push((layer.into(), Item::Line(a, b)));
                }
            }
            Item::Arc(c, r, s, e) => {
                let at = |t: f64| {
                    let t = t.to_radians();
                    m.of([c[0] + r * t.cos(), c[1] + r * t.sin()])
                };
                let Some((k, flip)) = m.round() else {
                    let n = ((e - s) / 5.0).ceil().max(2.0) as usize;
                    let step = (e - s) / n as f64;
                    let pts: Vec<P> = (0..=n).map(|i| at(s + step * i as f64)).collect();
                    self.run(layer, &Map::SAME, &pts);
                    return;
                };
                let centre = m.of(c);
                let arc = if e - s >= FULL - 1e-9 {
                    Item::Arc(centre, r * k, 0.0, FULL)
                } else {
                    let from = degrees(centre, at(if flip { e } else { s }));
                    Item::Arc(centre, r * k, from, from + (e - s))
                };
                if r * k > 0.0 {
                    self.out.items.push((layer.into(), arc));
                }
            }
        }
    }

    fn run(&mut self, layer: &str, m: &Map, pts: &[P]) {
        for w in pts.windows(2) {
            self.put(layer, m, Item::Line(w[0], w[1]));
        }
    }

    fn poly(&mut self, layer: &str, m: &Map, pts: &[(P, f64)], closed: bool) {
        for (i, &(a, bulge)) in pts.iter().enumerate() {
            let next = match pts.get(i + 1) {
                Some(n) => n,
                None if closed && pts.len() > 1 => &pts[0],
                None => break,
            };
            self.put(layer, m, bulged(a, next.0, bulge));
        }
    }

    /// Draws `list`, placed by `m`; `over` is the layer a block's layer 0
    /// takes from where it is placed.
    fn draw(&mut self, list: &[Entity<'a>], m: Map, over: Option<&str>, deep: usize) {
        let mut open: Option<Open> = None;
        for e in list {
            let own = e.text(8);
            let layer = match over {
                Some(o) if own == "0" || own.is_empty() => o,
                _ => own,
            };
            let m = match e.mirrored() {
                true => m.after(Map([-1.0, 0.0, 0.0, 1.0, 0.0, 0.0])),
                false => m,
            };
            match e.kind {
                "LINE" => {
                    // A line's ends are not turned by its extrusion.
                    let m = match e.mirrored() {
                        true => m.after(Map([-1.0, 0.0, 0.0, 1.0, 0.0, 0.0])),
                        false => m,
                    };
                    if let (Some(a), Some(b)) = (e.point(10), e.point(11)) {
                        self.put(layer, &m, Item::Line(a, b));
                    }
                }
                "CIRCLE" | "ARC" => {
                    if let (Some(c), Some(r)) = (e.point(10), e.num(40)) {
                        let (s, mut t) = match e.kind {
                            "ARC" => (e.or(50, 0.0), e.or(51, FULL)),
                            _ => (0.0, FULL),
                        };
                        let s = s.rem_euclid(FULL);
                        t = t.rem_euclid(FULL);
                        if t <= s {
                            t += FULL;
                        }
                        self.put(layer, &m, Item::Arc(c, r, s, t));
                    }
                }
                "LWPOLYLINE" => {
                    let closed = e.or(70, 0.0) as i64 & 1 != 0;
                    self.poly(layer, &m, &e.corners(), closed);
                }
                "POLYLINE" => {
                    let flags = e.or(70, 0.0) as i64;
                    // Meshes are not outlines.
                    if flags & (16 | 64) == 0 {
                        open = Some((layer.into(), m, flags & 1 != 0, Vec::new()));
                    }
                }
                "VERTEX" => {
                    if let Some(o) = &mut open {
                        // Spline frame points are not on the curve.
                        if e.or(70, 0.0) as i64 & 16 == 0 {
                            o.3.extend(e.point(10).map(|p| (p, e.or(42, 0.0))));
                        }
                    }
                }
                "SEQEND" => {
                    if let Some((l, m, closed, pts)) = open.take() {
                        self.poly(&l, &m, &pts, closed);
                    }
                }
                "ELLIPSE" => {
                    if let (Some(c), Some(a)) = (e.point(10), e.point(11)) {
                        let k = e.or(40, 1.0);
                        let (s, mut t) = (e.or(41, 0.0), e.or(42, std::f64::consts::TAU));
                        if t <= s {
                            t += std::f64::consts::TAU;
                        }
                        let n = ((t - s) / 0.05).ceil().clamp(8.0, 256.0) as usize;
                        let pts: Vec<P> = (0..=n)
                            .map(|i| {
                                let (y, x) = (s + (t - s) * i as f64 / n as f64).sin_cos();
                                [
                                    c[0] + a[0] * x - a[1] * k * y,
                                    c[1] + a[1] * x + a[0] * k * y,
                                ]
                            })
                            .collect();
                        self.run(layer, &m, &pts);
                    }
                }
                "SPLINE" => {
                    let pts = spline(e);
                    self.run(layer, &m, &pts);
                }
                "INSERT" if deep < DEEP => {
                    let Some(at) = e.point(10) else { continue };
                    let Some((base, list)) = self.blocks.remove(e.text(2)) else {
                        continue;
                    };
                    let (sin, cos) = e.or(50, 0.0).to_radians().sin_cos();
                    let (sx, sy) = (e.or(41, 1.0), e.or(42, 1.0));
                    let (nx, ny) = (e.or(70, 1.0).max(1.0), e.or(71, 1.0).max(1.0));
                    let (gx, gy) = (e.or(44, 0.0), e.or(45, 0.0));
                    let spin = Map([cos, sin, -sin, cos, at[0], at[1]]);
                    'grid: for i in 0..nx.min(1000.0) as usize {
                        for j in 0..ny.min(1000.0) as usize {
                            if self.out.items.len() >= MOST {
                                break 'grid;
                            }
                            let step = [gx * i as f64 - sx * base[0], gy * j as f64 - sy * base[1]];
                            let own = Map([sx, 0.0, 0.0, sy, step[0], step[1]]);
                            self.draw(&list, m.after(spin).after(own), Some(layer), deep + 1);
                        }
                    }
                    self.blocks.insert(e.text(2).into(), (base, list));
                }
                "ATTRIB" | "VIEWPORT" | "INSERT" => {}
                k => *self.out.left.entry(k.into()).or_default() += 1,
            }
        }
    }
}

/// Points along a spline: through its fit points when it has no control
/// points, else by its knots and weights.
fn spline(e: &Entity) -> Vec<P> {
    let pair = |x: i32| -> Vec<P> {
        let (x, y) = (e.all(x), e.all(x + 10));
        x.into_iter().zip(y).map(|(x, y)| [x, y]).collect()
    };
    let (ctrl, knots) = (pair(10), e.all(40));
    let deg = e.or(71, 3.0).clamp(1.0, 10.0) as usize;
    if ctrl.len() <= deg || knots.len() != ctrl.len() + deg + 1 {
        let fit = pair(11);
        return if fit.len() > 1 { fit } else { ctrl };
    }
    let mut w = e.all(41);
    if w.len() != ctrl.len() {
        w = vec![1.0; ctrl.len()];
    }
    let (lo, hi) = (knots[deg], knots[ctrl.len()]);
    let n = ((ctrl.len() - deg) * 12).min(20_000);
    (0..=n)
        .map(|i| {
            let t = lo + (hi - lo) * i as f64 / n as f64;
            // The knot span t lies in, then de Boor's steps.
            let k = (deg..ctrl.len())
                .rev()
                .find(|&k| knots[k] <= t && knots[k] < knots[k + 1])
                .unwrap_or(deg);
            let mut d: Vec<[f64; 3]> = (0..=deg)
                .map(|j| {
                    let i = j + k - deg;
                    [ctrl[i][0] * w[i], ctrl[i][1] * w[i], w[i]]
                })
                .collect();
            for r in 1..=deg {
                for j in (r..=deg).rev() {
                    let (a, b) = (knots[j + k - deg], knots[j + 1 + k - r]);
                    let u = if b > a { (t - a) / (b - a) } else { 0.0 };
                    let last = d[j - 1];
                    for (v, l) in d[j].iter_mut().zip(last) {
                        *v = l * (1.0 - u) + *v * u;
                    }
                }
            }
            let q = d[deg];
            [q[0] / q[2], q[1] / q[2]]
        })
        .collect()
}

/// Reads a DXF file's bytes.
pub fn read(bytes: &[u8]) -> Result<Drawing, String> {
    if bytes.starts_with(b"AutoCAD Binary DXF") {
        return Err("This is a binary DXF. Save it as a text (ASCII) DXF.".into());
    }
    if bytes.starts_with(b"AC10") {
        return Err("This is a DWG file. Save it as DXF.".into());
    }
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.lines();
    let mut pairs: Pairs = Vec::new();
    while let (Some(c), Some(v)) = (lines.next(), lines.next()) {
        let Ok(c) = c.trim().trim_start_matches('\u{feff}').parse() else {
            return Err(format!("Not a DXF file (line {}).", pairs.len() * 2 + 1));
        };
        pairs.push((c, v.trim()));
    }
    // Entities by section; blocks by name.
    let (mut section, mut unit) = ("", None);
    let mut main: Vec<Entity> = Vec::new();
    let mut blocks: HashMap<String, (P, Vec<Entity>)> = HashMap::new();
    let mut block: Option<(String, P, Vec<Entity>)> = None;
    let mut i = 0;
    while i < pairs.len() {
        let (code, kind) = pairs[i];
        let end = (i + 1..pairs.len())
            .find(|&j| pairs[j].0 == 0)
            .unwrap_or(pairs.len());
        if code != 0 {
            i += 1;
            continue;
        }
        let e = Entity {
            kind,
            codes: pairs[i + 1..end].to_vec(),
        };
        i = end;
        match (section, kind) {
            (_, "SECTION") => {
                section = pairs[i.min(pairs.len()) - e.codes.len()..i]
                    .iter()
                    .find(|p| p.0 == 2)
                    .map_or("", |p| p.1);
                if section == "HEADER" {
                    let at = e.codes.iter().position(|c| *c == (9, "$INSUNITS"));
                    let v = at.and_then(|k| e.codes.get(k + 1));
                    unit = match v.and_then(|v| v.1.parse::<i32>().ok()) {
                        Some(1) => Some(25.4),
                        Some(4) => Some(1.0),
                        Some(5) => Some(10.0),
                        Some(6) => Some(1000.0),
                        Some(9) => Some(0.0254),
                        Some(13) => Some(0.001),
                        _ => None,
                    };
                }
            }
            (_, "ENDSEC") => section = "",
            ("ENTITIES", _) => main.push(e),
            ("BLOCKS", "BLOCK") => {
                let base = e.point(10).unwrap_or([0.0; 2]);
                block = Some((e.text(2).into(), base, Vec::new()));
            }
            ("BLOCKS", "ENDBLK") => {
                if let Some((name, base, list)) = block.take() {
                    blocks.insert(name, (base, list));
                }
            }
            ("BLOCKS", _) => {
                if let Some(b) = &mut block {
                    b.2.push(e);
                }
            }
            _ => {}
        }
    }
    let mut r = Reader {
        blocks,
        out: Drawing {
            unit_mm: unit,
            ..Default::default()
        },
    };
    r.draw(&main, Map::SAME, None, 0);
    if r.out.items.is_empty() {
        return Err("No lines, arcs or circles in this DXF.".into());
    }
    Ok(r.out)
}

impl Item {
    fn ends(&self) -> (P, P) {
        match *self {
            Item::Line(a, b) => (a, b),
            Item::Arc(c, r, s, e) => {
                let at = |t: f64| {
                    let t = t.to_radians();
                    [c[0] + r * t.cos(), c[1] + r * t.sin()]
                };
                (at(s), at(e))
            }
        }
    }

    /// The piece as points, arcs in chords no more than `tol` off.
    pub fn points(&self, tol: f64) -> Vec<P> {
        match *self {
            Item::Line(a, b) => vec![a, b],
            Item::Arc(c, r, s, e) => {
                let step = 2.0 * (1.0 - (tol / r).min(0.5)).acos().to_degrees();
                let n = ((e - s) / step.max(0.5)).ceil().max(1.0) as usize;
                let n = if e - s >= FULL - 1e-9 { n.max(12) } else { n };
                (0..=n)
                    .map(|i| {
                        let t = (s + (e - s) * i as f64 / n as f64).to_radians();
                        [c[0] + r * t.cos(), c[1] + r * t.sin()]
                    })
                    .collect()
            }
        }
    }

    fn scaled(&self, k: f64, by: P) -> Item {
        let p = |q: P| [q[0] * k + by[0], q[1] * k + by[1]];
        match *self {
            Item::Line(a, b) => Item::Line(p(a), p(b)),
            Item::Arc(c, r, s, e) => Item::Arc(p(c), r * k, s, e),
        }
    }
}

impl Drawing {
    /// The layers used, in the order met, with how many pieces are on each.
    pub fn layers(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = Vec::new();
        let mut at: HashMap<&str, usize> = HashMap::new();
        for (l, _) in &self.items {
            let i = *at.entry(l).or_insert_with(|| {
                out.push((l.clone(), 0));
                out.len() - 1
            });
            out[i].1 += 1;
        }
        out
    }

    /// The pieces on the layers `on` takes, `k` times as big, then moved
    /// by `by`.
    pub fn take(&self, on: impl Fn(&str) -> bool, k: f64, by: P) -> Vec<Item> {
        (self.items.iter().filter(|(l, _)| on(l)))
            .map(|(_, i)| i.scaled(k, by))
            .collect()
    }
}

/// The box round `items`.
pub fn extent(items: &[Item]) -> Option<[f64; 4]> {
    let mut b: Option<[f64; 4]> = None;
    for q in items.iter().flat_map(|i| i.points(1e-3)) {
        let o = b.unwrap_or([q[0], q[1], q[0], q[1]]);
        b = Some([
            o[0].min(q[0]),
            o[1].min(q[1]),
            o[2].max(q[0]),
            o[3].max(q[1]),
        ]);
    }
    b
}

fn area(r: &[P]) -> f64 {
    let n = r.len();
    (0..n)
        .map(|i| r[i][0] * r[(i + 1) % n][1] - r[(i + 1) % n][0] * r[i][1])
        .sum::<f64>()
        / 2.0
}

/// Joins pieces (mil) whose ends lie within `tol` into closed rings, the
/// biggest first. Also how many pieces close no ring.
pub fn rings(items: &[Item], tol: f64) -> (Vec<Vec<P>>, usize) {
    let near = |a: P, b: P| (a[0] - b[0]).hypot(a[1] - b[1]) <= tol;
    let cell = |p: P| ((p[0] / tol).floor() as i64, (p[1] / tol).floor() as i64);
    let ends: Vec<(P, P)> = items.iter().map(Item::ends).collect();
    let mut at: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    let mut used = vec![false; items.len()];
    let mut out: Vec<Vec<P>> = Vec::new();
    for (i, (a, b)) in ends.iter().enumerate() {
        if near(*a, *b) {
            // A circle by itself; a speck joins nothing.
            used[i] = true;
            if matches!(items[i], Item::Arc(..)) {
                out.push(items[i].points(0.1));
            }
            continue;
        }
        at.entry(cell(*a)).or_default().push(i);
        at.entry(cell(*b)).or_default().push(i);
    }
    let mut lost = 0;
    for first in 0..items.len() {
        if used[first] {
            continue;
        }
        used[first] = true;
        let mut ring = items[first].points(0.1);
        let mut parts = 1;
        let closed = loop {
            let tip = ring[ring.len() - 1];
            if near(tip, ring[0]) {
                break true;
            }
            let (x, y) = cell(tip);
            let next = (x - 1..=x + 1)
                .flat_map(|x| (y - 1..=y + 1).map(move |y| (x, y)))
                .filter_map(|c| at.get(&c))
                .flatten()
                .copied()
                .filter(|&j| !used[j] && (near(ends[j].0, tip) || near(ends[j].1, tip)))
                .min_by(|&a, &b| {
                    let far = |j: usize| {
                        let d = |q: P| (q[0] - tip[0]).hypot(q[1] - tip[1]);
                        d(ends[j].0).min(d(ends[j].1))
                    };
                    far(a).total_cmp(&far(b)).then(a.cmp(&b))
                });
            let Some(j) = next else { break false };
            used[j] = true;
            parts += 1;
            let mut pts = items[j].points(0.1);
            if !near(pts[0], tip) {
                pts.reverse();
            }
            ring.extend(pts.into_iter().skip(1));
        };
        match closed {
            true => out.push(ring),
            false => lost += parts,
        }
    }
    for r in &mut out {
        r.pop();
        if area(r) < 0.0 {
            r.reverse();
        }
    }
    out.retain(|r| r.len() >= 3 && area(r) > 1.0);
    out.sort_by(|a, b| area(b).total_cmp(&area(a)));
    (out, lost)
}

fn point(p: P) -> Point {
    Point::mil(p[0], p[1])
}

/// The edits that make the biggest ring the board's shape and the others
/// inside it cutouts. `Err` says what is wrong.
pub fn board_shape(board: &Board, items: &[Item]) -> Result<(Vec<Edit>, usize), String> {
    let (mut rings, lost) = rings(items, 1.0);
    if rings.is_empty() {
        return Err(match lost {
            0 => "Nothing closed to make a board from.".into(),
            n => format!("No closed ring: {n} pieces have ends that do not meet."),
        });
    }
    let outline = rings.remove(0);
    let holes: Vec<Vec<P>> = rings
        .into_iter()
        .filter(|r| crate::route::inside(r[0], &outline))
        .collect();
    let n = holes.len();
    let edits = crate::shape::set_board(board, &outline, &holes);
    Ok((edits, n))
}

/// The edits that draw `items` (mil) as lines and arcs on `layer`.
pub fn drawn(board: &Board, items: &[Item], layer: &LayerRef, width: f64) -> Vec<Edit> {
    let (mut t, mut a) = (board.geometry.tracks.len(), board.geometry.arcs.len());
    let width = Length::from_mil(width);
    items
        .iter()
        .map(|i| match *i {
            Item::Line(p, q) => {
                t += 1;
                Edit::InsertTrack {
                    index: t - 1,
                    track: Track {
                        layer: layer.clone(),
                        net: None,
                        start: point(p),
                        end: point(q),
                        width,
                        component: None,
                        text: false,
                    },
                }
            }
            Item::Arc(c, r, start_deg, end_deg) => {
                a += 1;
                Edit::InsertArc {
                    index: a - 1,
                    arc: Arc {
                        layer: layer.clone(),
                        net: None,
                        center: point(c),
                        radius: Length::from_mil(r),
                        start_deg,
                        end_deg,
                        width,
                        component: None,
                    },
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dxf(body: &str) -> Drawing {
        let s = format!(
            "0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n{}0\nEOF\n",
            body.replace(' ', "\n")
        );
        read(s.as_bytes()).unwrap()
    }

    fn main(e: &str) -> String {
        format!("0 SECTION 2 ENTITIES {e} 0 ENDSEC\n")
    }

    #[test]
    fn a_board_with_round_corners_and_a_hole() {
        // Two bulged corners, one side left to a separate line drawn the
        // other way, and a circle.
        let d = dxf(&main(
            "0 LWPOLYLINE 8 EDGE 90 4 70 0 10 0 20 0 10 90 20 0 42 0.41421356 10 100 20 10 \
             10 100 20 50 10 0 20 50 0 LINE 8 EDGE 10 0 20 0 11 0 21 50 \
             0 CIRCLE 8 HOLES 10 20 20 25 40 3 0 TEXT 8 NOTES 1 hello",
        ));
        assert_eq!(d.unit_mm, Some(1.0));
        assert_eq!(d.left["TEXT"], 1);
        assert_eq!(d.layers(), [("EDGE".into(), 5), ("HOLES".into(), 1)]);
        let k = 1.0 / 0.0254;
        let items = d.take(|_| true, k, [0.0; 2]);
        let (r, lost) = rings(&items, 1.0);
        assert_eq!((r.len(), lost), (2, 0));
        let want = (100.0 * 50.0 - (1.0 - std::f64::consts::FRAC_PI_4) * 100.0) * k * k;
        assert!(
            (area(&r[0]) / want - 1.0).abs() < 1e-3,
            "{}",
            area(&r[0]) / want
        );
        assert!((area(&r[1]) / (9.0 * std::f64::consts::PI * k * k) - 1.0).abs() < 1e-2);
        let mut b = Board::default();
        let (e, holes) = board_shape(&b, &items).unwrap();
        assert_eq!(holes, 1);
        crate::edit::apply_all(&mut b, &e);
        assert_eq!(b.geometry.slots.len(), 1);
        assert!(
            (b.geometry
                .outline
                .iter()
                .map(|p| p.x.mm())
                .fold(0.0, f64::max)
                - 100.0)
                < 1e-3
        );
        // Without the left side nothing closes.
        let open = d.take(|_| true, k, [0.0; 2])[..4].to_vec();
        assert!(board_shape(&b, &open).unwrap_err().contains("do not meet"));
    }

    #[test]
    fn blocks_are_placed_turned_and_mirrored() {
        let d = dxf(&format!(
            "0 SECTION 2 BLOCKS 0 BLOCK 2 B 10 1 20 0 0 LINE 8 0 10 1 20 0 11 3 21 0 \
             0 ARC 8 A 10 1 20 0 40 1 50 0 51 90 0 ENDBLK 0 ENDSEC\n{}",
            main("0 INSERT 8 L 2 B 10 10 20 5 41 -1 42 1 50 90")
        ));
        assert_eq!(d.items.len(), 2);
        let near = |a: P, b: P| assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9, "{a:?} {b:?}");
        // The block's layer 0 takes the insert's layer.
        assert_eq!((d.items[0].0.as_str(), d.items[1].0.as_str()), ("L", "A"));
        // Mirrored in x, then turned a quarter: +x becomes -y.
        let (a, b) = d.items[0].1.ends();
        near(a, [10.0, 5.0]);
        near(b, [10.0, 3.0]);
        let (a, b) = d.items[1].1.ends();
        near(a, [9.0, 5.0]);
        near(b, [10.0, 4.0]);
    }

    #[test]
    fn splines_and_ellipses_follow_their_curves() {
        // A quarter circle as a rational spline.
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let d = dxf(&main(&format!(
            "0 SPLINE 8 S 71 2 40 0 40 0 40 0 40 1 40 1 40 1 41 1 41 {w} 41 1 \
             10 5 20 0 10 5 20 5 10 0 20 5 0 ELLIPSE 8 E 10 0 20 0 11 4 21 0 40 0.5"
        )));
        for (l, i) in &d.items {
            let (a, b) = i.ends();
            for q in [a, b] {
                let off = match l.as_str() {
                    "S" => q[0].hypot(q[1]) - 5.0,
                    _ => (q[0] / 4.0).hypot(q[1] / 2.0) - 1.0,
                };
                assert!(off.abs() < 1e-9, "{l} {q:?}");
            }
        }
        assert_eq!(rings(&d.take(|l| l == "E", 40.0, [0.0; 2]), 1.0).0.len(), 1);
    }

    #[test]
    fn odd_files_are_refused_not_crashed_on() {
        for s in [
            "",
            "hello\nworld\n",
            "0\nSECTION\n2",
            "0\nSECTION\n2\nENTITIES\n0\nLINE\n",
        ] {
            assert!(read(s.as_bytes()).is_err());
        }
        // A block that places itself.
        let s = "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nB\n0\nINSERT\n2\nB\n10\n0\n20\n0\n0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nINSERT\n2\nB\n10\n0\n20\n0\n0\nENDSEC\n";
        assert!(read(s.as_bytes()).is_err());
    }
}
