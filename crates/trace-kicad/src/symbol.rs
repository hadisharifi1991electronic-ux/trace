//! `.kicad_sym` symbol libraries. Unlike the rest of KiCad, a library's
//! symbols have y up; an inch's 50 mil grid is kept in mm, so sizes come
//! back to it in mil.

use crate::geom::{bezier, Bow, P};
use crate::items::plain;
use crate::sexp::{Node, Reader};
use std::collections::HashMap;
use trace_core::schematic::{PinKind, SchGeom};
use trace_core::symbol::*;

const NAMES: [&str; 1] = ["kicad_symbol_lib"];

/// Line width where the file leaves it to the program, mil.
const LINE: f64 = 10.0;

fn mil(v: f64) -> f64 {
    // To a thousandth, so that grid points come out whole.
    (v / 0.0254 * 1000.0).round() / 1000.0
}

fn at(p: P) -> P {
    [mil(p[0]), mil(p[1])]
}

fn at_tenth(p: P) -> P {
    [(p[0] * 10.0).round() / 10.0, (p[1] * 10.0).round() / 10.0]
}

/// A library file's symbols; `find` gives the text of the file of a
/// symbol another one extends, for folders with a file for each.
pub fn read(text: &str, find: &dyn Fn(&str) -> Option<String>) -> Result<Vec<SymbolDef>, String> {
    let lib = Reader::whole(text, &NAMES)?;
    let mut by_name: HashMap<String, &Node> = HashMap::new();
    for s in lib.all("symbol") {
        by_name.insert(s.text(1).unwrap_or_default().into_owned(), s);
    }
    let mut out = Vec::new();
    for s in lib.all("symbol") {
        let base = s.string("extends");
        let mut d = SymbolDef {
            comment: String::new(),
            ..Default::default()
        };
        if let Some(base) = &base {
            // Its drawing is the other's, its fields its own over them.
            if let Some(b) = by_name.get(base.as_str()) {
                if !extended(b, &by_name, &mut d, 0) {
                    continue;
                }
            } else {
                let Some(text) = find(base) else { continue };
                let lib = Reader::whole(&text, &NAMES)?;
                let own: HashMap<String, &Node> = lib
                    .all("symbol")
                    .map(|s| (s.text(1).unwrap_or_default().into_owned(), s))
                    .collect();
                let Some(b) = own.get(base.as_str()) else {
                    continue;
                };
                if !extended(b, &own, &mut d, 0) {
                    continue;
                }
            }
        }
        if one(s, &mut d) {
            out.push(d);
        }
    }
    Ok(out)
}

fn extended(n: &Node, all: &HashMap<String, &Node>, d: &mut SymbolDef, deep: usize) -> bool {
    if let Some(base) = n.string("extends") {
        match all.get(base.as_str()) {
            Some(b) if deep < 10 => {
                if !extended(b, all, d, deep + 1) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    one(n, d)
}

/// Reads one symbol over what `d` has. False for power symbols, which are
/// ports in Trace and not parts.
fn one(n: &Node, d: &mut SymbolDef) -> bool {
    let hash = |p: &Node| {
        p.text(1).is_some_and(|k| k == "Reference") && p.text(2).is_some_and(|v| v.starts_with('#'))
    };
    if n.get("power").is_some() || n.all("property").any(hash) {
        return false;
    }
    draw(n, d, 1)
}

/// Reads a symbol's fields and what it draws in body style `want`.
pub(crate) fn draw(n: &Node, d: &mut SymbolDef, want: u32) -> bool {
    let name = plain(&n.text(1).unwrap_or_default());
    d.name = name.split_once(':').map_or(name.as_str(), |x| x.1).into();
    for p in n.all("property") {
        let (Some(k), Some(v)) = (p.text(1), p.text(2)) else {
            continue;
        };
        let v = v.into_owned();
        let place = || {
            let a = p.xy("at").map(at).unwrap_or([0.0, 0.0]);
            // Trace anchors these at their left.
            let fx = p.get("effects").and_then(|e| e.get("justify"));
            let long = v.chars().count().max(2) as f64 * 40.0;
            let dx = match fx {
                Some(j) if j.has("left") => 0.0,
                Some(j) if j.has("right") => -long,
                _ => -long / 2.0,
            };
            [((a[0] + dx) / 10.0).round() * 10.0, a[1] - 20.0]
        };
        match &*k {
            "Reference" => {
                d.designator_at = place();
                d.designator = format!("{}?", v.trim_end_matches('?'));
            }
            "Value" => {
                d.comment_at = place();
                d.show_comment =
                    !p.flag("hide") && !p.get("effects").is_some_and(|e| e.flag("hide"));
                d.comment = v;
            }
            "Footprint" => {
                let f = v.split_once(':').map_or(v.as_str(), |x| x.1).trim();
                if !f.is_empty() {
                    d.footprints = vec![f.to_string()];
                }
            }
            "Description" | "ki_description" => d.description = v,
            k if k.starts_with("ki_") => {}
            k => {
                let v = if v.trim() == "~" { String::new() } else { v };
                match d.params.iter_mut().find(|q| q.name == *k) {
                    Some(q) => q.value = v,
                    None if v.trim().is_empty() => {}
                    None => d.params.push(SymParam {
                        name: k.to_string(),
                        value: v,
                        ..Default::default()
                    }),
                }
            }
        }
    }
    let hides = |what: &str| n.get(what).is_some_and(|p| p.flag("hide"));
    // At no offset KiCad writes a name along its pin, where Trace has the
    // number: it is kept, not drawn, rather than put over the body.
    let along = (n.get("pin_names")).is_some_and(|p| p.value("offset") == Some(0.0));
    let show = [!hides("pin_names") && !along, !hides("pin_numbers")];
    for u in n.all("symbol") {
        // Named SYMBOL_unit_style; style 2 is the other way to draw it.
        let id = u.text(1).unwrap_or_default();
        let mut tail = id.rsplitn(3, '_');
        let style: u32 = tail.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let part: u32 = tail.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        if style != 0 && style != want {
            continue;
        }
        d.parts = d.parts.max(part.min(256));
        for q in u.items() {
            item(q, part.min(256), show, d);
        }
    }
    clear_names(d);
    // The body lies under everything else.
    d.shapes.sort_by_key(|s| s.fill != Some(BODY_YELLOW));
    d.sort_pins();
    true
}

/// Moves the designator and value off the body. KiCad places them anew
/// for each part put down, so many symbols have them on the drawing.
fn clear_names(d: &mut SymbolDef) {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut grow = |x: P| {
        b = [
            b[0].min(x[0]),
            b[1].min(x[1]),
            b[2].max(x[0]),
            b[3].max(x[1]),
        ];
    };
    for s in d.shapes.iter().filter(|s| on_part(s.part, 1)) {
        match &s.geom {
            SchGeom::Line(v) | SchGeom::Poly(v) => v.iter().copied().for_each(&mut grow),
            SchGeom::Rect { min, max, .. } => [*min, *max].into_iter().for_each(&mut grow),
            SchGeom::Arc { c, r, .. } => {
                grow([c[0] - r[0], c[1] - r[1]]);
                grow([c[0] + r[0], c[1] + r[1]]);
            }
        }
    }
    if b[0] > b[2] {
        return;
    }
    let on = |at: P, text: &str| {
        let w = text.chars().count().max(2) as f64 * 40.0;
        at[0] < b[2] && at[0] + w > b[0] && at[1] < b[3] && at[1] + 60.0 > b[1]
    };
    let hit =
        on(d.designator_at, &d.designator) || (d.show_comment && on(d.comment_at, &d.comment));
    if !hit {
        return;
    }
    let ends = |up: bool| (d.pins.iter()).any(|p| on_part(p.part, 1) && (p.orient % 2 == 1) == up);
    let tens = |v: f64| (v / 10.0).round() * 10.0;
    if ends(true) && !ends(false) {
        // Pins up and down alone: beside it.
        let (x, y) = (tens(b[2] + 30.0), tens((b[1] + b[3]) / 2.0));
        d.designator_at = [x, y + 10.0];
        d.comment_at = [x, y - 70.0];
    } else {
        d.designator_at = [tens(b[0]), tens(b[3] + 20.0)];
        d.comment_at = [tens(b[0]), tens(b[1] - 80.0)];
    }
}

/// `~{RESET}` as Altium writes a bar over a name: each letter and a
/// backslash.
pub(crate) fn barred(s: &str) -> String {
    let s = plain(s);
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(i) = rest.find("~{") {
        out.push_str(&rest[..i]);
        let Some(j) = rest[i..].find('}') else { break };
        for c in rest[i + 2..i + j].chars() {
            out.push(c);
            out.push('\\');
        }
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn pin_kind(s: &str) -> PinKind {
    match s {
        "input" => PinKind::Input,
        "output" => PinKind::Output,
        "bidirectional" => PinKind::Bidir,
        "tri_state" => PinKind::HiZ,
        "open_collector" => PinKind::OpenCollector,
        "open_emitter" => PinKind::OpenEmitter,
        "power_in" | "power_out" => PinKind::Power,
        _ => PinKind::Passive,
    }
}

fn item(q: &Node, part: u32, show: [bool; 2], d: &mut SymbolDef) {
    let p = |k: &str| q.xy(k).map(at);
    let geom = match q.name() {
        "pin" => {
            let Some(a) = q.get("at") else { return };
            let Some(hot) = a.pair().map(at) else { return };
            let len = mil(q.value("length").unwrap_or(0.0));
            // KiCad's angle looks from the wire's end to the body.
            let inward = ((a.num(3).unwrap_or(0.0) / 90.0).round() as i64).rem_euclid(4) as u8;
            let dir = orient_dir(inward);
            let name = q.string("name").unwrap_or_default();
            let style = q.text(2).unwrap_or_default();
            let blank = name.is_empty() || name == "~";
            d.pins.push(SymPin {
                part,
                base: [hot[0] + dir[0] * len, hot[1] + dir[1] * len],
                len,
                orient: (inward + 2) % 4,
                name: if blank { String::new() } else { barred(&name) },
                number: q.string("number").unwrap_or_default(),
                kind: pin_kind(&q.text(1).unwrap_or_default()),
                hidden: q.flag("hide"),
                show_name: show[0] && !blank,
                show_number: show[1],
                dot: style.contains("inverted") || style.ends_with("_low"),
                clock: style.contains("clock"),
                description: String::new(),
            });
            return;
        }
        "text" => {
            let text = q.text(1).unwrap_or_default().into_owned();
            let (Some(a), false) = (q.get("at"), text.trim().is_empty()) else {
                return;
            };
            let Some(c) = a.pair().map(at) else { return };
            // The angle is in tenths of a degree here.
            let deg = a.num(3).unwrap_or(0.0);
            let deg = if deg.abs() > 360.0 { deg / 10.0 } else { deg };
            let fx = q.get("effects");
            let h = (fx.and_then(|e| e.get("font")?.value("size"))).unwrap_or(1.27);
            let just = fx.and_then(|e| e.get("justify"));
            let has = |w: &str| just.is_some_and(|j| j.has(w));
            let col = if has("left") {
                0
            } else if has("right") {
                2
            } else {
                1
            };
            let row = if has("bottom") {
                0
            } else if has("top") {
                2
            } else {
                1
            };
            d.texts.push(SymText {
                part,
                at: c,
                text: barred(&text),
                size: mil(h) * 1.6,
                rot: ((deg / 90.0).round() as i64).rem_euclid(4) as u8,
                just: row * 3 + col,
                color: LINE_BLUE,
            });
            return;
        }
        "rectangle" => match (p("start"), p("end")) {
            (Some(a), Some(b)) => SchGeom::Rect {
                min: [a[0].min(b[0]), a[1].min(b[1])],
                max: [a[0].max(b[0]), a[1].max(b[1])],
                r: [0.0, 0.0],
            },
            _ => return,
        },
        "circle" => match (p("center"), q.value("radius")) {
            (Some(c), Some(r)) => SchGeom::Arc {
                c,
                r: [mil(r); 2],
                start: 0.0,
                end: 360.0,
            },
            _ => return,
        },
        "arc" => match (p("start"), p("mid"), p("end")) {
            (Some(a), Some(m), Some(b)) => match Bow::through(a, m, b) {
                Some(w) => SchGeom::Arc {
                    c: w.c,
                    r: [w.r; 2],
                    start: w.from,
                    end: w.from + w.sweep(),
                },
                None => SchGeom::Line(vec![a, b]),
            },
            _ => return,
        },
        "polyline" | "bezier" => {
            let mut v: Vec<P> = (q.get("pts").into_iter())
                .flat_map(|p| p.all("xy").filter_map(Node::pair).collect::<Vec<_>>())
                .collect();
            if q.name() == "bezier" {
                v = bezier(&v);
            }
            let v: Vec<P> = v.into_iter().map(at).collect();
            if v.len() < 2 {
                return;
            }
            let closed = v.len() > 3 && v[0] == v[v.len() - 1];
            if closed {
                let n = v.len() - closed as usize;
                SchGeom::Poly(v[..n].to_vec())
            } else {
                SchGeom::Line(v)
            }
        }
        _ => return,
    };
    let fill = match q.get("fill").and_then(|f| f.string("type")).as_deref() {
        Some("background") => Some(BODY_YELLOW),
        Some("outline") => Some(LINE_BLUE),
        _ => None,
    };
    let width = (q.get("stroke").and_then(|s| s.value("width")))
        .filter(|w| *w > 0.0)
        .map_or(LINE, mil);
    // An open line or arc is filled to its chord, which is not drawn.
    let open = match &geom {
        SchGeom::Line(v) if v.len() > 2 => Some(v.clone()),
        SchGeom::Arc { c, r, start, end } if end - start < 359.9 => {
            let n = 24;
            Some(
                (0..=n)
                    .map(|k| {
                        let a = (start + (end - start) * k as f64 / n as f64).to_radians();
                        at_tenth([c[0] + r[0] * a.cos(), c[1] + r[1] * a.sin()])
                    })
                    .collect(),
            )
        }
        _ => None,
    };
    let under = match (open, fill) {
        (Some(v), Some(f)) => {
            d.shapes.push(SymShape {
                part,
                geom: SchGeom::Poly(v),
                width: 0.0,
                stroke: f,
                fill,
            });
            true
        }
        _ => false,
    };
    d.shapes.push(SymShape {
        part,
        geom,
        width,
        stroke: LINE_BLUE,
        fill: fill.filter(|_| !under),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIB: &str = r##"(kicad_symbol_lib (version 20231120) (generator x)
      (symbol "OPA" (pin_names (offset 0.127) (hide yes)) (in_bom yes)
        (property "Reference" "U" (at 0 5.08 0) (effects (justify left)))
        (property "Value" "OPA" (at 0 -5.08 0) (effects (justify left)))
        (property "Footprint" "Package_SO:SOIC-8" (at 0 0 0))
        (property "Datasheet" "~" (at 0 0 0))
        (symbol "OPA_1_1"
          (polyline (pts (xy -5.08 5.08) (xy 5.08 0) (xy -5.08 -5.08) (xy -5.08 5.08))
            (stroke (width 0.254)) (fill (type background)))
          (pin output line (at 7.62 0 180) (length 2.54) (name "~") (number "1"))
          (pin input inverted (at -7.62 2.54 0) (length 2.54) (name "~{IN}") (number "3")))
        (symbol "OPA_2_1"
          (arc (start 1.27 0) (mid 0 1.27) (end -1.27 0) (fill (type none)))
          (pin power_in line (at 0 7.62 270) (length 3.81) (name "V+") (number "8")))
        (symbol "OPA_1_2" (circle (center 0 0) (radius 1))))
      (symbol "OPB" (extends "OPA")
        (property "Value" "OPB" (at 0 -5.08 0))
        (property "Maker" "ACME" (at 0 0 0)))
      (symbol "GND" (power) (property "Reference" "#PWR" (at 0 0 0))))"##;

    #[test]
    fn symbols_come_with_their_units_pins_and_fields() {
        let v = read(LIB, &|_| None).unwrap();
        // The power symbol is no part.
        assert_eq!(v.len(), 2);
        let a = &v[0];
        assert_eq!((a.parts, a.designator.as_str()), (2, "U?"));
        assert_eq!(a.footprints, ["SOIC-8"]);
        assert_eq!(a.shapes.len(), 2);
        let out = a.pins.iter().find(|p| p.number == "1").unwrap();
        assert_eq!((out.base, out.hot()), ([200.0, 0.0], [300.0, 0.0]));
        assert!(!out.show_name && out.kind == PinKind::Output);
        let inv = a.pins.iter().find(|p| p.number == "3").unwrap();
        assert!(inv.dot && inv.name == "I\\N\\");
        assert_eq!(inv.hot(), [-300.0, 100.0]);
        let vp = a.pins.iter().find(|p| p.number == "8").unwrap();
        assert_eq!((vp.part, vp.hot(), vp.orient), (2, [0.0, 300.0], 1));
        let b = &v[1];
        assert_eq!((b.name.as_str(), b.comment.as_str()), ("OPB", "OPB"));
        assert_eq!((b.pins.len(), b.params[0].value.as_str()), (3, "ACME"));
        assert_eq!(b.footprints, ["SOIC-8"]);
    }

    #[test]
    fn a_symbol_extends_one_of_another_file() {
        let one = r#"(kicad_symbol_lib (symbol "OPC" (extends "OPA")))"#;
        let v = read(one, &|n| (n == "OPA").then(|| LIB.to_string())).unwrap();
        assert_eq!((v.len(), v[0].pins.len()), (1, 3));
        assert!(read(one, &|_| None).unwrap().is_empty());
    }
}
