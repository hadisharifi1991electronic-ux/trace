use crate::records::{f64_at, i32_at, split_binary, split_pcb, u16_at, Props};
use crate::{Container, Error, Result};
use std::collections::BTreeMap;
use std::path::Path;
use trace_core::flex::{Bend, Zone};
use trace_core::note::{Note, What};
use trace_core::*;

/// Altium stores coordinates in units of 1/10,000 mil.
fn internal(v: i32) -> f64 {
    v as f64 / 10_000.0
}

/// Maps Altium layer ids (1 top copper ... 32 bottom copper, 33+ other
/// layers) onto Trace layers, numbering copper from the top as stacked.
pub(crate) struct LayerMap {
    /// Altium ids 1..=32 (signal) and 39..=54 (internal planes).
    copper: [Option<u8>; 55],
}

impl LayerMap {
    pub(crate) fn new(stackup: &Stackup) -> Self {
        let mut copper = [None; 55];
        let ids: Vec<u8> = stackup
            .copper_layers()
            .filter_map(|l| l.altium_id)
            .collect();
        for (i, id) in ids.iter().enumerate() {
            if let Some(slot) = copper.get_mut(*id as usize) {
                *slot = Some(i as u8);
            }
        }
        LayerMap { copper }
    }

    /// Altium layer byte of copper layer `i` (counted from the top).
    pub(crate) fn id_of(&self, i: u8) -> Option<u8> {
        (1..=32u8)
            .chain(39..=54)
            .find(|&id| self.copper[id as usize] == Some(i))
    }

    pub(crate) fn get(&self, id: u8) -> LayerRef {
        match id {
            1..=32 => self.copper[id as usize]
                .map(LayerRef::Copper)
                .unwrap_or(LayerRef::Other(id)),
            33 => LayerRef::TopSilk,
            34 => LayerRef::BottomSilk,
            56 => LayerRef::Keepout,
            57..=72 => LayerRef::Mechanical(id - 56),
            74 => LayerRef::AllCopper,
            _ => LayerRef::Other(id),
        }
    }
}

/// Whether an area on `l` is one of `Geometry::polygons`: copper and
/// keepouts are, other layers' areas are kept apart.
pub(crate) fn in_polygons(l: &LayerRef) -> bool {
    matches!(l, LayerRef::Copper(_)) || l.keepout().is_some()
}

/// The layer of a track, arc, fill or region, from its layer byte and the
/// flag after it that makes it a keepout; the byte at `at` says what the
/// keepout bars (31 or absent for everything). `None` for one that bars
/// nothing.
fn layer_at(b: &[u8], at: usize, layers: &LayerMap) -> Option<LayerRef> {
    let layer = layers.get(*b.first()?);
    if b.get(2) != Some(&2) {
        return Some(layer);
    }
    keepout(layer, b.get(at).map_or(KEEP_ALL, |&k| k as i64))
}

/// A keepout that bars everything.
const KEEP_ALL: i64 = trace_core::geometry::bars::ALL as i64;

/// The layer of a keepout drawn on `layer` that bars `what`.
pub(crate) fn keepout(layer: LayerRef, what: i64) -> Option<LayerRef> {
    let what = (what & KEEP_ALL) as u8;
    let on = match layer {
        LayerRef::Copper(l) => Some(l),
        LayerRef::AllCopper | LayerRef::Keepout => None,
        other => return Some(other),
    };
    (what != 0).then(|| LayerRef::keep(on, what))
}

fn net(b: &[u8]) -> Option<u32> {
    u16_at(b, 3).filter(|&n| n != u16::MAX).map(u32::from)
}

fn point(b: &[u8], at: usize) -> Option<Point> {
    Some(Point {
        x: Length::from_mil(internal(i32_at(b, at)?)),
        y: Length::from_mil(internal(i32_at(b, at + 4)?)),
    })
}

fn len_at(b: &[u8], at: usize) -> Option<Length> {
    Some(Length::from_mil(internal(i32_at(b, at)?)))
}

/// Layers whose text is drawn as strokes: copper, silkscreen, paste,
/// solder mask and mechanical.
pub(crate) fn text_layer(l: &LayerRef) -> bool {
    matches!(
        l,
        LayerRef::Copper(_)
            | LayerRef::TopSilk
            | LayerRef::BottomSilk
            | LayerRef::Mechanical(_)
            | LayerRef::Other(35..=38)
    )
}

/// A text primitive as Altium keeps it.
pub(crate) struct AltText {
    pub layer: LayerRef,
    pub component: Option<u32>,
    pub at: Point,
    pub height: Length,
    pub width: Length,
    pub rotation_deg: f64,
    pub mirror: bool,
    pub text: String,
    pub truetype: bool,
    pub bold: bool,
    pub designator: bool,
    pub comment: bool,
    /// Bounding box (corners), when the file gives it.
    pub bbox: Option<(Point, Point)>,
}

/// Whether each part shows its designator and its comment.
pub(crate) struct Shown {
    pub name: Vec<bool>,
    pub comment: Vec<bool>,
}

/// The text drawn in the stroke font as tracks, with what they write when
/// no part owns them, or nothing when it is a
/// hidden designator or comment, or a special string that cannot be
/// filled in.
pub(crate) fn text_tracks(t: &AltText, board: &Board, shown: &Shown) -> (Vec<Track>, Option<Note>) {
    if !text_layer(&t.layer) || t.height.0 <= 0 {
        return (Vec::new(), None);
    }
    let part = t.component.map(|c| c as usize);
    let on = |v: &Vec<bool>| part.and_then(|c| v.get(c)).copied().unwrap_or(true);
    if t.designator && !on(&shown.name) || t.comment && !on(&shown.comment) {
        return (Vec::new(), None);
    }
    let mut text = t.text.replace("\r\n", "\n");
    if let Some(c) = part.and_then(|c| board.components.get(c)) {
        if text.eq_ignore_ascii_case(".Designator") {
            text = c.designator.clone();
        } else if let Some(v) = text.strip_prefix('.').and_then(|k| c.param(&[k])) {
            // Special strings such as `.Comment` or `.Text1`: the part's
            // parameter of that name.
            text = v.to_string();
        }
    }
    if text.starts_with('.') || text.trim().is_empty() {
        return (Vec::new(), None);
    }
    let single = text.lines().count() == 1;
    let (height, width, at) = if t.truetype {
        // TrueType: the height is the font size; draw caps at about 70 %
        // of it, with a stroke to match the weight.
        let w = Length((t.height.0 as f64 * if t.bold { 0.13 } else { 0.09 }) as i64);
        let h = Length((t.height.0 as f64 * 0.7) as i64);
        let (s, c) = t.rotation_deg.to_radians().sin_cos();
        let up = t.height.0 as f64 * 0.1;
        let ox = if t.mirror { -1.0 } else { 1.0 } * w.0 as f64 / 2.0;
        (
            h,
            w,
            Point {
                x: Length(t.at.x.0 + (ox * c - up * s) as i64),
                y: Length(t.at.y.0 + (ox * s + up * c) as i64),
            },
        )
    } else {
        (t.height, t.width, t.at)
    };
    // The room the text takes in Altium, from its box (in the text's own
    // frame, before turning), so text lands the same length.
    let length = t.bbox.filter(|_| single).and_then(|(a, b)| {
        let span = (b.x.0 - a.x.0).abs();
        let pad = if t.truetype { width.0 } else { 2 * width.0 };
        (span - pad > 0).then(|| Length(span - pad))
    });
    let note = Note {
        what: What::Text {
            text,
            at,
            rotation_deg: t.rotation_deg,
            length,
        },
        layer: t.layer.clone(),
        height,
        width,
        mirror: t.mirror,
    };
    let mut out = note.strokes();
    if t.component.is_some() {
        out.iter_mut().for_each(|s| s.component = t.component);
        return (out, None);
    }
    (out, Some(note))
}

/// Fills: rectangles turned about their centre.
pub(crate) fn fill_outline(a: Point, b: Point, rotation_deg: f64) -> Vec<Point> {
    let (cx, cy) = ((a.x.0 + b.x.0) as f64 / 2.0, (a.y.0 + b.y.0) as f64 / 2.0);
    let (hw, hh) = (
        (b.x.0 - a.x.0).abs() as f64 / 2.0,
        (b.y.0 - a.y.0).abs() as f64 / 2.0,
    );
    let (s, c) = rotation_deg.to_radians().sin_cos();
    [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)]
        .iter()
        .map(|&(x, y)| Point {
            x: Length((cx + x * c - y * s).round() as i64),
            y: Length((cy + x * s + y * c).round() as i64),
        })
        .collect()
}

/// The board-wide expansion rule of `kind` (`SolderMaskExpansion` or
/// `PasteMaskExpansion`), or Altium's default.
pub(crate) fn rule_expansion(board: &Board, kind: &str) -> Length {
    board
        .rules
        .iter()
        .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case(kind))
        .filter(|r| {
            r.scope
                .first()
                .is_none_or(|s| s.eq_ignore_ascii_case("All"))
        })
        .min_by_key(|r| r.priority)
        .and_then(|r| r.params.get("EXPANSION"))
        .and_then(|v| Length::parse(v))
        .unwrap_or(if kind.starts_with("Solder") {
            Length::from_mil(4.0)
        } else {
            Length(0)
        })
}

/// The mask and paste openings a copper area on an outer layer makes when
/// it asks for them (Altium regions and fills with an expansion mode other
/// than None), as areas on the mask and paste layers.
pub(crate) fn openings(
    copper: &Polygon,
    ncopper: u8,
    mask: Option<Length>,
    paste: Option<Length>,
) -> Vec<Polygon> {
    let top = match copper.layer {
        LayerRef::Copper(0) => true,
        LayerRef::Copper(l) if l + 1 == ncopper => false,
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    for (e, id) in [
        (mask, if top { 37 } else { 38 }),
        (paste, if top { 35 } else { 36 }),
    ] {
        let Some(e) = e.filter(|e| !no_paste(*e)) else {
            continue;
        };
        for (outline, holes) in trace_core::geometry::offset_area(&copper.outline, &copper.holes, e)
        {
            out.push(Polygon {
                teardrop: false,
                layer: LayerRef::Other(id),
                net: None,
                outline,
                holes,
                pour: None,
                component: copper.component,
            });
        }
    }
    out
}

/// Mode bytes Altium uses for mask and paste expansion.
const MODE_MANUAL: u8 = 2;

/// Paste expansions this negative mean "no paste" (Altium stores -1 m).
pub(crate) fn no_paste(e: Length) -> bool {
    e.0 <= -Length::from_mil(1000.0).0
}

// Track, arc, via and pad records all start with: layer u8, two flag bytes,
// net index u16 and 8 bytes of links, with geometry from offset 13.

pub(crate) fn parse_track(b: &[u8], layers: &LayerMap) -> Option<Track> {
    Some(Track {
        component: u16_at(b, 7).filter(|&c| c != u16::MAX).map(u32::from),
        layer: layer_at(b, 45, layers)?,
        net: net(b),
        start: point(b, 13)?,
        end: point(b, 21)?,
        width: len_at(b, 29)?,
        text: false,
    })
}

pub(crate) fn parse_arc(b: &[u8], layers: &LayerMap) -> Option<Arc> {
    let (start_deg, end_deg) = (f64_at(b, 25)?, f64_at(b, 33)?);
    if !start_deg.is_finite() || !end_deg.is_finite() {
        return None;
    }
    Some(Arc {
        component: u16_at(b, 7).filter(|&c| c != u16::MAX).map(u32::from),
        layer: layer_at(b, 56, layers)?,
        net: net(b),
        center: point(b, 13)?,
        radius: len_at(b, 21)?,
        start_deg,
        end_deg,
        width: len_at(b, 41)?,
    })
}

pub(crate) fn parse_via(b: &[u8], layers: &LayerMap) -> Option<Via> {
    let copper = |id: u8| match layers.get(id) {
        LayerRef::Copper(i) => Some(i),
        _ => None,
    };
    let (from, to) = (copper(*b.get(29)?)?, copper(*b.get(30)?)?);
    let hole = len_at(b, 25)?;
    // Full-stack vias carry a diameter for each layer: slot 0 is the top,
    // 1 to 30 the mid layers and 31 the bottom.
    let mut rings = Vec::new();
    if b.get(74) == Some(&2) && b.len() >= 75 + 32 * 4 {
        for l in from.min(to)..=from.max(to) {
            let Some(id) = layers.id_of(l) else { continue };
            if let Some(d) = len_at(b, 75 + 4 * (id as usize - 1)) {
                rings.push((l, d));
            }
        }
    }
    // "Remove unused pads": one flag per layer id from byte 209 (top first).
    let removed: Vec<u8> = match b.get(209..241) {
        Some(flags) => (1..=32u8)
            .filter(|id| flags[*id as usize - 1] == 1)
            .collect(),
        None => Vec::new(),
    };
    let diameter = len_at(b, 21)?;
    let rings = with_removed_pads(rings, &removed, layers, (from, to), diameter, hole);
    let flags = b.get(1).copied().unwrap_or(0);
    Some(Via {
        net: net(b),
        from_layer: from,
        to_layer: to,
        at: point(b, 13)?,
        diameter,
        hole,
        rings,
        fab: Fab {
            tent_top: flags & 0x20 != 0,
            tent_bottom: flags & 0x40 != 0,
            // Mask expansion of its own: manual flag at 66, value at 54.
            mask: b
                .get(66)
                .filter(|&&m| m & 0x02 != 0)
                .and_then(|_| len_at(b, 54)),
            ..Default::default()
        },
    })
}

/// Marks the layers whose via pad Altium removed (unused inner pads) with a
/// ring the size of the hole, which means no pad there.
pub(crate) fn with_removed_pads(
    rings: Vec<(u8, Length)>,
    removed: &[u8],
    layers: &LayerMap,
    (from, to): (u8, u8),
    diameter: Length,
    hole: Length,
) -> Vec<(u8, Length)> {
    let gone: Vec<u8> = removed
        .iter()
        .filter_map(|&id| match layers.get(id) {
            LayerRef::Copper(l) => Some(l),
            _ => None,
        })
        .collect();
    if gone.is_empty() {
        return rings;
    }
    (from.min(to)..=from.max(to))
        .map(|l| {
            let d = if gone.contains(&l) {
                hole
            } else {
                rings.iter().find(|r| r.0 == l).map_or(diameter, |r| r.1)
            };
            (l, d)
        })
        .collect()
}

/// Copper regions: an 18-byte header, a property block, then the outline
/// and each hole as a vertex count and (x, y) pairs of doubles.
/// Fills: layer, net at 3, part at 7, corners at 13 and 21, turn at 29.
pub(crate) fn parse_fill(b: &[u8], layers: &LayerMap) -> Option<Polygon> {
    let (Some(a), Some(e)) = (point(b, 13), point(b, 21)) else {
        return None;
    };
    let layer = layer_at(b, 46, layers)?;
    if layer == LayerRef::AllCopper {
        return None;
    }
    let rot = f64_at(b, 29).filter(|r| r.is_finite()).unwrap_or(0.0);
    Some(Polygon {
        teardrop: false,
        layer,
        net: net(b),
        outline: fill_outline(a, e, rot),
        holes: Vec::new(),
        pour: None,
        component: u16_at(b, 7).filter(|&i| i != u16::MAX).map(u32::from),
    })
}

pub(crate) fn parse_region(b: &[u8], layers: &LayerMap) -> Option<Polygon> {
    parse_any_region(b, layers)
        .filter(|(_, cutout)| !cutout)
        .map(|(p, _)| p)
}

/// A region record's outline and its holes, from byte `i`.
fn region_rings(b: &[u8], mut i: usize, holes: usize) -> Option<Vec<Vec<Point>>> {
    let mut ring = || -> Option<Vec<Point>> {
        let n = i32_at(b, i)? as usize;
        i += 4;
        let mut pts = Vec::with_capacity(n.min(100_000));
        for _ in 0..n {
            let (x, y) = (f64_at(b, i)?, f64_at(b, i + 8)?);
            i += 16;
            pts.push(Point {
                x: Length::from_mil(x / 10_000.0),
                y: Length::from_mil(y / 10_000.0),
            });
        }
        Some(pts)
    };
    (0..=holes).map(|_| ring()).collect()
}

/// The board's regions whose layer stack lacks some of the layers or is
/// flex, as zones, and the bends on them. `regions` is the BoardRegions
/// stream; `p` the board's record, which lists the stacks: 1 for a layer
/// that is not in one.
fn parse_board_regions(p: &Props, regions: &[u8]) -> (Vec<Zone>, Vec<Bend>) {
    let (mut zones, mut bends) = (Vec::new(), Vec::new());
    for r in split_binary(regions, 1) {
        let mut read = || -> Option<()> {
            let b = r[0];
            let plen = i32_at(b, 18)? as usize;
            let t = Props::parse(&String::from_utf8_lossy(b.get(22..22 + plen)?));
            let outline = region_rings(b, 22 + plen, 0)?.pop()?;
            let id = t.get("LAYERSTACKID")?;
            let k = (0..)
                .map_while(|k| Some((k, p.get(&format!("V9_SUBSTACK{k}_ID"))?)))
                .find(|(_, s)| s.eq_ignore_ascii_case(id))?
                .0;
            let flex = p.bool(&format!("V9_SUBSTACK{k}_ISFLEX"));
            let mut layers = Vec::new();
            let mut whole = true;
            for i in 0.. {
                let Some(name) = p.get(&format!("V9_STACK_LAYER{i}_NAME")) else {
                    break;
                };
                if p.get(&format!("V9_STACK_LAYER{i}_{id}CONTEXT")) == Some("1") {
                    whole = false;
                } else {
                    layers.push(name.to_string());
                }
            }
            if outline.len() < 3 || (whole && !flex) {
                return None;
            }
            // Bending lines run from the region's lower left corner: angle,
            // radius, order, then the two ends.
            let low = |f: fn(&Point) -> f64| outline.iter().map(f).fold(f64::MAX, f64::min);
            let (x0, y0) = (low(|q| q.x.mil()), low(|q| q.y.mil()));
            for i in 0..t.int("BENDINGLINECOUNT").unwrap_or(0) {
                let Some(v) = t.get(&format!("BENDINGLINE{i}")) else {
                    break;
                };
                let v: Vec<f64> = v.split(';').map_while(|x| x.trim().parse().ok()).collect();
                let [angle, radius, _, ax, ay, bx, by] = v[..] else {
                    continue;
                };
                let mil = |v: f64| v / 10_000.0;
                let (ax, ay) = (x0 + mil(ax), y0 + mil(ay));
                let (bx, by) = (x0 + mil(bx), y0 + mil(by));
                let len = (bx - ax).hypot(by - ay);
                let half = mil(radius) * angle.to_radians().abs() / 2.0;
                if len < 1e-6 || half <= 0.0 {
                    continue;
                }
                let (nx, ny) = (-(by - ay) / len * half, (bx - ax) / len * half);
                bends.push(Bend {
                    name: format!("Bend {}", bends.len() + 1),
                    area: vec![
                        Point::mil(ax - nx, ay - ny),
                        Point::mil(bx - nx, by - ny),
                        Point::mil(bx + nx, by + ny),
                        Point::mil(ax + nx, ay + ny),
                    ],
                    radius: Length::from_mil(mil(radius)),
                    angle_deg: angle,
                    dynamic: false,
                    axis_deg: Some((by - ay).atan2(bx - ax).to_degrees()),
                });
            }
            zones.push(Zone {
                name: t.str("NAME"),
                flex,
                outline,
                layers,
                stiffener: false,
            });
            Some(())
        };
        let _ = read();
    }
    (zones, bends)
}

/// A copper region, or a polygon cutout (`true`): an area pours leave empty.
pub(crate) fn parse_any_region(b: &[u8], layers: &LayerMap) -> Option<(Polygon, bool)> {
    let mut layer = layers.get(*b.first()?);
    let holes = u16_at(b, 14)? as usize;
    let plen = i32_at(b, 18)? as usize;
    let props = Props::parse(&String::from_utf8_lossy(b.get(22..22 + plen)?));
    let cutout = props.int("KIND") == Some(1);
    if b.get(2) == Some(&2) && !cutout {
        layer = keepout(layer, props.int("KEEPOUTRESTRICTIONS").unwrap_or(KEEP_ALL))?;
    }
    if props.bool("ISBOARDCUTOUT")
        || !(cutout || props.int("KIND").unwrap_or(0) == 0)
        || (layer == LayerRef::AllCopper && !cutout)
    {
        return None;
    }
    let mut rings = region_rings(b, 22 + plen, holes)?.into_iter();
    let outline = rings.next()?;
    let holes = rings.collect();
    let poly = Polygon {
        teardrop: false,
        layer,
        net: if cutout { None } else { net(b) },
        outline,
        holes,
        pour: u16_at(b, 5)
            .filter(|&i| i != u16::MAX && !cutout)
            .map(u32::from),
        component: u16_at(b, 7).filter(|&i| i != u16::MAX).map(u32::from),
    };
    (poly.outline.len() >= 3).then_some((poly, cutout))
}

/// Texts: layer, part at 7, position at 13, height at 21, stroke font at
/// 25, turn at 27, mirror at 35, stroke width at 36; in newer files the
/// comment and designator flags at 40 and 41, the font kind at 43 (1 is
/// TrueType), bold at 44 and the wide-string index at 115. The second
/// block holds the text itself.
pub(crate) fn parse_text(
    r: &[&[u8]],
    layers: &LayerMap,
    wide: &std::collections::HashMap<u32, String>,
) -> Option<AltText> {
    let b = *r.first()?;
    let layer = layers.get(*b.first()?);
    if !text_layer(&layer) {
        return None;
    }
    let long = b.len() >= 123;
    let mut text = r
        .get(1)
        .and_then(|s| {
            let n = *s.first()? as usize;
            Some(String::from_utf8_lossy(s.get(1..1 + n)?).into_owned())
        })
        .unwrap_or_default();
    if long {
        if let Some(w) = u32_at(b, 115).and_then(|i| wide.get(&i)) {
            text = w.clone();
        }
    }
    Some(AltText {
        layer,
        component: u16_at(b, 7).filter(|&c| c != u16::MAX).map(u32::from),
        at: point(b, 13)?,
        height: len_at(b, 21)?,
        width: len_at(b, 36)?,
        rotation_deg: f64_at(b, 27).filter(|r| r.is_finite()).unwrap_or(0.0),
        mirror: b.get(35).is_some_and(|&m| m != 0),
        text,
        truetype: long && b.get(43) == Some(&1),
        bold: long && b.get(44).is_some_and(|&v| v != 0),
        comment: long && b.get(40).is_some_and(|&v| v != 0),
        designator: long && b.get(41).is_some_and(|&v| v != 0),
        bbox: None,
    })
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Pads have six blocks: name, two unused, a layer-stack string, the main
/// geometry and extended shape data.
pub(crate) fn parse_pad(blocks: &[&[u8]], layers: &LayerMap) -> Option<Pad> {
    let name = blocks
        .first()
        .and_then(|n| n.get(1..))
        .map(|s| s.iter().map(|&c| c as char).collect())
        .unwrap_or_default();
    let b = *blocks.get(4)?;
    let shape = match b.get(49)? {
        2 => PadShape::Rect,
        3 => PadShape::Octagon,
        _ => PadShape::Round,
    };
    let layer = layers.get(*b.first()?);
    let hole = len_at(b, 45)?;
    let shape_of = |v: u8| match v {
        2 => PadShape::Rect,
        3 => PadShape::Octagon,
        _ => PadShape::Round,
    };
    // Full-stack pads: top, mid layer 1 and bottom in the main block, mid
    // layers 2 to 30 in the sixth block. A land no bigger than the hole is
    // no land at all.
    let mut stack = Vec::new();
    if layer == LayerRef::AllCopper && b.get(62) == Some(&2) {
        let rot = f64_at(b, 52).filter(|r| r.is_finite()).unwrap_or(0.0);
        let extra = blocks.get(5).copied().unwrap_or(&[]);
        for i in 0..32u8 {
            let Some(id) = layers.id_of(i) else { continue };
            let (sx, sy, sh) = match id {
                1 => (len_at(b, 21), len_at(b, 25), b.get(49).copied()),
                2 => (len_at(b, 29), len_at(b, 33), b.get(50).copied()),
                32 => (len_at(b, 37), len_at(b, 41), b.get(51).copied()),
                m if extra.len() >= 596 => {
                    let k = m as usize - 3;
                    (
                        len_at(extra, 4 * k),
                        len_at(extra, 116 + 4 * k),
                        extra.get(232 + k).copied(),
                    )
                }
                _ => (len_at(b, 29), len_at(b, 33), b.get(50).copied()),
            };
            let (Some(sx), Some(sy)) = (sx, sy) else {
                continue;
            };
            if sx.0.min(sy.0) <= hole.0 + 100 {
                continue;
            }
            stack.push(Land {
                layer: i,
                shape: shape_of(sh.unwrap_or(1)),
                size_x: sx,
                size_y: sy,
                rotation_deg: rot,
                outline: Vec::new(),
            });
        }
    }
    let at = point(b, 13)?;
    let (size_x, size_y) = (len_at(b, 21)?, len_at(b, 25)?);
    let rotation_deg = f64_at(b, 52).filter(|r| r.is_finite()).unwrap_or(0.0);
    // "Remove unused pads": one flag per layer id from byte 596 of the
    // extended block (top first), as vias keep them from 209. A removed
    // land leaves only the hole on that layer.
    if layer == LayerRef::AllCopper {
        let extra = blocks.get(5).copied().unwrap_or(&[]);
        let copper: Vec<(u8, u8)> = (0..32u8)
            .filter_map(|i| layers.id_of(i).map(|id| (i, id)))
            .collect();
        let gone: Vec<u8> = copper
            .iter()
            .filter(|(_, id)| extra.get(596 + *id as usize - 1) == Some(&1))
            .map(|(i, _)| *i)
            .collect();
        if extra.len() >= 628 && !gone.is_empty() {
            if stack.is_empty() {
                stack = copper
                    .iter()
                    .map(|&(i, _)| Land {
                        layer: i,
                        shape,
                        size_x,
                        size_y,
                        rotation_deg,
                        outline: Vec::new(),
                    })
                    .collect();
            }
            stack.retain(|l| !gone.contains(&l.layer));
        }
    }
    // Rounded rectangles: the extended block's alternate shape 9, with the
    // corner radius as a percentage of half the short side.
    let mut outline = Vec::new();
    let extra = blocks.get(5).copied().unwrap_or(&[]);
    let id = match *b.first()? {
        id @ 1..=32 => id as usize,
        _ => 1,
    };
    if stack.is_empty()
        && shape != PadShape::Octagon
        && extra.len() >= 596
        && extra[532 + id - 1] == 9
    {
        let pct = extra[564 + id - 1].min(100) as f64;
        if pct > 0.0 {
            let r = Length((size_x.0.min(size_y.0) as f64 / 2.0 * pct / 100.0) as i64);
            outline = trace_core::geometry::round_rect(at, size_x, size_y, rotation_deg, r);
        }
    }
    // Mask and paste of its own (modes at 101 and 102, values at 86 and
    // 90), tenting flags, plating at 60, and the hole shape in the
    // extended block: 2 is a slot, its length at 263, its turn at 267.
    let flags = b.get(1).copied().unwrap_or(0);
    let mut fab = Fab {
        tent_top: flags & 0x20 != 0,
        tent_bottom: flags & 0x40 != 0,
        unplated: hole.0 > 0 && b.get(60) == Some(&0),
        ..Default::default()
    };
    if b.get(102) == Some(&MODE_MANUAL) {
        fab.mask = len_at(b, 90);
    }
    if b.get(101) == Some(&MODE_MANUAL) {
        fab.paste = len_at(b, 86);
        fab.no_paste = fab.paste.is_some_and(no_paste);
    }
    if extra.len() >= 275 && extra[262] == 2 {
        if let Some(l) = len_at(extra, 263).filter(|l| l.0 > hole.0) {
            fab.slot = l;
            fab.slot_deg =
                rotation_deg + f64_at(extra, 267).filter(|r| r.is_finite()).unwrap_or(0.0);
        }
    }
    Some(Pad {
        layer,
        net: net(b),
        component: u16_at(b, 7).filter(|&c| c != u16::MAX).map(u32::from),
        name,
        at,
        size_x,
        size_y,
        hole: len_at(b, 45)?,
        shape,
        rotation_deg,
        outline,
        stack,
        fab,
    })
}

/// The board outline is stored as numbered vertices `VX0`, `VY0`, ...;
/// arcs between vertices are flattened to their end points for now.
/// The board shape, its rounded corners and other arcs included.
pub(crate) fn parse_outline(p: &Props) -> Vec<Point> {
    vertices(p)
}

/// An outline given as `VX0`/`VY0`... vertices, `KIND{i}=1` marking an arc
/// (centre `CX`/`CY`, radius `R`, angles `SA`/`EA`), arcs flattened in 5°
/// steps. Polygons and shape-based regions use it.
pub(crate) fn vertices(p: &Props) -> Vec<Point> {
    let mut outline: Vec<Point> = Vec::new();
    {
        for i in 0.. {
            let (Some(x), Some(y)) = (
                p.get(&format!("VX{i}")).and_then(Length::parse),
                p.get(&format!("VY{i}")).and_then(Length::parse),
            ) else {
                break;
            };
            let r = p
                .get(&format!("R{i}"))
                .and_then(Length::parse)
                .unwrap_or_default();
            if p.int(&format!("KIND{i}")) == Some(1) && r.0 > 0 {
                let c = |k: &str| {
                    p.get(&format!("{k}{i}"))
                        .and_then(Length::parse)
                        .unwrap_or_default()
                };
                let (cx, cy, r) = (c("CX").0 as f64, c("CY").0 as f64, r.0 as f64);
                let (mut a0, mut a1) = (
                    p.float(&format!("SA{i}")).unwrap_or(0.0),
                    p.float(&format!("EA{i}")).unwrap_or(0.0),
                );
                if a1 <= a0 {
                    a1 += 360.0;
                }
                let at = |a: f64| Point {
                    x: Length((cx + r * a.to_radians().cos()).round() as i64),
                    y: Length((cy + r * a.to_radians().sin()).round() as i64),
                };
                // Walk the arc from whichever end the outline is at.
                let from = outline.last().copied().unwrap_or(Point { x, y });
                let d = |q: Point| ((q.x.0 - from.x.0) as f64).hypot((q.y.0 - from.y.0) as f64);
                if d(at(a1)) < d(at(a0)) {
                    std::mem::swap(&mut a0, &mut a1);
                }
                let n = (((a1 - a0).abs() / 5.0).ceil() as usize).max(2);
                for k in 0..=n {
                    outline.push(at(a0 + (a1 - a0) * k as f64 / n as f64));
                }
            } else {
                outline.push(Point { x, y });
            }
        }
        if outline.len() > 1 && outline.first() == outline.last() {
            outline.pop();
        }
    }
    outline
}

/// A polygon pour as drawn (`Polygons6` / ASCII `Polygon`): its outline,
/// with arc vertices flattened, net, layer and fill order. Pours Trace
/// cannot fill again (hatched, shelved, not on copper) get no outline.
pub(crate) fn parse_pour(p: &Props, layers: &LayerMap) -> Pour {
    let layer = layers.get(crate::pcb_ascii::layer_id(&p.str("LAYER")));
    let digits: String = p
        .str("NET")
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let net = digits.parse::<u32>().ok();
    let solid = p
        .get("HATCHSTYLE")
        .is_none_or(|h| h.eq_ignore_ascii_case("Solid"));
    let poured = p
        .get("POLYGONTYPE")
        .is_none_or(|t| t.eq_ignore_ascii_case("Polygon"));
    let outline = if solid && poured && matches!(layer, LayerRef::Copper(_)) {
        vertices(p)
    } else {
        Vec::new()
    };
    Pour {
        layer,
        net,
        outline,
        remove_dead: p
            .get("REMOVEDEAD")
            .is_none_or(|v| v.eq_ignore_ascii_case("TRUE")),
        order: p.int("POURINDEX").unwrap_or(0) as i32,
        // AREATHRESHOLD is in square 1/10000 mil.
        kicad: false,
        min_width: 0.0,
        min_island: if p.bool("REMOVEISLANDSBYAREA") {
            p.get("AREATHRESHOLD")
                .and_then(|v| v.trim().parse::<f64>().ok())
                .map_or(0.0, |a| a / 1e8)
        } else {
            0.0
        },
        connect: None,
        // Kept for the record: Altium saves a hatched pour's copper as
        // tracks, so it is not poured again here.
        hatch: p
            .get("HATCHSTYLE")
            .and_then(trace_core::HatchStyle::from_altium)
            .map(|style| trace_core::Hatch {
                style,
                width: p
                    .get("TRACKWIDTH")
                    .and_then(Length::parse)
                    .map_or(10.0, Length::mil),
                grid: p
                    .get("GRIDSIZE")
                    .and_then(Length::parse)
                    .map_or(30.0, Length::mil),
            }),
        shelved: p.bool("SHELVED"),
    }
}

/// Reads a `.PcbDoc`: stack-up, nets with routed lengths, classes, differential
/// pairs, components and design rules.
/// Also reads boards saved as ASCII (`File > Save As`, "PCB ASCII File").
pub fn read_pcbdoc(path: impl AsRef<Path>) -> Result<Board> {
    let mut b = if crate::pcb_ascii::is_ascii(path.as_ref()) {
        crate::pcb_ascii::read(path.as_ref())?
    } else {
        read_binary(path.as_ref())?
    };
    if b.variants.is_empty() {
        b.variants = project_variants(path.as_ref());
    }
    Ok(b)
}

/// Assembly variants from the project (.PrjPcb) beside the board that
/// lists it.
pub fn project_variants(board: &Path) -> Vec<trace_core::variant::Variant> {
    let Some(name) = board
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
    else {
        return Vec::new();
    };
    let dir = board
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    for e in rd.flatten() {
        let p = e.path();
        if !p
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("prjpcb"))
        {
            continue;
        }
        let Ok(bytes) = std::fs::read(&p) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let lists = text.lines().any(|l| {
            l.trim_end()
                .strip_prefix("DocumentPath=")
                .is_some_and(|d| d.replace('\\', "/").to_ascii_lowercase().ends_with(&name))
        });
        if lists {
            return trace_core::variant::from_prjpcb(&text);
        }
    }
    Vec::new()
}

fn read_binary(path: &Path) -> Result<Board> {
    let mut c = Container::open(path)?;
    let board_data = c
        .stream("/Board6/Data")?
        .ok_or_else(|| Error::MissingStream("Board6/Data".into()))?;

    let mut board = Board::default();
    let board_props = split_pcb(&board_data, 0)
        .into_iter()
        .next()
        .unwrap_or_default();
    board.stackup = parse_stackup(&board_props);
    board.look3d = look3d(&board_props);

    let text = |c: &mut Container<_>, name: &str, prefix| -> Result<Vec<Props>> {
        Ok(c.stream(name)?
            .map(|d| split_pcb(&d, prefix))
            .unwrap_or_default())
    };

    board.nets = text(&mut c, "/Nets6/Data", 0)?
        .iter()
        .map(|p| Net {
            name: p.str("NAME"),
            ..Default::default()
        })
        .collect();

    for p in text(&mut c, "/Classes6/Data", 0)? {
        let members: Vec<String> = (0..)
            .map_while(|i| p.get(&format!("M{i}")).map(str::to_string))
            .collect();
        let class = NetClass {
            name: p.str("NAME"),
            members,
        };
        match p.int("KIND") {
            Some(0) => board.net_classes.push(class),
            Some(1) => board.component_classes.push(class),
            Some(6) => board.diff_pair_classes.push(class),
            _ => {}
        }
    }

    board.diff_pairs = text(&mut c, "/DifferentialPairs6/Data", 0)?
        .iter()
        .map(|p| DiffPair {
            name: p.str("NAME"),
            positive: p.str("POSITIVENETNAME"),
            negative: p.str("NEGATIVENETNAME"),
        })
        .collect();

    board.components = text(&mut c, "/Components6/Data", 0)?
        .iter()
        .map(|p| Component {
            designator: p.str("SOURCEDESIGNATOR"),
            locked: p.str("LOCKED").eq_ignore_ascii_case("TRUE"),
            footprint: p.str("PATTERN"),
            library_ref: p.get("SOURCELIBREFERENCE").map(str::to_string),
            x: p.get("X").and_then(Length::parse).unwrap_or_default(),
            y: p.get("Y").and_then(Length::parse).unwrap_or_default(),
            rotation_deg: p.float("ROTATION").unwrap_or(0.0),
            side: if p.str("LAYER").eq_ignore_ascii_case("BOTTOM") {
                Side::Bottom
            } else {
                Side::Top
            },
            sheet: p.get("SOURCEHIERARCHICALPATH").map(str::to_string),
            params: Default::default(),
        })
        .collect();

    board.rules = text(&mut c, "/Rules6/Data", 2)?
        .iter()
        .map(parse_rule)
        .collect();

    let layers = LayerMap::new(&board.stackup);
    let g = &mut board.geometry;
    if let Some(d) = c.stream("/Tracks6/Data")? {
        g.tracks = split_binary(&d, 1)
            .iter()
            .filter_map(|r| parse_track(r[0], &layers))
            .collect();
    }
    if let Some(d) = c.stream("/Arcs6/Data")? {
        g.arcs = split_binary(&d, 1)
            .iter()
            .filter_map(|r| parse_arc(r[0], &layers))
            .collect();
    }
    if let Some(d) = c.stream("/Vias6/Data")? {
        g.vias = split_binary(&d, 1)
            .iter()
            .filter_map(|r| parse_via(r[0], &layers))
            .collect();
    }
    if let Some(d) = c.stream("/Pads6/Data")? {
        g.pads = split_binary(&d, 6)
            .iter()
            .filter_map(|r| parse_pad(r, &layers))
            .collect();
    }
    if let Some(d) = c.stream("/Regions6/Data")? {
        for (p, cutout) in split_binary(&d, 1)
            .iter()
            .filter_map(|r| parse_any_region(r[0], &layers))
        {
            if cutout {
                if matches!(p.layer, LayerRef::Copper(_) | LayerRef::AllCopper) {
                    g.cutouts.push(p);
                }
            } else if in_polygons(&p.layer) {
                g.polygons.push(p);
            } else {
                g.areas.push(p);
            }
        }
    }
    if let Some(d) = c.stream("/Fills6/Data")? {
        for r in split_binary(&d, 1) {
            let Some(poly) = parse_fill(r[0], &layers) else {
                continue;
            };
            if in_polygons(&poly.layer) {
                g.polygons.push(poly);
            } else {
                g.areas.push(poly);
            }
        }
    }
    read_models(&mut c, g)?;
    g.outline = parse_outline(&board_props);
    if let Some(d) = c.stream("/BoardRegions/Data")? {
        (board.zones, board.bends) = parse_board_regions(&board_props, &d);
    }
    board.stats.tracks = g.tracks.len();
    board.stats.vias = g.vias.len();
    board.stats.pads = g.pads.len();

    // Text, in the stroke font, on the layers that go to manufacture.
    let comps = text(&mut c, "/Components6/Data", 0)?;
    let shown = Shown {
        name: comps
            .iter()
            .map(|p| {
                p.get("NAMEON")
                    .is_none_or(|v| v.eq_ignore_ascii_case("TRUE"))
            })
            .collect(),
        comment: comps.iter().map(|p| p.bool("COMMENTON")).collect(),
    };
    // Wide strings: index u32, byte length u32, UTF-16 text with a
    // closing zero.
    let mut wide: std::collections::HashMap<u32, String> = std::collections::HashMap::new();
    if let Some(d) = c.stream("/WideStrings6/Data")? {
        let mut i = 0;
        while i + 8 <= d.len() {
            let (Some(k), Some(n)) = (u32_at(&d, i), u32_at(&d, i + 4)) else {
                break;
            };
            let Some(bytes) = d.get(i + 8..i + 8 + n as usize) else {
                break;
            };
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&u| u != 0)
                .collect();
            wide.insert(k, String::from_utf16_lossy(&units));
            i += 8 + n as usize;
        }
    }
    // Part parameters: a record naming the part (`ID=Component#N`, no
    // variant) and then its parameters, one record each.
    if let Some(d) = c.stream("/PrimitiveParameters/Data")? {
        let mut owner: Option<usize> = None;
        for p in split_pcb(&d, 0) {
            if let Some(id) = p.get("ID") {
                owner = id
                    .strip_prefix("Component#")
                    .and_then(|n| n.parse().ok())
                    .filter(|_| p.str("VARIANTGUID").is_empty() && p.get("APPURTENANCE").is_none());
                continue;
            }
            let Some(c) = owner.and_then(|i| board.components.get_mut(i)) else {
                continue;
            };
            let name = p.str("NAME");
            if !name.is_empty() {
                c.params.insert(name, p.str("VALUE"));
            }
        }
    }
    for (c, p) in board.components.iter_mut().zip(&comps) {
        if let Some(d) = p.get("SOURCEDESCRIPTION").filter(|d| !d.is_empty()) {
            c.params
                .entry("Description".into())
                .or_insert_with(|| d.to_string());
        }
    }
    if let Some(d) = c.stream("/Texts6/Data")? {
        for r in split_binary(&d, 2) {
            if let Some(t) = parse_text(&r, &layers, &wide) {
                // The part's comment, when its parameters don't give it.
                let part = t.component.filter(|_| t.comment);
                if let Some(c) = part.and_then(|c| board.components.get_mut(c as usize)) {
                    let said = !t.text.trim().is_empty()
                        && !t.text.starts_with('.')
                        && t.text != c.footprint;
                    if said && c.param(&["Comment", "Value"]).is_none() {
                        c.params.insert("Comment".into(), t.text.clone());
                    }
                }
                let (tracks, note) = text_tracks(&t, &board, &shown);
                board.geometry.tracks.extend(tracks);
                board.geometry.notes.extend(note);
            }
        }
    }

    let arcs = c.stream("/Arcs6/Data")?.unwrap_or_default();
    let arcs = split_binary(&arcs, 1);
    let arcs = crate::dims::circles(arcs.iter().map(|b| b[0]));
    board.geometry.dims_read = true;
    for p in text(&mut c, "/Dimensions6/Data", 2)? {
        if let Some(n) = crate::dims::note(&p, &layers, &arcs) {
            board.geometry.tracks.extend(n.strokes());
            board.geometry.notes.push(n);
        }
    }

    let polygons = text(&mut c, "/Polygons6/Data", 0)?;
    board.stats.polygons = polygons.len();
    board.geometry.pours = polygons.iter().map(|p| parse_pour(p, &layers)).collect();
    for p in &polygons {
        let digits: String = p
            .str("NET")
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Some(n) = digits
            .parse::<usize>()
            .ok()
            .and_then(|n| board.nets.get_mut(n))
        {
            n.has_pour = true;
        }
    }
    // Poured copper can carry no net of its own: it takes its polygon's.
    let g = &mut board.geometry;
    for poly in &mut g.polygons {
        if poly.net.is_none() {
            poly.net = poly
                .pour
                .and_then(|i| g.pours.get(i as usize))
                .and_then(|p| p.net);
        }
    }
    // Vias the board's back drilling rule asks to backdrill, before
    // pouring so pours keep clear of them.
    trace_core::backdrill::apply_rules(&mut board);
    plane_pours(&mut board, &board_props);
    // Pours saved without their copper are poured here.
    trace_core::pour::pour_missing(&mut board);
    trace_core::pour::mark_unpoured(&mut board);
    trace_core::connectivity::analyse(&mut board);

    Ok(board)
}

/// The board's 3D colours (`3DCONFIGURATION`): solder mask and silkscreen,
/// as Altium's BGR integers.
fn look3d(props: &Props) -> Option<trace_core::Look3d> {
    let cfg = props.get("3DCONFIGURATION")?;
    let get = |k: &str| -> Option<[u8; 3]> {
        let v: u32 = cfg
            .split('`')
            .find_map(|f| f.strip_prefix(k)?.strip_prefix('='))?
            .trim()
            .parse()
            .ok()?;
        Some([v as u8, (v >> 8) as u8, (v >> 16) as u8])
    };
    Some(trace_core::Look3d {
        mask: get("CFG3D.TOPSOLDERMASKCOLOR")?,
        silk: get("CFG3D.TOPSILKSCREENCOLOR").unwrap_or([250, 250, 250]),
    })
}

/// Embedded 3D models (`Models/N`, zlib-compressed STEP) and where each
/// part's model sits (`ComponentBodies6`).
fn read_models<R: std::io::Read + std::io::Seek>(
    c: &mut Container<R>,
    g: &mut trace_core::Geometry,
) -> Result<()> {
    use std::io::Read;
    let index = c
        .stream("/Models/Data")?
        .map(|d| split_pcb(&d, 0))
        .unwrap_or_default();
    let mut by_id = std::collections::HashMap::new();
    for (i, p) in index.iter().enumerate() {
        let Some(raw) = c.stream(&format!("/Models/{i}"))? else {
            continue;
        };
        let mut step = Vec::new();
        if flate2::read::ZlibDecoder::new(&raw[..])
            .read_to_end(&mut step)
            .is_err()
        {
            step = raw;
        }
        by_id.insert(p.str("ID"), g.models.len() as u32);
        g.models.push(trace_core::Model3d {
            name: p.str("NAME"),
            step: std::sync::Arc::new(step),
        });
    }
    let Some(d) = c.stream("/ComponentBodies6/Data")? else {
        return Ok(());
    };
    for r in split_binary(&d, 1) {
        let b = r[0];
        let Some(len) = i32_at(b, 18) else { continue };
        let Some(text) = b.get(22..22 + len.max(0) as usize) else {
            continue;
        };
        let p = Props::parse(&String::from_utf8_lossy(text));
        let component = u16_at(b, 7).filter(|&c| c != u16::MAX).map(u32::from);
        let len = |k: &str| p.get(k).and_then(Length::parse).unwrap_or_default();
        if p.int("MODEL.MODELTYPE") == Some(0) {
            let Some((_, e)) = parse_extrusion(b) else {
                continue;
            };
            let (x, y) = (len("MODEL.2D.X"), len("MODEL.2D.Y"));
            g.bodies.push(trace_core::Body3d {
                component,
                model: u32::MAX,
                at: Point { x, y },
                rotation_deg: 0.0,
                model_rotation_deg: [0.0; 3],
                standoff: e.lo,
                bottom: p.int("BODYPROJECTION") == Some(1),
                opacity: p.float("BODYOPACITY3D").unwrap_or(1.0) as f32,
                extruded: Some(trace_core::Extrusion {
                    outline: e
                        .outline
                        .iter()
                        .map(|q| [q[0] - x.mil(), q[1] - y.mil()])
                        .collect(),
                    ..e
                }),
            });
            continue;
        }
        if !p.bool("MODEL.EMBED") {
            continue;
        }
        let Some(&model) = by_id.get(&p.str("MODELID")) else {
            continue;
        };
        g.bodies.push(trace_core::Body3d {
            component,
            model,
            at: Point {
                x: len("MODEL.2D.X"),
                y: len("MODEL.2D.Y"),
            },
            rotation_deg: p.float("MODEL.2D.ROTATION").unwrap_or(0.0),
            model_rotation_deg: [
                p.float("MODEL.3D.ROTX").unwrap_or(0.0),
                p.float("MODEL.3D.ROTY").unwrap_or(0.0),
                p.float("MODEL.3D.ROTZ").unwrap_or(0.0),
            ],
            standoff: len("MODEL.3D.DZ"),
            bottom: p.int("BODYPROJECTION") == Some(1),
            opacity: p.float("BODYOPACITY3D").unwrap_or(1.0) as f32,
            extruded: None,
        });
    }
    Ok(())
}

/// An extruded body record (Altium's `ComponentBody`, model type 0): its
/// properties and its body with the outline in absolute mil. `None` for
/// other bodies or a broken record.
pub(crate) fn parse_extrusion(b: &[u8]) -> Option<(Props, trace_core::Extrusion)> {
    let len = i32_at(b, 18)?.max(0) as usize;
    let p = Props::parse(&String::from_utf8_lossy(b.get(22..22 + len)?));
    if p.int("MODEL.MODELTYPE") != Some(0) {
        return None;
    }
    let at = 22 + len;
    let n = u32_at(b, at).unwrap_or(0) as usize;
    let outline: Vec<[f64; 2]> = (0..n.min(4096))
        .map_while(|i| {
            let o = at + 4 + i * 16;
            Some([f64_at(b, o)? / 1e4, f64_at(b, o + 8)? / 1e4])
        })
        .collect();
    let get = |k: &str| p.get(k).and_then(Length::parse).unwrap_or_default();
    let (lo, hi) = (get("STANDOFFHEIGHT"), get("OVERALLHEIGHT"));
    if outline.len() < 3 || hi.0 <= lo.0 {
        return None;
    }
    let c = p.int("BODYCOLOR3D").unwrap_or(0x808080) as u32;
    let e = trace_core::Extrusion {
        outline,
        lo,
        hi,
        color: [c as u8, (c >> 8) as u8, (c >> 16) as u8],
    };
    Some((p, e))
}

/// Altium internal planes are negative: copper everywhere but where the
/// plane clearance cuts round other nets. Each plane layer with a net of
/// its own gets a pour over the whole board, poured on load. Split
/// planes (copper regions on a plane layer, each with its own net) become
/// pours of their outline, filled first, and the lines drawn on a plane
/// layer (split lines) become cutouts as wide as the line.
pub(crate) fn plane_pours(board: &mut Board, props: &Props) {
    let map = LayerMap::new(&board.stackup);
    let plane = |l: &LayerRef| match l {
        LayerRef::Other(id) if (39..=54).contains(id) => map.copper[*id as usize],
        _ => None,
    };
    let g = &mut board.geometry;
    // Split plane regions.
    let mut splits = Vec::new();
    g.areas.retain(|a| match (plane(&a.layer), a.net) {
        (Some(l), Some(net)) if a.outline.len() >= 3 => {
            splits.push((l, net, a.outline.clone()));
            false
        }
        _ => true,
    });
    for (l, net, outline) in splits {
        if let Some(n) = board.nets.get_mut(net as usize) {
            n.has_pour = true;
        }
        g.pours.push(Pour {
            layer: LayerRef::Copper(l),
            net: Some(net),
            outline,
            remove_dead: false,
            order: i32::MIN,
            min_island: 0.0,
            kicad: false,
            min_width: 0.0,
            connect: None,
            hatch: None,
            shelved: false,
        });
    }
    // Split lines.
    let mut cuts = Vec::new();
    g.tracks.retain(|t| match plane(&t.layer) {
        Some(l) => {
            cuts.push((l, vec![t.start, t.end], t.width));
            false
        }
        None => true,
    });
    g.arcs.retain(|a| match plane(&a.layer) {
        Some(l) => {
            let mut sweep = a.end_deg - a.start_deg;
            if sweep <= 0.0 {
                sweep += 360.0;
            }
            let n = ((sweep / 10.0).ceil() as usize).max(1);
            let (cx, cy, r) = (a.center.x.mil(), a.center.y.mil(), a.radius.mil());
            let pts = (0..=n)
                .map(|k| {
                    let t = (a.start_deg + sweep * k as f64 / n as f64).to_radians();
                    Point::mil(cx + r * t.cos(), cy + r * t.sin())
                })
                .collect();
            cuts.push((l, pts, a.width));
            false
        }
        None => true,
    });
    for (l, pts, w) in cuts {
        for seg in pts.windows(2) {
            g.cutouts.push(Polygon {
                layer: LayerRef::Copper(l),
                net: None,
                outline: band(seg[0], seg[1], w.mil() / 2.0),
                holes: Vec::new(),
                pour: None,
                component: None,
                teardrop: false,
            });
        }
    }

    let planes: Vec<(u8, u8)> = board
        .stackup
        .copper_layers()
        .enumerate()
        .filter_map(|(i, l)| {
            l.altium_id
                .filter(|id| (39..=54).contains(id))
                .map(|id| (i as u8, id - 38))
        })
        .collect();
    if planes.is_empty() || board.geometry.outline.len() < 3 {
        return;
    }
    for (layer, n) in planes {
        let name = p_str(props, &format!("PLANE{n}NETNAME"));
        let Some(net) = board.nets.iter().position(|x| x.name == name) else {
            continue; // no net, or a split plane ("(Multiple Nets)")
        };
        board.nets[net].has_pour = true;
        board.geometry.pours.push(Pour {
            layer: LayerRef::Copper(layer),
            net: Some(net as u32),
            outline: board.geometry.outline.clone(),
            remove_dead: false,
            // After the split regions, keeping clear of them.
            order: i32::MIN + 1,
            min_island: 0.0,
            kicad: false,
            min_width: 0.0,
            connect: None,
            hatch: None,
            shelved: false,
        });
    }
}

/// The outline round the segment `a`-`b` at distance `r` (mil), with
/// square-cut ends `r` past each end.
fn band(a: Point, b: Point, r: f64) -> Vec<Point> {
    let (ax, ay, bx, by) = (a.x.mil(), a.y.mil(), b.x.mil(), b.y.mil());
    let len = (bx - ax).hypot(by - ay).max(1e-9);
    let (ux, uy) = ((bx - ax) / len * r, (by - ay) / len * r);
    let (nx, ny) = (-uy, ux);
    vec![
        Point::mil(ax - ux - nx, ay - uy - ny),
        Point::mil(bx + ux - nx, by + uy - ny),
        Point::mil(bx + ux + nx, by + uy + ny),
        Point::mil(ax - ux + nx, ay - uy + ny),
    ]
}

fn p_str(p: &Props, k: &str) -> String {
    p.get(k).unwrap_or("").to_string()
}

pub(crate) fn parse_stackup(p: &Props) -> Stackup {
    let mut layers = Vec::new();
    for i in 0.. {
        let key = |f: &str| format!("V9_STACK_LAYER{i}_{f}");
        let Some(name) = p.get(&key("NAME")) else {
            break;
        };
        let id = p.int(&key("LAYERID")).unwrap_or(0);
        let material = p.get(&key("DIELMATERIAL")).map(str::to_string);
        let lname = name.to_ascii_lowercase();
        let kind = match id >> 16 {
            // Signal layers, and internal planes (negative copper, poured
            // here from the plane's net).
            0x0100 | 0x0101 => LayerKind::Copper,
            0x0104 => LayerKind::Dielectric,
            _ if lname.contains("mask") => LayerKind::SolderMask,
            _ if lname.contains("silk") || lname.contains("overlay") => LayerKind::Silkscreen,
            _ if lname.contains("paste") => LayerKind::Paste,
            _ => LayerKind::Other,
        };
        let thickness = match kind {
            LayerKind::Copper => p.get(&key("COPTHICK")),
            _ => p.get(&key("DIELHEIGHT")),
        }
        .and_then(Length::parse)
        .unwrap_or_default();
        layers.push(StackLayer {
            // Bottom copper is stored as 0xFFFF; primitives call it layer 32.
            // Internal plane n is layer 38 + n.
            altium_id: (kind == LayerKind::Copper).then_some(if id >> 16 == 0x0101 {
                38 + (id & 0xFF) as u8
            } else if id & 0xFFFF == 0xFFFF {
                32
            } else {
                (id & 0xFF) as u8
            }),
            name: name.to_string(),
            kind,
            thickness,
            dielectric_constant: p.float(&key("DIELCONST")),
            loss_tangent: p.float(&key("DIELLOSSTANGENT")).filter(|d| *d >= 0.0),
            roughness_um: None,
            material,
            spec_ghz: None,
            etch_factor: None,
        });
    }
    Stackup { layers }
}

/// Keys every primitive record carries; they say nothing about the rule.
const BOILERPLATE: &[&str] = &[
    "SELECTION",
    "LAYER",
    "LOCKED",
    "POLYGONOUTLINE",
    "USERROUTED",
    "KEEPOUT",
    "UNIONINDEX",
    "RULEKIND",
    "NAME",
    "ENABLED",
    "PRIORITY",
    "UNIQUEID",
    "SCOPE1EXPRESSION",
    "SCOPE2EXPRESSION",
    "DEFINEDBYLOGICALDOCUMENT",
];

pub(crate) fn parse_rule(p: &Props) -> Rule {
    let params: BTreeMap<String, String> = p
        .keys()
        .filter(|(k, _)| !BOILERPLATE.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let scope = ["SCOPE1EXPRESSION", "SCOPE2EXPRESSION"]
        .iter()
        .filter_map(|k| p.get(k))
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    Rule {
        kind: p.str("RULEKIND"),
        name: p.str("NAME"),
        enabled: p.bool("ENABLED"),
        priority: p.int("PRIORITY").unwrap_or(0),
        scope,
        params,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::split_pcb;

    fn props(text: &str) -> Props {
        let mut d = (text.len() as u32 + 1).to_le_bytes().to_vec();
        d.extend_from_slice(text.as_bytes());
        d.push(0);
        split_pcb(&d, 0).remove(0)
    }

    #[test]
    fn internal_planes_are_copper() {
        let p = props(
            "|V9_STACK_LAYER0_NAME=Top|V9_STACK_LAYER0_LAYERID=16777217|V9_STACK_LAYER0_COPTHICK=1.4mil\
             |V9_STACK_LAYER1_NAME=D1|V9_STACK_LAYER1_LAYERID=17039361|V9_STACK_LAYER1_DIELHEIGHT=5mil\
             |V9_STACK_LAYER2_NAME=GND|V9_STACK_LAYER2_LAYERID=16842754|V9_STACK_LAYER2_COPTHICK=1.4mil\
             |V9_STACK_LAYER3_NAME=D2|V9_STACK_LAYER3_LAYERID=17039362|V9_STACK_LAYER3_DIELHEIGHT=40mil\
             |V9_STACK_LAYER4_NAME=Bot|V9_STACK_LAYER4_LAYERID=16842751|V9_STACK_LAYER4_COPTHICK=1.4mil|",
        );
        let s = parse_stackup(&p);
        let ids: Vec<Option<u8>> = s.copper_layers().map(|l| l.altium_id).collect();
        assert_eq!(ids, vec![Some(1), Some(40), Some(32)]);
        let m = LayerMap::new(&s);
        assert_eq!(m.id_of(1), Some(40));
        assert_eq!(m.id_of(2), Some(32));
        // Primitives on a plane layer (split lines) stay off the copper.
        assert!(matches!(m.get(40), LayerRef::Other(40)));
    }

    #[test]
    fn split_planes_become_pours_and_split_lines_cutouts() {
        let p = props(
            "|V9_STACK_LAYER0_NAME=Top|V9_STACK_LAYER0_LAYERID=16777217|V9_STACK_LAYER0_COPTHICK=1.4mil\
             |V9_STACK_LAYER1_NAME=D1|V9_STACK_LAYER1_LAYERID=17039361|V9_STACK_LAYER1_DIELHEIGHT=5mil\
             |V9_STACK_LAYER2_NAME=PWR|V9_STACK_LAYER2_LAYERID=16842754|V9_STACK_LAYER2_COPTHICK=1.4mil\
             |V9_STACK_LAYER3_NAME=D2|V9_STACK_LAYER3_LAYERID=17039362|V9_STACK_LAYER3_DIELHEIGHT=40mil\
             |V9_STACK_LAYER4_NAME=Bot|V9_STACK_LAYER4_LAYERID=16842751|V9_STACK_LAYER4_COPTHICK=1.4mil\
             |PLANE2NETNAME=(Multiple Nets)|",
        );
        let mut b = Board {
            stackup: parse_stackup(&p),
            nets: ["3V3", "1V8"]
                .iter()
                .map(|n| Net {
                    name: n.to_string(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let sq = |x0: f64, x1: f64| {
            vec![
                Point::mil(x0, 0.0),
                Point::mil(x1, 0.0),
                Point::mil(x1, 1000.0),
                Point::mil(x0, 1000.0),
            ]
        };
        b.geometry.outline = sq(0.0, 1000.0);
        for (net, x0, x1) in [(0, 0.0, 500.0), (1, 500.0, 1000.0)] {
            b.geometry.areas.push(Polygon {
                layer: LayerRef::Other(40),
                net: Some(net),
                outline: sq(x0, x1),
                holes: Vec::new(),
                pour: None,
                component: None,
                teardrop: false,
            });
        }
        b.geometry.tracks.push(Track {
            layer: LayerRef::Other(40),
            net: None,
            start: Point::mil(500.0, 0.0),
            end: Point::mil(500.0, 1000.0),
            width: Length::from_mil(20.0),
            component: None,
            text: false,
        });
        plane_pours(&mut b, &p);
        let g = &b.geometry;
        assert!(g.areas.is_empty() && g.tracks.is_empty());
        assert_eq!(g.pours.len(), 2);
        assert!(g.pours.iter().all(|q| q.layer == LayerRef::Copper(1)));
        assert_eq!(g.cutouts.len(), 1);
        trace_core::pour::pour_missing(&mut b);
        // Each half poured, the 20 mil split line between them empty.
        let left = b
            .geometry
            .polygons
            .iter()
            .find(|q| q.net == Some(0))
            .unwrap();
        let xmax = left.outline.iter().map(|q| q.x.mil()).fold(0.0, f64::max);
        assert!(xmax <= 490.0 + 0.5, "{xmax}");
    }
}
