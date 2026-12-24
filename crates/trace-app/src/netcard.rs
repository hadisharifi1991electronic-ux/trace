//! The card of the net lit by Ctrl+click: its length on each layer, how far
//! its impedance wanders, its delay and resistance, and where it runs with
//! no plane over or under it. Those places are marked on the board.

use crate::modes::{BAD, GOOD, QUIET, WARN};
use crate::routecard::Planes;
use eframe::egui::{self, Color32};
use trace_core::impedance::layer_geometry;
use trace_core::{Board, LayerRef, Stackup};

type P = [f64; 2];

/// Shorter runs off the plane (mil) are not told: the clear ring of a via
/// is as large.
const GAP: f64 = 20.0;
/// Resistance of copper, ohm mil, at 20 degrees.
const RHO: f64 = 6.787e-4;

pub struct Card {
    pub lines: Vec<(String, Color32)>,
    /// Runs with no plane over or under them.
    pub gaps: Vec<[P; 2]>,
    /// Where to look at them, one after the other, and which is next.
    stops: Vec<P>,
    next: usize,
}

impl Card {
    /// The next place with no plane, its number, and how many there are.
    pub fn go(&mut self) -> Option<(P, usize, usize)> {
        let n = self.stops.len();
        let i = self.next % n.max(1);
        let p = *self.stops.get(i)?;
        self.next = i + 1;
        Some((p, i + 1, n))
    }
}

/// One straight piece of the net's copper.
struct Bit {
    layer: u8,
    w: f64,
    a: P,
    b: P,
}

impl Bit {
    fn len(&self) -> f64 {
        (self.a[0] - self.b[0]).hypot(self.a[1] - self.b[1])
    }
    fn at(&self, t: f64) -> P {
        [0, 1].map(|k| self.a[k] + (self.b[k] - self.a[k]) * t)
    }
}

fn bits(board: &Board, net: u32) -> Vec<Bit> {
    let g = &board.geometry;
    let mut out = Vec::new();
    for t in g.tracks.iter().filter(|t| t.net == Some(net) && !t.text) {
        if let LayerRef::Copper(layer) = t.layer {
            out.push(Bit {
                layer,
                w: t.width.mil(),
                a: [t.start.x.mil(), t.start.y.mil()],
                b: [t.end.x.mil(), t.end.y.mil()],
            });
        }
    }
    for r in g.arcs.iter().filter(|r| r.net == Some(net)) {
        let LayerRef::Copper(layer) = r.layer else {
            continue;
        };
        let turn = (r.end_deg - r.start_deg).rem_euclid(360.0);
        let turn = if turn < 1e-9 { 360.0 } else { turn };
        let n = (turn / 10.0).ceil().max(1.0) as usize;
        let at = |i: usize| {
            let (s, c) = (r.start_deg + turn * i as f64 / n as f64)
                .to_radians()
                .sin_cos();
            let k = r.radius.mil();
            [r.center.x.mil() + k * c, r.center.y.mil() + k * s]
        };
        out.extend((0..n).map(|i| Bit {
            layer,
            w: r.width.mil(),
            a: at(i),
            b: at(i + 1),
        }));
    }
    out
}

/// The parts of `bits` with no plane next to them, away from the net's own
/// vias and pads, and whether every layer it is on has a plane near. None
/// when none has.
fn gaps(board: &Board, net: u32, bits: &[Bit]) -> Option<(Vec<[P; 2]>, bool)> {
    let g = &board.geometry;
    let mut planes: Vec<(u8, Option<Planes>)> = Vec::new();
    for b in bits {
        if !planes.iter().any(|p| p.0 == b.layer) {
            planes.push((b.layer, Planes::near(board, b.layer, Some(net))));
        }
    }
    if planes.iter().all(|p| p.1.is_none()) {
        return None;
    }
    // Where its own vias and pins pass through, planes always have a hole.
    let mut own: Vec<(P, f64)> = (g.vias.iter().filter(|v| v.net == Some(net)))
        .map(|v| ([v.at.x.mil(), v.at.y.mil()], v.diameter.mil() / 2.0 + 15.0))
        .collect();
    own.extend(
        (g.pads.iter())
            .filter(|p| p.net == Some(net) && p.hole.0 > 0)
            .map(|p| {
                let r = p.size_x.mil().max(p.size_y.mil()) / 2.0 + 15.0;
                ([p.at.x.mil(), p.at.y.mil()], r)
            }),
    );
    let whole: f64 = bits.iter().map(Bit::len).sum();
    let step = (whole / 4000.0).max(5.0);
    let mut out = Vec::new();
    for b in bits {
        let Some((_, Some(p))) = planes.iter().find(|p| p.0 == b.layer) else {
            continue;
        };
        let n = (b.len() / step).ceil().max(1.0) as usize;
        let mut from: Option<usize> = None;
        for i in 0..=n {
            let q = b.at(i as f64 / n as f64);
            let near = |v: &(P, f64)| (v.0[0] - q[0]).hypot(v.0[1] - q[1]) < v.1;
            let bare = !p.cover(q) && !own.iter().any(near);
            if bare && from.is_none() {
                from = Some(i);
            }
            let end = if bare { i } else { i.saturating_sub(1) };
            if let Some(s) = from.filter(|_| !bare || i == n) {
                out.push([b.at(s as f64 / n as f64), b.at(end as f64 / n as f64)]);
                from = None;
            }
        }
    }
    Some((join(out), planes.iter().all(|p| p.1.is_some())))
}

fn far(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Drops the gaps that are too short, even with those they run on into.
fn join(all: Vec<[P; 2]>) -> Vec<[P; 2]> {
    let mut group: Vec<usize> = (0..all.len()).collect();
    for i in 0..all.len() {
        for j in 0..i {
            let meet = (all[i].iter()).any(|a| all[j].iter().any(|b| far(*a, *b) < 1.0));
            if meet && group[i] != group[j] {
                let (x, y) = (group[i], group[j]);
                group.iter_mut().filter(|g| **g == x).for_each(|g| *g = y);
            }
        }
    }
    let long = |k: usize| -> f64 {
        (all.iter().zip(&group).filter(|x| *x.1 == k))
            .map(|x| far(x.0[0], x.0[1]))
            .sum()
    };
    let keep: Vec<bool> = group.iter().map(|&k| long(k) >= GAP).collect();
    let mut keep = keep.into_iter();
    let mut all = all;
    all.retain(|_| keep.next().unwrap_or(false));
    all
}

/// The card of a net, made again only when `key` (net, board, units) has
/// changed.
pub type Kept = Option<((u32, u64, bool), Card)>;

pub fn keep<'a>(kept: &'a mut Kept, key: (u32, u64, bool), b: &Board, st: &Stackup) -> &'a Card {
    if kept.as_ref().is_none_or(|c| c.0 != key) {
        *kept = None;
    }
    &kept
        .get_or_insert_with(|| (key, card(b, st, key.0, key.2)))
        .1
}

/// The card, and nothing but the card, in the bottom left corner.
pub fn show(ui: &egui::Ui, area: egui::Rect, marks: Vec<egui::Shape>, lines: &[(String, Color32)]) {
    let mut marks = marks;
    let corner = area.left_bottom() + egui::vec2(-10.0, 10.0);
    crate::modes::lens_card(ui, &mut marks, area, corner, lines);
    // Over the board and under every window.
    let top = egui::LayerId::new(egui::Order::PanelResizeLine, egui::Id::new("net_card"));
    ui.ctx()
        .layer_painter(top)
        .with_clip_rect(area)
        .extend(marks);
}

/// The last line of a card with gaps, meant for the 2D view.
pub const GO: &str = "G goes to the next such place";

pub fn card(board: &Board, stack: &Stackup, net: u32, mm: bool) -> Card {
    let len = |v: f64| {
        if mm {
            format!("{:.2} mm", v * 0.0254)
        } else {
            format!("{v:.0} mil")
        }
    };
    let wide = |v: f64| {
        if mm {
            format!("{:.3}", v * 0.0254)
        } else {
            format!("{v:.1}")
        }
    };
    let unit = if mm { "mm" } else { "mil" };
    let geo = layer_geometry(stack);
    let bits = bits(board, net);
    let n = board.nets.get(net as usize);
    let count = |k: usize, one: &str| format!("{k} {one}{}", if k == 1 { "" } else { "s" });
    let (pads, vias) = n.map_or((0, 0), |n| (n.pads, n.vias));
    let mut lines = vec![
        (
            n.map_or("No net".to_string(), |n| n.name.clone()),
            Color32::WHITE,
        ),
        (
            format!("{}, {}", count(pads, "pad"), count(vias, "via")),
            QUIET,
        ),
    ];
    if let Some(n) = n.filter(|n| n.pieces > 1) {
        lines.push((format!("Not finished: in {} pieces", n.pieces), WARN));
    }

    // Layer by layer, from the top.
    let mut layers: Vec<u8> = bits.iter().map(|b| b.layer).collect();
    layers.sort_unstable();
    layers.dedup();
    for &l in &layers {
        let on = || bits.iter().filter(move |b| b.layer == l);
        let (lo, hi) = on().fold((f64::MAX, 0.0f64), |(a, z), b| (a.min(b.w), z.max(b.w)));
        let w = if hi - lo < 0.05 {
            wide(lo)
        } else {
            format!("{} to {}", wide(lo), wide(hi))
        };
        let name = (geo.iter().find(|g| g.copper == l)).map_or("?", |g| &g.name);
        let total: f64 = on().map(Bit::len).sum();
        lines.push((format!("{name}: {}, {w} {unit} wide", len(total)), QUIET));
    }

    // Impedance over its length, and what it adds up to.
    let (mut lo, mut hi) = (f64::MAX, 0.0f64);
    let (mut ps, mut ohm) = (0.0, 0.0);
    for b in &bits {
        let Some(g) = geo.iter().find(|g| g.copper == b.layer) else {
            continue;
        };
        ps += g.delay_ps_per_in(b.w) * b.len() / 1000.0;
        if g.t > 0.0 && b.w > 0.0 {
            ohm += RHO * b.len() / (b.w * g.t);
        }
        let z = g.z0(b.w);
        if z.is_finite() && z > 1.0 && b.len() > 10.0 {
            (lo, hi) = (lo.min(z), hi.max(z));
        }
    }
    if hi > 0.0 {
        let line = if hi - lo < 1.0 {
            (format!("About {lo:.0} ohm all along"), QUIET)
        } else {
            let c = if hi > 1.1 * lo { WARN } else { QUIET };
            (format!("About {lo:.0} to {hi:.0} ohm"), c)
        };
        lines.push(line);
    }
    // From one end to the other only when there are two.
    if pads == 2 && ps > 0.0 && n.is_some_and(|n| n.pieces <= 1) {
        lines.push((
            format!("End to end about {ps:.0} ps, {:.0} mohm", ohm * 1000.0),
            QUIET,
        ));
    }

    let gaps = gaps(board, net, &bits);
    match &gaps {
        Some((g, false)) if g.is_empty() => {}
        Some((g, true)) if g.is_empty() => {
            lines.push(("A plane next to it all along".into(), GOOD));
        }
        Some((g, _)) => {
            let l: f64 = g.iter().map(|g| far(g[0], g[1])).sum();
            lines.push((format!("{} with no plane next to it", len(l)), BAD));
        }
        None => {}
    }
    let gaps = gaps.map(|g| g.0).unwrap_or_default();
    // Pieces close together are seen in one look.
    let mut stops: Vec<P> = Vec::new();
    for g in &gaps {
        let mid = [0, 1].map(|k| (g[0][k] + g[1][k]) / 2.0);
        if stops.iter().all(|s| far(*s, mid) > 100.0) {
            stops.push(mid);
        }
    }
    if !stops.is_empty() {
        lines.push((GO.into(), QUIET));
    }
    Card {
        lines,
        gaps,
        stops,
        next: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_core::{Length, Point, Polygon, Track};

    fn ring(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
        [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
            .map(|(x, y)| Point::mil(x, y))
            .to_vec()
    }

    #[test]
    fn a_run_across_a_slot_is_told_and_a_via_hole_is_not() {
        let mut b = Board::default();
        b.nets.resize_with(2, Default::default);
        b.geometry.outline = ring(0.0, 0.0, 1000.0, 1000.0);
        b.geometry.polygons.push(Polygon {
            layer: LayerRef::Copper(1),
            net: Some(1),
            outline: ring(0.0, 0.0, 1000.0, 1000.0),
            // A slot, and the clear ring of a via.
            holes: vec![
                ring(400.0, 100.0, 460.0, 900.0),
                ring(700.0, 492.0, 715.0, 508.0),
            ],
            component: None,
            pour: None,
            teardrop: false,
        });
        // In two pieces that meet inside the slot.
        for (x0, x1) in [(100.0, 430.0), (430.0, 900.0)] {
            b.geometry.tracks.push(Track {
                layer: LayerRef::Copper(0),
                net: Some(0),
                start: Point::mil(x0, 500.0),
                end: Point::mil(x1, 500.0),
                width: Length::from_mil(8.0),
                component: None,
                text: false,
            });
        }
        let mut c = card(&b, &b.stackup, 0, false);
        assert_eq!(c.go().map(|g| (g.1, g.2)), Some((1, 1)));
        assert_eq!(c.go().map(|g| (g.1, g.2)), Some((1, 1)));
        let l: f64 = c.gaps.iter().map(|g| far(g[0], g[1])).sum();
        assert!((l - 60.0).abs() < 11.0, "{l}");
        assert!(c
            .gaps
            .iter()
            .flatten()
            .all(|p| p[0] > 395.0 && p[0] < 465.0));
        // Nothing is said of planes where there are none.
        b.geometry.polygons.clear();
        let c = card(&b, &b.stackup, 0, false);
        assert!(c.gaps.is_empty() && !c.lines.iter().any(|l| l.0.contains("plane")));
    }
}
