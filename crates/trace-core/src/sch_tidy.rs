//! Tidying a crowded symbol on a sheet: the body is widened so the left
//! and right pin names no longer run into each other, pins are made long
//! enough for their numbers (drawn smaller, above the pin), pins stacked
//! on one spot are drawn once with a count, and what hangs on each pin
//! (its wire stub, label or power port) moves out with it. Wires that go
//! on to other parts are stretched instead. Pins keep their order and
//! their rows; only left and right pins are redrawn.

use crate::sch_edit::Xf;
use crate::schematic::{Drawing, Pt, SchGeom, SchShape, SchText};
use std::collections::BTreeMap;

/// Pin length, mil.
const PIN: f64 = 200.0;
/// Pin number size, mil.
const NUM: f64 = 70.0;
/// Width of a character, as a share of the text size (Arial-like).
const CHAR: f64 = 0.6;

fn near(a: Pt, b: Pt) -> bool {
    (a[0] - b[0]).abs() < 0.5 && (a[1] - b[1]).abs() < 0.5
}

fn on_seg(p: Pt, a: Pt, b: Pt) -> bool {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
    };
    (a[0] + t * dx - p[0]).hypot(a[1] + t * dy - p[1]) < 0.5
}

pub(crate) fn touches(w: &[Pt], p: Pt) -> bool {
    w.windows(2).any(|ab| on_seg(p, ab[0], ab[1])) || w.first().is_some_and(|&q| near(q, p))
}

/// What hangs on the spot `tip`: wires followed from it, the tags on
/// them, and whether it reaches a pin of anything but these pins.
pub(crate) fn island(d: &Drawing, tip: Pt, mine: &[usize]) -> (Vec<usize>, Vec<usize>, bool) {
    let mut pts = vec![tip];
    let mut wires: Vec<usize> = Vec::new();
    let mut k = 0;
    while k < pts.len() {
        let p = pts[k];
        for (i, w) in d.wires.iter().enumerate() {
            if !wires.contains(&i) && touches(w, p) {
                wires.push(i);
                pts.extend(w.iter().copied());
            }
        }
        k += 1;
    }
    let on = |p: Pt| near(p, tip) || wires.iter().any(|&i| touches(&d.wires[i], p));
    let tags = (0..d.tags.len())
        .filter(|&t| d.tags[t].at.iter().any(|&p| on(p)))
        .collect();
    let foreign = d
        .pins
        .iter()
        .enumerate()
        .any(|(j, q)| !mine.contains(&j) && on(q.at));
    (wires, tags, foreign)
}

/// Whether a pin name says no more than its number ("3", "Pin_3", "P3").
fn repeats_number(name: &str, number: &str) -> bool {
    let n: String = name
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !matches!(c, '_' | ' ' | '-'))
        .collect();
    let n = n
        .strip_prefix("pin")
        .or_else(|| n.strip_prefix('p'))
        .unwrap_or(&n);
    !number.is_empty() && n == number.to_ascii_lowercase()
}

/// Moves a part's designator and value off other texts: down from below
/// its body, up from above it, in 50 mil steps up to 400. Returns how many
/// moved.
pub fn unclash(d: &mut Drawing) -> usize {
    use crate::sch_attach::text_box;
    let boxes: Vec<[f64; 4]> = d.texts.iter().map(text_box).collect();
    let hit = |a: &[f64; 4], b: &[f64; 4]| a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3];
    let mut moved = 0;
    for k in 0..d.texts.len() {
        let Some(part) = d.texts[k].part else {
            continue;
        };
        let Some(body) = d
            .shapes
            .iter()
            .filter(|s| s.part == Some(part))
            .filter_map(|s| match s.geom {
                SchGeom::Rect { min, max, .. } => Some((min, max)),
                _ => None,
            })
            .max_by(|a, b| {
                let ar = (a.1[0] - a.0[0]) * (a.1[1] - a.0[1]);
                let br = (b.1[0] - b.0[0]) * (b.1[1] - b.0[1]);
                ar.total_cmp(&br)
            })
        else {
            continue;
        };
        let t = &d.texts[k];
        let dir = if t.at[1] < body.0[1] {
            -1.0
        } else if t.at[1] > body.1[1] {
            1.0
        } else {
            continue;
        };
        let clash = |b: &[f64; 4], boxes: &[[f64; 4]]| {
            boxes
                .iter()
                .enumerate()
                .any(|(o, ob)| o != k && d.texts[o].part != Some(part) && hit(b, ob))
        };
        let b0 = boxes[k];
        if !clash(&b0, &boxes) {
            continue;
        }
        let step = (1..=8).map(|n| f64::from(n) * 50.0 * dir).find(|dy| {
            let b = [b0[0], b0[1] + dy, b0[2], b0[3] + dy];
            !clash(&b, &boxes)
                && !boxes
                    .iter()
                    .enumerate()
                    .any(|(o, ob)| o != k && d.texts[o].part == Some(part) && hit(&b, ob))
        });
        if let Some(dy) = step {
            d.texts[k].at[1] += dy;
            moved += 1;
        }
    }
    moved
}

fn width(text: &str, size: f64) -> f64 {
    text.chars().count() as f64 * CHAR * size
}

fn up100(x: f64) -> f64 {
    (x / 100.0).ceil() * 100.0
}

/// Tidies part `i`; returns false (and changes nothing) when it has no
/// rectangular body or no pins on its left and right.
pub fn tidy_part(d: &mut Drawing, i: usize) -> bool {
    let me = Some(i as u32);
    // The body: the part's largest rectangle.
    let area = |s: &SchShape| match s.geom {
        SchGeom::Rect { min, max, .. } => (max[0] - min[0]) * (max[1] - min[1]),
        _ => -1.0,
    };
    let Some(body) = (0..d.shapes.len())
        .filter(|&k| d.shapes[k].part == me && area(&d.shapes[k]) > 0.0)
        .max_by(|&a, &b| area(&d.shapes[a]).total_cmp(&area(&d.shapes[b])))
    else {
        return false;
    };
    let SchGeom::Rect { min, max, .. } = d.shapes[body].geom else {
        return false;
    };
    // Pins by spot: (left side, x, y) -> pin indices.
    let mut spots: BTreeMap<(bool, i64, i64), Vec<usize>> = BTreeMap::new();
    for (j, p) in d
        .pins
        .iter()
        .enumerate()
        .filter(|(_, p)| p.part == i as u32)
    {
        let (dx, dy) = (p.at[0] - p.base[0], p.at[1] - p.base[1]);
        if dx.abs() > dy.abs() {
            spots
                .entry((dx < 0.0, p.at[0].round() as i64, p.at[1].round() as i64))
                .or_default()
                .push(j);
        }
    }
    if spots.is_empty() {
        return false;
    }
    let mine: Vec<usize> = spots.values().flatten().copied().collect();
    // The old pin texts: a pin's name or number on its row.
    let rows: Vec<(f64, String, String)> = mine
        .iter()
        .map(|&j| {
            let p = &d.pins[j];
            (p.base[1], p.name.clone(), p.number.clone())
        })
        .collect();
    // A pin renamed on import (SGND_39) is drawn with its own name (SGND).
    // (DVSS3_38 as DVSS: a number, then _ and a number, may follow.)
    let names_as = |t: &str, name: &str| {
        t == name
            || name.strip_prefix(t).is_some_and(|r| {
                let r = r.trim_start_matches(|c: char| c.is_ascii_digit());
                r.strip_prefix('_')
                    .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            })
    };
    let row_text = |t: &SchText| {
        rows.iter().any(|(y, name, num)| {
            let dy = (t.at[1] - y).abs();
            (dy < 30.0 && (t.text == *name || t.text == *num))
                || (dy < 60.0 && names_as(&t.text, name))
        })
    };
    let shown: std::collections::HashMap<usize, String> = mine
        .iter()
        .map(|&j| {
            let p = &d.pins[j];
            let drawn = d
                .texts
                .iter()
                .filter(|t| t.part == me && (t.at[1] - p.base[1]).abs() < 60.0)
                .filter(|t| names_as(&t.text, &p.name))
                .map(|t| t.text.clone())
                .min_by_key(|t| t.len())
                .unwrap_or_else(|| p.name.clone());
            // A name that only repeats the number (Pin_3 on pin 3) is left
            // off, as on Altium connectors.
            if repeats_number(&drawn, &p.number) {
                (j, String::new())
            } else {
                (j, drawn)
            }
        })
        .collect();
    let style = d
        .texts
        .iter()
        .find(|t| t.part == me && row_text(t))
        .cloned();
    let mut name_size = style.as_ref().map_or(100.0, |t| t.size);
    let colour = style.as_ref().map_or([0, 0, 0], |t| t.color);
    let line = d
        .shapes
        .iter()
        .find(|s| s.part == me && matches!(s.geom, SchGeom::Line(_)))
        .cloned();
    let pin_stroke = line.as_ref().and_then(|s| s.stroke).or(Some([0, 0, 0]));
    let pin_width = line.as_ref().map_or(10.0, |s| s.width);

    // The body: wide enough for the longest name on each side.
    let longest = |left: bool| {
        spots
            .iter()
            .filter(|(k, _)| k.0 == left)
            .map(|(_, v)| width(&shown[&v[0]], name_size))
            .fold(0.0, f64::max)
    };
    let need = up100(longest(true) + longest(false) + 2.0 * 50.0 + 1.5 * name_size);
    let (left, mut right) = (min[0], min[0] + need.max(max[0] - min[0]));
    // Grow only into empty space; else keep the width and set the names
    // smaller (down to half size) to fit.
    if right > max[0] + 0.5 {
        let (x0, x1, y0, y1) = (max[0] + 1.0, right + PIN, min[1] - 1.0, max[1] + 1.0);
        let inside = |p: Pt| p[0] > x0 && p[0] < x1 && p[1] > y0 && p[1] < y1;
        let ours = |p: Pt| mine.iter().any(|&j| near(d.pins[j].at, p));
        let crosses = |w: &[Pt]| {
            w.windows(2).any(|s| {
                let (a, b) = (s[0], s[1]);
                a[0].max(b[0]) > x0
                    && a[0].min(b[0]) < x1
                    && a[1].max(b[1]) > y0
                    && a[1].min(b[1]) < y1
            })
        };
        let busy = d
            .wires
            .iter()
            .any(|w| crosses(w) && !w.iter().any(|&p| ours(p)))
            || d.texts.iter().any(|t| t.part != me && inside(t.at))
            || d.pins.iter().any(|q| q.part != i as u32 && inside(q.at))
            || d.tags
                .iter()
                .any(|g| g.at.iter().any(|&p| inside(p) && !ours(p)));
        if busy {
            let room = max[0] - min[0];
            name_size = (name_size * room / need).max(name_size * 0.5).floor();
            right = max[0];
        }
    }

    // Move what hangs on each spot with its new tip. A power port alone
    // on a pin is redrawn there as a bar with its name outward (the
    // vertical arrows on a 100 mil pitch run into each other).
    let mut stubs: Vec<usize> = Vec::new();
    let mut reach = 0.0f64;
    let mut bars: Vec<(usize, Pt, bool)> = Vec::new();
    for (&(is_left, x, y), pins) in &spots {
        let old = [x as f64, y as f64];
        // Each pin keeps its own length, so its end stays on the wire.
        let len = (old[0] - d.pins[pins[0]].base[0]).abs().max(100.0);
        reach = reach.max(len);
        let new = if is_left {
            [left - len, old[1]]
        } else {
            [right + len, old[1]]
        };
        for &j in pins {
            d.pins[j].at = new;
            d.pins[j].base = [if is_left { left } else { right }, old[1]];
        }
        if near(old, new) {
            continue;
        }
        // A No ERC cross on the pin's end goes with it.
        let dx = [new[0] - old[0], 0.0];
        for m in d.no_erc.iter_mut().filter(|m| near(**m, old)) {
            *m = new;
        }
        for sh in d.shapes.iter_mut() {
            if crate::sch_select::is_cross(sh, old) {
                Xf::Shift(dx).geom(&mut sh.geom);
            }
        }
        let (wires, tags, foreign) = island(d, old, pins);
        let lone_port =
            !foreign && tags.len() == 1 && d.tags[tags[0]].kind == crate::schematic::TagKind::Power;
        if lone_port {
            stubs.extend(wires.iter().copied());
            bars.push((tags[0], new, is_left));
        } else if foreign || (wires.is_empty() && tags.is_empty()) {
            if foreign {
                d.add_wire(vec![new, old]);
            }
        } else {
            let xf = Xf::Shift([new[0] - old[0], 0.0]);
            for &w in &wires {
                for p in d.wires[w].iter_mut() {
                    *p = xf.apply(*p);
                }
            }
            for s in d.shapes.iter_mut() {
                if s.wire.is_some_and(|w| wires.contains(&(w as usize)))
                    || s.tag.is_some_and(|t| tags.contains(&(t as usize)))
                {
                    xf.geom(&mut s.geom);
                }
            }
            for &t in &tags {
                for p in d.tags[t].at.iter_mut() {
                    *p = xf.apply(*p);
                }
                if let Some(g) = d.tags[t].graphic {
                    if let Some(tx) = d.texts.get_mut(g as usize) {
                        xf.text(tx);
                    }
                }
            }
            for j in d.junctions.iter_mut() {
                if wires.iter().any(|&w| touches(&d.wires[w], xf.apply(*j))) {
                    *j = xf.apply(*j);
                }
            }
        }
    }

    for &(t, at, is_left) in &bars {
        d.tags[t].at = vec![at];
        let me_t = Some(t as u32);
        let stroke = d
            .shapes
            .iter()
            .find(|s| s.tag == me_t)
            .and_then(|s| s.stroke)
            .or(Some([128, 0, 0]));
        d.shapes.retain(|s| s.tag != me_t);
        let out = if is_left { -1.0 } else { 1.0 };
        let bar_x = at[0] + out * 50.0;
        for geom in [
            SchGeom::Line(vec![at, [bar_x, at[1]]]),
            SchGeom::Line(vec![[bar_x, at[1] - 30.0], [bar_x, at[1] + 30.0]]),
        ] {
            d.shapes.push(SchShape {
                geom,
                width: 10.0,
                stroke,
                fill: None,
                dashed: false,
                part: None,
                wire: None,
                tag: me_t,
            });
        }
        if let Some(tx) = d.tags[t].graphic.and_then(|g| d.texts.get_mut(g as usize)) {
            tx.at = [bar_x + out * 20.0, at[1]];
            tx.rot = 0;
            tx.just = if is_left { 5 } else { 3 };
        }
    }
    stubs.sort_unstable();
    stubs.dedup();
    for &w in stubs.iter().rev() {
        d.delete_wire(w);
    }

    // Redraw: the body, one line and one name and number per spot.
    let keep_text: Vec<bool> = d
        .texts
        .iter()
        .map(|t| !(t.part == me && row_text(t)))
        .collect();
    drop_texts(d, &keep_text);
    d.shapes.retain(|s| {
        !(s.part == me
            && matches!(&s.geom, SchGeom::Line(v) if v.len() == 2
            && mine.iter().any(|&j| {
                let p = &d.pins[j];
                (p.base[1] - v[0][1]).abs() < 0.5 && (v[0][1] - v[1][1]).abs() < 0.5
            })))
    });
    for s in d.shapes.iter_mut() {
        if s.part == me {
            if let SchGeom::Rect { max, .. } = &mut s.geom {
                max[0] = right;
                break;
            }
        }
    }
    for (&(is_left, _, _), pins) in &spots {
        let p = d.pins[pins[0]].clone();
        d.shapes.push(SchShape {
            geom: SchGeom::Line(vec![p.base, p.at]),
            width: pin_width,
            stroke: pin_stroke,
            fill: None,
            dashed: false,
            part: me,
            wire: None,
            tag: None,
        });
        let text = |at: Pt, text: String, size: f64, just: u8| SchText {
            at,
            text,
            size,
            color: colour,
            rot: 0,
            just,
            bold: false,
            italic: false,
            wrap: None,
            part: me,
        };
        let y = p.base[1];
        let (name_at, just) = if is_left {
            ([left + 50.0, y], 3)
        } else {
            ([right - 50.0, y], 5)
        };
        if !shown[&pins[0]].is_empty() {
            d.texts
                .push(text(name_at, shown[&pins[0]].clone(), name_size, just));
        }
        let num = match pins.len() {
            1 => p.number.clone(),
            2 => format!("{},{}", p.number, d.pins[pins[1]].number),
            n => format!("x{n}"),
        };
        d.texts
            .push(text([(p.base[0] + p.at[0]) / 2.0, y + 8.0], num, NUM, 1));
    }
    if let Some(q) = d.parts.get_mut(i) {
        q.min[0] = q.min[0].min(left - reach);
        q.max[0] = q.max[0].max(right + reach);
    }
    d.connect();
    true
}

/// Hides the pin names and numbers of a small part, up to `most` pins (a
/// resistor reads "1", "2", "CAP1" over its own body, a transistor
/// BASE over COLLECTOR), as Altium does for discretes. Returns whether any
/// were drawn.
pub fn quiet_part(d: &mut Drawing, i: usize, most: usize) -> bool {
    let me = Some(i as u32);
    let pins: Vec<(Pt, String, String)> = d
        .pins
        .iter()
        .filter(|p| p.part == i as u32)
        .map(|p| (p.base, p.name.clone(), p.number.clone()))
        .collect();
    if pins.is_empty() || pins.len() > most {
        return false;
    }
    let span = |t: &SchText| {
        pins.iter().any(|(b, name, num)| {
            (t.at[0] - b[0]).hypot(t.at[1] - b[1]) < 400.0 && (t.text == *name || t.text == *num)
        })
    };
    let keep: Vec<bool> = d.texts.iter().map(|t| !(t.part == me && span(t))).collect();
    if keep.iter().all(|&k| k) {
        return false;
    }
    drop_texts(d, &keep);
    true
}

/// Removes the texts not kept, renumbering the tags' graphics.
fn drop_texts(d: &mut Drawing, keep: &[bool]) {
    let mut k = 0;
    d.texts.retain(|_| {
        k += 1;
        keep[k - 1]
    });
    let mut new_index = Vec::with_capacity(keep.len());
    let mut n = 0u32;
    for &kept in keep {
        new_index.push(kept.then_some(n));
        n += u32::from(kept);
    }
    for t in d.tags.iter_mut() {
        t.graphic = t
            .graphic
            .and_then(|g| new_index.get(g as usize).copied().flatten());
    }
}

/// The length a port needs for `name` in letters of `size` mil.
pub fn port_length(name: &str, size: f64) -> f64 {
    width(name, size) + 1.2 * size
}

/// Lengthens ports whose box is shorter than their name, away from the
/// end that connects. Returns how many changed.
pub fn widen_ports(d: &mut Drawing) -> usize {
    let mut n = 0;
    for t in 0..d.tags.len() {
        let tag = &d.tags[t];
        if tag.kind != crate::schematic::TagKind::Port || tag.at.len() != 2 {
            continue;
        }
        let (a, b) = (tag.at[0], tag.at[1]);
        if (a[1] - b[1]).abs() > 0.5 {
            continue;
        }
        let Some(g) = tag.graphic.filter(|&g| (g as usize) < d.texts.len()) else {
            continue;
        };
        let (name, size) = (d.texts[g as usize].text.clone(), d.texts[g as usize].size);
        let fits = |size: f64| port_length(&name, size);
        let have = (b[0] - a[0]).abs();
        if have >= fits(size) - 1.0 {
            continue;
        }
        // Smaller text first (down to 60%), so nothing moves.
        let small = (size * have / fits(size)).max(0.6 * size).floor();
        d.texts[g as usize].size = small;
        let need = fits(small);
        if have >= need - 1.0 {
            n += 1;
            continue;
        }
        // The end with a pin or wire on it stays.
        let used =
            |p: Pt| d.pins.iter().any(|q| near(q.at, p)) || d.wires.iter().any(|w| touches(w, p));
        let (fix, far) = if used(a) || !used(b) { (a, b) } else { (b, a) };
        let k = need / have.max(1.0);
        let map = |p: Pt| [fix[0] + (p[0] - fix[0]) * k, p[1]];
        // Grow only into empty space: no pin, wire or other tag there.
        let (lo, hi) = {
            let (p, q) = (far[0], map(far)[0]);
            (p.min(q) - 1.0, p.max(q) + 1.0)
        };
        let y = far[1];
        let inside = |p: Pt| p[0] >= lo && p[0] <= hi && (p[1] - y).abs() < 60.0;
        let busy = d.pins.iter().any(|q| inside(q.at))
            || d.wires.iter().any(|w| {
                w.iter().any(|&p| inside(p))
                    || w.windows(2).any(|s| {
                        (s[0][0] - s[1][0]).abs() < 0.5
                            && s[0][0] >= lo
                            && s[0][0] <= hi
                            && s[0][1].min(s[1][1]) <= y + 60.0
                            && s[0][1].max(s[1][1]) >= y - 60.0
                    })
            })
            || d.tags
                .iter()
                .enumerate()
                .any(|(o, g)| o != t && g.at.iter().any(|&p| inside(p)));
        if busy {
            n += 1;
            continue;
        }
        let me = Some(t as u32);
        for s in d.shapes.iter_mut().filter(|s| s.tag == me) {
            match &mut s.geom {
                SchGeom::Line(v) | SchGeom::Poly(v) => v.iter_mut().for_each(|p| *p = map(*p)),
                SchGeom::Rect { min, max, .. } => {
                    let (p, q) = (map(*min), map(*max));
                    *min = [p[0].min(q[0]), p[1]];
                    *max = [p[0].max(q[0]), q[1]];
                }
                SchGeom::Arc { c, .. } => *c = map(*c),
            }
        }
        if let Some(g) = d.tags[t].graphic {
            let tx = &mut d.texts[g as usize];
            tx.at = map(tx.at);
        }
        d.tags[t].at = vec![fix, map(far)];
        if fix != a {
            d.tags[t].at.reverse();
        }
        n += 1;
    }
    if n > 0 {
        d.connect();
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::*;

    #[test]
    fn a_crowded_symbol_is_widened_and_its_ports_follow() {
        let mut d = Drawing::default();
        d.parts.push(SchPart {
            designator: "U1".into(),
            symbol: 0,
            min: [0.0, 0.0],
            max: [600.0, 400.0],
            gate: 0,
        });
        let me = Some(0);
        d.shapes.push(SchShape {
            geom: SchGeom::Rect {
                min: [100.0, 0.0],
                max: [500.0, 400.0],
                r: [0.0, 0.0],
            },
            width: 10.0,
            stroke: Some([0, 0, 0]),
            fill: None,
            dashed: false,
            part: me,
            wire: None,
            tag: None,
        });
        for (k, (x0, x1, name)) in [
            (0.0, 100.0, "VERY_LONG_LEFT_NAME"),
            (600.0, 500.0, "VERY_LONG_RIGHT_NAME"),
            (600.0, 500.0, "VERY_LONG_RIGHT_NAME"),
        ]
        .iter()
        .enumerate()
        {
            let y = if k == 0 { 300.0 } else { 200.0 };
            d.pins.push(SchPin {
                at: [*x0, y],
                base: [*x1, y],
                part: 0,
                name: name.to_string(),
                number: format!("{}", k + 1),
                kind: PinKind::Power,
            });
        }
        // A power port on the left pin's end, and a wire on to another
        // part's pin from the right.
        d.add_label([0.0, 300.0], "VCC");
        d.wires.push(vec![[600.0, 200.0], [5000.0, 200.0]]);
        d.pins.push(SchPin {
            at: [5000.0, 200.0],
            base: [5100.0, 200.0],
            part: 1,
            name: "1".into(),
            number: "1".into(),
            kind: PinKind::Passive,
        });
        d.parts.push(SchPart {
            designator: "R1".into(),
            symbol: 1,
            min: [5000.0, 150.0],
            max: [5400.0, 250.0],
            gate: 0,
        });
        d.connect();
        assert!(tidy_part(&mut d, 0));
        let body = d
            .shapes
            .iter()
            .find_map(|s| match s.geom {
                SchGeom::Rect { min, max, .. } if s.part == me => Some(max[0] - min[0]),
                _ => None,
            })
            .unwrap();
        // Both names fit side by side.
        assert!(body >= width("VERY_LONG_LEFT_NAME", 100.0) * 2.0, "{body}");
        // The left pin keeps its 100 mil and its label stays on its end.
        assert_eq!(d.pins[0].at, [0.0, 300.0]);
        assert_eq!(d.tags[0].at, vec![[0.0, 300.0]]);
        // The stretched wire is drawn.
        assert_eq!(d.shapes.iter().filter(|s| s.wire.is_some()).count(), 1);
        // The right pins (stacked) are drawn once with a count, and still
        // reach R1 through a stretched wire.
        assert!(d.texts.iter().any(|t| t.text == "2,3"));
        let tip = d.pins[1].at;
        assert!(d.wires.iter().any(|w| w.contains(&tip)));
        let net_of = |p: usize| d.nets.iter().position(|n| n.pins.contains(&(p as u32)));
        assert_eq!(net_of(1), net_of(3));
    }
}
