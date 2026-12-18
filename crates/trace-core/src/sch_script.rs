//! Scripted schematic changes (an ECO list), run on a Trace schematic:
//! one command a line, `#` starts a comment.
//!
//! - `dni REF...`: mark parts not fitted (value "DNI", as Altium sheets
//!   often show it).
//! - `value REF TEXT`: set a part's value.
//! - `footprint REF... | NAME`: set parts' footprints (their PCB model).
//! - `symbol REF... | LIKE`: draw parts with part LIKE's symbol (a
//!   capacitor drawn as an inductor redrawn as a capacitor), turned and
//!   moved so each pin keeps its place: wires and nets stay.
//! - `unpin REF... | N,N...`: take unused pins off parts (a 6-pin
//!   symbol for a 4-pin part), with the wires, labels and No-ERC crosses
//!   on them; an error if one is wired to another pin.
//! - `delete REF...`: take parts off their sheets, with the wires, labels
//!   and power ports that only they used.
//! - `copy SHEET DX DY OLD=NEW... [nets OLD=NEW...]`: copy parts (with
//!   their own wires and labels) DX, DY mil away under new designators,
//!   renaming the labels' nets; `A*=B*` renames a prefix.
//! - `text SHEET OLD | NEW`: change free text on a sheet (notes, titles).
//! - `tidy REF...` or `tidy *` (every part, and ports): widen crowded
//!   symbols, longer pins, stacked pins drawn once; one- and two-pin parts
//!   lose their pin names and numbers; ports fit their names (`sch_tidy`).
//! - `movetext SHEET DX DY | TEXT`: move free texts reading TEXT.
//! - `attach REF...` or `attach *`: wire resistors, capacitors and
//!   inductors joined to an IC pin only by a label beside that pin, where
//!   there is room (`sch_attach`).
//!
//! - `redraw SHEET...` or `redraw *`: each IC with its resistors,
//!   capacitors and inductors wired straight to its pins, packed on the
//!   sheet (`sch_redraw`; a sheet whose nets would change is left alone).
//!
//! Styling (`sch_style`; no part, wire or net changes):
//! - `title SHEET | TEXT`: large dark red title at the sheet's top left.
//! - `heading SHEET X Y | TEXT`: a dark red section heading.
//! - `note SHEET X Y SIZE RRGGBB [bold] | TEXT`: free text.
//! - `titleblock | Project=..; Number=..; Rev=..; Drawn=..; Engineer=..;
//!   Date=..; Company=..`: every sheet's title block, with its title,
//!   file, paper size and page number.
//! - `newsheet FILE SIZE [at N] | TITLE`: a new drawn sheet (SIZE A4, A3,
//!   B, C, A2, A1, D or WxH mil), placed N-th (1 first).
//! - `box SHEET X0 Y0 X1 Y1 [RRGGBB] | TEXT` (`\n` breaks lines),
//!   `line` / `arrow SHEET WIDTH RRGGBB X Y X Y...`,
//!   `row SHEET X Y W1,W2,... [H] [header] | CELL | CELL...`: drawing.
//!
//! Building (`sch_build`): `part REF SHEET X Y [r90] | R|C|L|D|REF|box
//! PINS [VALUE]`, `wire SHEET X Y X Y...`, `label SHEET X Y | NET`, `net
//! NET REF.PIN...`.

use crate::sch_select::SchSel;
use crate::{SchFile, Sheet};
use std::collections::{HashMap, HashSet};

/// The parts named `des` on a sheet (every gate).
fn find(s: &Sheet, des: &str) -> Vec<usize> {
    s.drawing
        .parts
        .iter()
        .enumerate()
        .filter(|(_, p)| p.designator == des)
        .map(|(i, _)| i)
        .collect()
}

fn on_seg(p: crate::schematic::Pt, a: crate::schematic::Pt, b: crate::schematic::Pt) -> bool {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
    };
    (a[0] + t * dx - p[0]).hypot(a[1] + t * dy - p[1]) < 0.5
}

/// The parts, and the wires and tags drawn on their pins that reach no
/// other part's pin (followed along the wires, not joined by name).
fn with_own_nets(s: &Sheet, parts: &HashSet<usize>) -> SchSel {
    let mut sel = islands(s, |q| parts.contains(&(q.part as usize))).0;
    sel.parts = parts.iter().copied().collect();
    finish(sel)
}

/// The wires, tags and No-ERC crosses on the pins `own` picks that reach
/// no other pin, and the numbers of the picked pins that do reach one.
fn islands(s: &Sheet, own: impl Fn(&crate::schematic::SchPin) -> bool) -> (SchSel, Vec<String>) {
    let d = &s.drawing;
    let touches = |w: &[crate::schematic::Pt], p: crate::schematic::Pt| {
        w.windows(2).any(|ab| on_seg(p, ab[0], ab[1])) || w.first() == Some(&p)
    };
    let mut sel = SchSel::default();
    let mut reached = Vec::new();
    for pin in d.pins.iter().filter(|q| own(q)) {
        // The island of wires from this pin.
        let mut pts = vec![pin.at];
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
        let on =
            |p: crate::schematic::Pt| p == pin.at || wires.iter().any(|&i| touches(&d.wires[i], p));
        let foreign = d.pins.iter().any(|q| !own(q) && on(q.at));
        if foreign {
            reached.push(pin.number.clone());
            continue;
        }
        for (t, tag) in d.tags.iter().enumerate() {
            if tag.at.iter().any(|&p| on(p)) {
                sel.tags.push(t);
            }
        }
        for (k, &p) in d.no_erc.iter().enumerate() {
            if on(p) {
                sel.no_erc.push(k);
            }
        }
        sel.wires.extend(wires);
    }
    (finish(sel), reached)
}

fn finish(mut sel: SchSel) -> SchSel {
    sel.parts.sort_unstable();
    sel.wires.sort_unstable();
    sel.wires.dedup();
    sel.tags.sort_unstable();
    sel.tags.dedup();
    sel
}

/// A part's drawing to copy onto others (`symbol REF... | LIKE`).
struct Template {
    shapes: Vec<crate::schematic::SchShape>,
    /// (number, connection end, body end).
    pins: Vec<(String, crate::schematic::Pt, crate::schematic::Pt)>,
    min: crate::schematic::Pt,
    max: crate::schematic::Pt,
    library_ref: String,
}

fn template(file: &SchFile, des: &str) -> Option<Template> {
    for sv in &file.sheets {
        let s = &sv.sheet;
        if let Some(&i) = find(s, des).first() {
            let d = &s.drawing;
            let part = &d.parts[i];
            return Some(Template {
                shapes: d
                    .shapes
                    .iter()
                    .filter(|sh| sh.part == Some(i as u32))
                    .cloned()
                    .collect(),
                pins: d
                    .pins
                    .iter()
                    .filter(|p| p.part == i as u32)
                    .map(|p| (p.number.clone(), p.at, p.base))
                    .collect(),
                min: part.min,
                max: part.max,
                library_ref: s
                    .symbols
                    .get(part.symbol)
                    .map(|y| y.library_ref.clone())
                    .unwrap_or_default(),
            });
        }
    }
    None
}

/// Redraws part `i` with the template's body and pins, turned and moved
/// so each pin's connection end lands on the part's own pin of the same
/// number: wires and nets stay as they are. Its texts stay.
fn restyle(s: &mut Sheet, i: usize, t: &Template) -> Result<(), String> {
    use crate::schematic::{Pt, SchGeom};
    let d = &mut s.drawing;
    let own: Vec<(String, Pt)> = d
        .pins
        .iter()
        .filter(|p| p.part == i as u32)
        .map(|p| (p.number.clone(), p.at))
        .collect();
    let mut nums: Vec<&str> = own.iter().map(|p| p.0.as_str()).collect();
    let mut tnums: Vec<&str> = t.pins.iter().map(|p| p.0.as_str()).collect();
    nums.sort_unstable();
    tnums.sort_unstable();
    if nums != tnums || own.len() < 2 {
        return Err(format!(
            "pins {nums:?} differ from the template's {tnums:?}"
        ));
    }
    let tat = |n: &str| t.pins.iter().find(|p| p.0 == n).map(|p| p.1).unwrap();
    let (a0, b0) = (tat(&own[0].0), own[0].1);
    let (a1, b1) = (tat(&own[1].0), own[1].1);
    let ang = |v: Pt| v[1].atan2(v[0]);
    let turn = ang([b1[0] - b0[0], b1[1] - b0[1]]) - ang([a1[0] - a0[0], a1[1] - a0[1]]);
    let q = ((turn / std::f64::consts::FRAC_PI_2).round() as i64).rem_euclid(4);
    let (c, sn) = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)][q as usize];
    let map = |p: Pt| -> Pt {
        let (x, y) = (p[0] - a0[0], p[1] - a0[1]);
        [b0[0] + c * x - sn * y, b0[1] + sn * x + c * y]
    };
    // Every pin must land on its own place (same spacing, no mirror).
    for (n, at) in &own {
        let m = map(tat(n));
        if (m[0] - at[0]).hypot(m[1] - at[1]) > 0.5 {
            return Err(format!(
                "pin {n} would move: the template's pins are spaced or turned differently"
            ));
        }
    }
    d.shapes.retain(|sh| sh.part != Some(i as u32));
    for sh in &t.shapes {
        let mut sh = sh.clone();
        sh.part = Some(i as u32);
        sh.geom = match sh.geom {
            SchGeom::Line(v) => SchGeom::Line(v.into_iter().map(map).collect()),
            SchGeom::Poly(v) => SchGeom::Poly(v.into_iter().map(map).collect()),
            SchGeom::Rect { min, max, r } => {
                let (lo, hi) = (map(min), map(max));
                SchGeom::Rect {
                    min: [lo[0].min(hi[0]), lo[1].min(hi[1])],
                    max: [lo[0].max(hi[0]), lo[1].max(hi[1])],
                    r: if q % 2 == 1 { [r[1], r[0]] } else { r },
                }
            }
            SchGeom::Arc {
                c: ac,
                r,
                start,
                end,
            } => {
                let deg = 90.0 * q as f64;
                SchGeom::Arc {
                    c: map(ac),
                    r: if q % 2 == 1 { [r[1], r[0]] } else { r },
                    start: start + deg,
                    end: end + deg,
                }
            }
        };
        d.shapes.push(sh);
    }
    let tbase = |n: &str| t.pins.iter().find(|p| p.0 == n).map(|p| p.2).unwrap();
    for p in d.pins.iter_mut().filter(|p| p.part == i as u32) {
        p.base = map(tbase(&p.number));
    }
    let (p, q2) = (map(t.min), map(t.max));
    let part = &mut d.parts[i];
    part.min = [p[0].min(q2[0]), p[1].min(q2[1])];
    part.max = [p[0].max(q2[0]), p[1].max(q2[1])];
    if let Some(y) = s.symbols.get_mut(s.drawing.parts[i].symbol) {
        y.library_ref = t.library_ref.clone();
    }
    Ok(())
}

/// Takes part `i`'s drawn stubs, names and numbers of the pins numbered
/// `nums` off the sheet: lines along a pin, and texts reading its number
/// or name within 150 mil of it.
fn unpin_graphics(d: &mut crate::schematic::Drawing, i: usize, nums: &[&str]) {
    use crate::schematic::SchGeom;
    let gone: Vec<_> = d
        .pins
        .iter()
        .filter(|q| q.part == i as u32 && nums.contains(&q.number.as_str()))
        .cloned()
        .collect();
    let along = |p: crate::schematic::Pt, q: &crate::schematic::SchPin| on_seg(p, q.at, q.base);
    let near = |p: crate::schematic::Pt, q: &crate::schematic::SchPin| {
        let (dx, dy) = (q.base[0] - q.at[0], q.base[1] - q.at[1]);
        let l2 = (dx * dx + dy * dy).max(1e-9);
        let t = (((p[0] - q.at[0]) * dx + (p[1] - q.at[1]) * dy) / l2).clamp(0.0, 1.0);
        (q.at[0] + t * dx - p[0]).hypot(q.at[1] + t * dy - p[1]) < 150.0
    };
    d.shapes.retain(|sh| {
        sh.part != Some(i as u32)
            || !matches!(&sh.geom, SchGeom::Line(v)
                if v.len() == 2 && gone.iter().any(|q| v.iter().all(|&p| along(p, q))))
    });
    d.texts.retain(|t| {
        t.part != Some(i as u32)
            || !gone
                .iter()
                .any(|q| (t.text == q.number || t.text == q.name) && near(t.at, q))
    });
}

/// `name` renamed by the first rule that fits (`A*=B*` for a prefix).
fn renamed(rules: &[(String, String)], name: &str) -> Option<String> {
    rules
        .iter()
        .find_map(|(a, b)| match (a.strip_suffix('*'), b.strip_suffix('*')) {
            (Some(pa), Some(pb)) => name.strip_prefix(pa).map(|rest| format!("{pb}{rest}")),
            _ => (a == name).then(|| b.clone()),
        })
}

/// Runs the script on `file`; returns one line per change made.
pub fn run(file: &mut SchFile, script: &str) -> Result<Vec<String>, String> {
    let mut log = Vec::new();
    for (ln, raw) in script.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        let w: Vec<&str> = line.split_whitespace().collect();
        let Some((&cmd, args)) = w.split_first() else {
            continue;
        };
        let at = |e: String| format!("line {}: {e}", ln + 1);
        match cmd {
            "dni" | "value" => {
                let (refs, val) = if cmd == "dni" {
                    (args.to_vec(), "DNI".to_string())
                } else {
                    let (r, v) = args
                        .split_first()
                        .ok_or_else(|| at("value REF TEXT".into()))?;
                    (vec![*r], v.join(" "))
                };
                for r in refs {
                    let mut hit = false;
                    for sv in file.sheets.iter_mut() {
                        for i in find(&sv.sheet, r) {
                            sv.sheet.set_value(i, &val);
                            hit = true;
                        }
                    }
                    if !hit {
                        return Err(at(format!("no part {r}")));
                    }
                    log.push(format!("{r}: value {val}"));
                }
            }
            "footprint" => {
                let (refs, name) = line[cmd.len()..]
                    .split_once('|')
                    .map(|(r, n)| (r.split_whitespace().collect::<Vec<_>>(), n.trim()))
                    .filter(|(r, n)| !r.is_empty() && !n.is_empty())
                    .ok_or_else(|| at("footprint REF... | NAME".into()))?;
                for r in refs {
                    let mut hit = false;
                    for sv in file.sheets.iter_mut() {
                        let sh = &mut sv.sheet;
                        for i in find(sh, r) {
                            let k = sh.drawing.parts[i].symbol;
                            if let Some(sym) = sh.symbols.get_mut(k) {
                                sym.footprint = name.to_string();
                                hit = true;
                            }
                        }
                    }
                    if !hit {
                        return Err(at(format!("no part {r}")));
                    }
                    log.push(format!("{r}: footprint {name}"));
                }
            }
            "symbol" => {
                let (refs, like) = line[cmd.len()..]
                    .split_once('|')
                    .map(|(r, n)| (r.split_whitespace().collect::<Vec<_>>(), n.trim()))
                    .filter(|(r, n)| !r.is_empty() && !n.is_empty())
                    .ok_or_else(|| at("symbol REF... | LIKE".into()))?;
                let tpl = template(file, like).ok_or_else(|| at(format!("no part {like}")))?;
                for r in refs {
                    let mut hit = false;
                    for sv in file.sheets.iter_mut() {
                        for i in find(&sv.sheet, r) {
                            restyle(&mut sv.sheet, i, &tpl).map_err(|e| at(format!("{r}: {e}")))?;
                            hit = true;
                        }
                    }
                    if !hit {
                        return Err(at(format!("no part {r}")));
                    }
                    log.push(format!("{r}: drawn as {like}"));
                }
            }
            "unpin" => {
                let (refs, nums) = line[cmd.len()..]
                    .split_once('|')
                    .map(|(r, n)| {
                        (
                            r.split_whitespace().collect::<Vec<_>>(),
                            n.split([',', ' '])
                                .filter(|t| !t.is_empty())
                                .collect::<Vec<_>>(),
                        )
                    })
                    .filter(|(r, n)| !r.is_empty() && !n.is_empty())
                    .ok_or_else(|| at("unpin REF... | N,N...".into()))?;
                for r in refs {
                    let mut hit = false;
                    for sv in file.sheets.iter_mut() {
                        for i in find(&sv.sheet, r) {
                            let pick = |q: &crate::schematic::SchPin| {
                                q.part == i as u32 && nums.contains(&q.number.as_str())
                            };
                            let found = sv.sheet.drawing.pins.iter().filter(|q| pick(q)).count();
                            if found == 0 {
                                continue;
                            }
                            hit = true;
                            let (sel, reached) = islands(&sv.sheet, pick);
                            if !reached.is_empty() {
                                return Err(at(format!(
                                    "{r}: pin {} is wired to another pin",
                                    reached.join(",")
                                )));
                            }
                            let (w, t) = (sel.wires.len(), sel.tags.len() + sel.no_erc.len());
                            sv.sheet.drawing.delete_sel(&sel);
                            unpin_graphics(&mut sv.sheet.drawing, i, &nums);
                            sv.sheet.drawing.pins.retain(|q| !pick(q));
                            log.push(format!(
                                "{r}: {found} pins off ({w} wires, {t} labels and crosses)"
                            ));
                        }
                    }
                    if !hit {
                        return Err(at(format!("{r}: no such part or pins")));
                    }
                }
            }
            "delete" => {
                let mut left: HashSet<&str> = args.iter().copied().collect();
                for sv in file.sheets.iter_mut() {
                    let mut parts = HashSet::new();
                    for r in args {
                        let f = find(&sv.sheet, r);
                        if !f.is_empty() {
                            left.remove(r);
                            parts.extend(f);
                        }
                    }
                    if parts.is_empty() {
                        continue;
                    }
                    let sel = with_own_nets(&sv.sheet, &parts);
                    log.push(format!(
                        "deleted {} from {} with {} wires and {} labels",
                        args.iter()
                            .filter(|r| !find(&sv.sheet, r).is_empty())
                            .copied()
                            .collect::<Vec<_>>()
                            .join(" "),
                        sv.file,
                        sel.wires.len(),
                        sel.tags.len()
                    ));
                    sv.sheet.drawing.delete_sel(&sel);
                    // Their symbol entries go; the others move down.
                    let mut new_at = Vec::new();
                    let mut n = 0;
                    for y in &sv.sheet.symbols {
                        let gone = args.contains(&y.designator.as_str());
                        new_at.push((!gone).then_some(n));
                        n += usize::from(!gone);
                    }
                    sv.sheet
                        .symbols
                        .retain(|y| !args.contains(&y.designator.as_str()));
                    for p in sv.sheet.drawing.parts.iter_mut() {
                        p.symbol = new_at.get(p.symbol).copied().flatten().unwrap_or(0);
                    }
                }
                if let Some(r) = left.iter().next() {
                    return Err(at(format!("no part {r}")));
                }
            }
            "copy" => {
                let [sheet, dx, dy, rest @ ..] = args else {
                    return Err(at("copy SHEET DX DY OLD=NEW... [nets OLD=NEW...]".into()));
                };
                let num = |s: &str| {
                    s.parse::<f64>()
                        .map_err(|_| at(format!("{s}: not a number")))
                };
                let d = [num(dx)?, num(dy)?];
                let split = rest.iter().position(|&t| t == "nets").unwrap_or(rest.len());
                let pair = |t: &&str| {
                    t.split_once('=')
                        .map(|(a, b)| (a.to_string(), b.to_string()))
                        .ok_or_else(|| at(format!("{t}: expected OLD=NEW")))
                };
                let names: Vec<(String, String)> =
                    rest[..split].iter().map(pair).collect::<Result<_, _>>()?;
                let nets: Vec<(String, String)> = rest[(split + 1).min(rest.len())..]
                    .iter()
                    .map(pair)
                    .collect::<Result<_, _>>()?;
                let sv = file
                    .sheets
                    .iter_mut()
                    .find(|s| s.file.eq_ignore_ascii_case(sheet))
                    .ok_or_else(|| at(format!("no sheet {sheet}")))?;
                let mut parts = HashSet::new();
                for (old, _) in &names {
                    let f = find(&sv.sheet, old);
                    if f.is_empty() {
                        return Err(at(format!("no part {old} on {sheet}")));
                    }
                    parts.extend(f);
                }
                let sel = with_own_nets(&sv.sheet, &parts);
                let clip = sv.sheet.clip(&sel);
                let map: HashMap<String, String> = names.iter().cloned().collect();
                let got = sv.sheet.paste_clip(&clip, d, &map);
                let mut moved = 0;
                for &t in &got.tags {
                    let old = sv.sheet.drawing.tags[t].text.clone();
                    if let Some(n) = renamed(&nets, &old) {
                        sv.sheet.drawing.rename_tag(t, &n);
                        moved += 1;
                    }
                }
                sv.sheet.drawing.connect();
                log.push(format!(
                    "copied {} parts on {} ({} labels renamed)",
                    names.len(),
                    sv.file,
                    moved
                ));
            }
            "tidy" => {
                let all = args.contains(&"*");
                let (mut n, mut ports) = (0, 0);
                for sv in file.sheets.iter_mut() {
                    let d = &mut sv.sheet.drawing;
                    for i in 0..d.parts.len() {
                        let pins = d.pins.iter().filter(|p| p.part == i as u32).count();
                        let named = args.contains(&d.parts[i].designator.as_str());
                        if !(named || all) {
                            continue;
                        }
                        // Discretes lose their pin texts; boxes are redrawn,
                        // and a small part that is no box (a transistor) is
                        // quietened.
                        let done = if pins <= 2 {
                            crate::sch_tidy::quiet_part(d, i, 2)
                        } else {
                            crate::sch_tidy::tidy_part(d, i) || crate::sch_tidy::quiet_part(d, i, 8)
                        };
                        n += usize::from(done);
                    }
                    if all {
                        ports += crate::sch_tidy::widen_ports(d);
                        n += crate::sch_tidy::unclash(d);
                    }
                }
                log.push(format!("{n} symbols tidied, {ports} ports widened"));
            }
            "attach" => {
                let only: Vec<&str> = args.iter().copied().filter(|a| *a != "*").collect();
                let mut n = 0;
                for sv in file.sheets.iter_mut() {
                    n += crate::sch_attach::attach(&mut sv.sheet.drawing, &only);
                }
                log.push(format!("{n} parts wired to their pins"));
            }
            "movetext" => {
                let rest = line.split_once('|').map(|x| x.1.trim()).unwrap_or("");
                let [sheet, dx, dy, ..] = args else {
                    return Err(at("movetext SHEET DX DY | TEXT".into()));
                };
                let num = |s: &str| {
                    s.parse::<f64>()
                        .map_err(|_| at(format!("{s}: not a number")))
                };
                let d = [num(dx)?, num(dy)?];
                let sv = file
                    .sheets
                    .iter_mut()
                    .find(|s| s.file.eq_ignore_ascii_case(sheet))
                    .ok_or_else(|| at(format!("no sheet {sheet}")))?;
                let mut n = 0;
                for t in sv
                    .sheet
                    .drawing
                    .texts
                    .iter_mut()
                    .filter(|t| t.part.is_none() && t.text == rest)
                {
                    t.at = [t.at[0] + d[0], t.at[1] + d[1]];
                    n += 1;
                }
                if n == 0 {
                    return Err(at(format!("no text {rest:?} on {sheet}")));
                }
                log.push(format!("{}: {n} texts moved", sv.file));
            }
            "text" => {
                let rest = line.splitn(3, char::is_whitespace).nth(2).unwrap_or("");
                let (sheet, (old, new)) = args
                    .first()
                    .zip(rest.split_once('|'))
                    .ok_or_else(|| at("text SHEET OLD | NEW".into()))?;
                let (old, new) = (old.trim(), new.trim());
                let sv = file
                    .sheets
                    .iter_mut()
                    .find(|s| s.file.eq_ignore_ascii_case(sheet))
                    .ok_or_else(|| at(format!("no sheet {sheet}")))?;
                let mut n = 0;
                for t in sv
                    .sheet
                    .drawing
                    .texts
                    .iter_mut()
                    .filter(|t| t.part.is_none())
                {
                    if t.text.contains(old) {
                        t.text = t.text.replace(old, new);
                        n += 1;
                    }
                }
                if n == 0 {
                    return Err(at(format!("no text {old:?} on {sheet}")));
                }
                log.push(format!("{}: {n} texts changed", sv.file));
            }
            "title" | "heading" | "note" | "box" | "line" | "arrow" | "row" => {
                let rest = line.split_once('|').map(|x| x.1.trim()).unwrap_or("");
                let head: Vec<&str> = line
                    .split('|')
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .skip(1)
                    .collect();
                let (sheet, nums) = head
                    .split_first()
                    .ok_or_else(|| at(format!("{cmd} SHEET ...")))?;
                let sv = file
                    .sheets
                    .iter_mut()
                    .find(|s| s.file.eq_ignore_ascii_case(sheet))
                    .ok_or_else(|| at(format!("no sheet {sheet}")))?;
                let d = &mut sv.sheet.drawing;
                let num = |k: usize| -> Result<f64, String> {
                    nums.get(k)
                        .and_then(|v| v.parse::<f64>().ok())
                        .ok_or_else(|| at(format!("{cmd}: number {} missing", k + 1)))
                };
                let rgb = |k: usize| -> Result<crate::schematic::Rgb, String> {
                    nums.get(k)
                        .and_then(|v| crate::sch_style::parse_rgb(v))
                        .ok_or_else(|| at(format!("{cmd}: colour RRGGBB expected")))
                };
                use crate::sch_style as st;
                match cmd {
                    "title" => st::set_title(d, rest),
                    "heading" => st::heading(d, [num(0)?, num(1)?], rest),
                    "note" => st::note(
                        d,
                        [num(0)?, num(1)?],
                        num(2)?,
                        rgb(3)?,
                        nums.get(4) == Some(&"bold"),
                        rest,
                    ),
                    "box" => st::block(
                        d,
                        [num(0)?, num(1)?],
                        [num(2)?, num(3)?],
                        nums.get(4).and_then(|v| st::parse_rgb(v)),
                        rest,
                    ),
                    "line" | "arrow" => {
                        let mut pts = Vec::new();
                        let mut k = 2;
                        while k + 1 < nums.len() {
                            pts.push([num(k)?, num(k + 1)?]);
                            k += 2;
                        }
                        st::line(d, pts, num(0)?, rgb(1)?, cmd == "arrow");
                    }
                    _ => {
                        let widths: Vec<f64> = nums
                            .get(2)
                            .unwrap_or(&"")
                            .split(',')
                            .filter_map(|v| v.parse().ok())
                            .collect();
                        let h = nums.get(3).and_then(|v| v.parse().ok()).unwrap_or(150.0);
                        let cells: Vec<&str> = rest.split('|').collect();
                        let header = nums.contains(&"header");
                        st::row(d, [num(0)?, num(1)?], &widths, h, &cells, header);
                    }
                }
                log.push(format!("{}: {cmd}", sv.file));
            }
            "redraw" => {
                let all = args.contains(&"*");
                let mut n = 0;
                for sv in file.sheets.iter_mut() {
                    if !(all || args.iter().any(|a| sv.file.eq_ignore_ascii_case(a))) {
                        continue;
                    }
                    match crate::sch_redraw::redraw(&mut sv.sheet.drawing) {
                        Ok(k) => {
                            n += 1;
                            crate::sch_tidy::unclash(&mut sv.sheet.drawing);
                            log.push(format!("{}: {k} circuits", sv.file));
                        }
                        Err(e) => log.push(format!("{}: {e}", sv.file)),
                    }
                }
                if n == 0 && !all {
                    return Err(at("redraw: no sheet redrawn".into()));
                }
            }
            "titleblock" => {
                let rest = line.split_once('|').map(|x| x.1).unwrap_or("");
                let fields: Vec<(String, String)> = rest
                    .split(';')
                    .filter_map(|kv| kv.split_once('='))
                    .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                    .collect();
                let pages = file.sheets.len();
                for (i, sv) in file.sheets.iter_mut().enumerate() {
                    crate::sch_style::title_block(
                        &mut sv.sheet.drawing,
                        &fields,
                        &sv.file,
                        i + 1,
                        pages,
                    );
                }
                log.push(format!("{pages} title blocks"));
            }
            "newsheet" => {
                let rest = line.split_once('|').map(|x| x.1.trim()).unwrap_or("");
                let name = args
                    .first()
                    .ok_or_else(|| at("newsheet FILE SIZE [at N] | TITLE".into()))?;
                if file
                    .sheets
                    .iter()
                    .any(|s| s.file.eq_ignore_ascii_case(name))
                {
                    return Err(at(format!("sheet {name} is there already")));
                }
                let size = match args.get(1).copied().unwrap_or("A3") {
                    "A4" => [11693.0, 8268.0],
                    "A3" => [16535.0, 11693.0],
                    "A2" => [23386.0, 16535.0],
                    "A1" => [33110.0, 23386.0],
                    "A" => [11000.0, 8500.0],
                    "B" => [17000.0, 11000.0],
                    "C" => [22000.0, 17000.0],
                    "D" => [34000.0, 22000.0],
                    o => {
                        let v: Vec<f64> = o.split('x').filter_map(|x| x.parse().ok()).collect();
                        match v.as_slice() {
                            [w, h] => [*w, *h],
                            _ => return Err(at(format!("size {o}?"))),
                        }
                    }
                };
                let pos = match (args.get(2), args.get(3)) {
                    (Some(&"at"), Some(n)) => {
                        n.parse::<usize>()
                            .map_err(|_| at(format!("at {n}?")))?
                            .clamp(1, file.sheets.len() + 1)
                            - 1
                    }
                    _ => file.sheets.len(),
                };
                let mut d = crate::sch_style::new_sheet(size);
                if !rest.is_empty() {
                    crate::sch_style::set_title(&mut d, rest);
                }
                let sheet = Sheet {
                    name: name.trim_end_matches(".SchDoc").to_string(),
                    drawing: d,
                    ..Default::default()
                };
                file.sheets.insert(
                    pos,
                    crate::schematic::SavedSheet {
                        file: name.to_string(),
                        sheet,
                        ..Default::default()
                    },
                );
                log.push(format!("{name}: new sheet, page {}", pos + 1));
            }
            o => match crate::sch_build::command(file, o, line) {
                Some(r) => log.push(r.map_err(at)?),
                None => return Err(at(format!("unknown command {o}"))),
            },
        }
    }
    Ok(log)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_rename() {
        let r = vec![
            ("1P0V_IN".to_string(), "1P0V_JESD_IN".to_string()),
            ("1P0V_*".to_string(), "1P0VJ_*".to_string()),
        ];
        assert_eq!(renamed(&r, "1P0V_IN").as_deref(), Some("1P0V_JESD_IN"));
        assert_eq!(renamed(&r, "1P0V_EN").as_deref(), Some("1P0VJ_EN"));
        assert_eq!(renamed(&r, "GND"), None);
    }

    #[test]
    fn unpin_takes_lone_pins_and_their_labels() {
        use crate::schematic::*;
        let pin = |part: u32, n: &str, at: Pt, base: Pt| SchPin {
            at,
            base,
            part,
            name: format!("P{n}"),
            number: n.into(),
            ..Default::default()
        };
        let text = |s: &str, at: Pt| SchText {
            at,
            text: s.into(),
            size: 50.0,
            color: [0; 3],
            rot: 0,
            just: 0,
            bold: false,
            italic: false,
            wrap: None,
            part: Some(0),
        };
        let mut d = Drawing {
            parts: vec![
                SchPart {
                    designator: "T1".into(),
                    ..Default::default()
                },
                SchPart {
                    designator: "R1".into(),
                    ..Default::default()
                },
            ],
            // T1: pin 1 wired to R1, pin 2 to a lone label, pin 3 bare.
            pins: vec![
                pin(0, "1", [0.0, 0.0], [100.0, 0.0]),
                pin(0, "2", [0.0, -100.0], [100.0, -100.0]),
                pin(0, "3", [0.0, -200.0], [100.0, -200.0]),
                pin(1, "1", [-300.0, 0.0], [-200.0, 0.0]),
            ],
            wires: vec![
                vec![[0.0, 0.0], [-300.0, 0.0]],
                vec![[0.0, -100.0], [-150.0, -100.0]],
            ],
            tags: vec![NetTag {
                at: vec![[-150.0, -100.0]],
                text: "RFGND".into(),
                kind: TagKind::Label,
                graphic: None,
                params: Vec::new(),
            }],
            shapes: vec![SchShape {
                geom: SchGeom::Line(vec![[0.0, -100.0], [100.0, -100.0]]),
                width: 0.0,
                stroke: None,
                fill: None,
                dashed: false,
                part: Some(0),
                wire: None,
                tag: None,
            }],
            texts: vec![
                text("2", [40.0, -90.0]),
                text("P2", [120.0, -120.0]),
                text("1", [40.0, 10.0]),
            ],
            ..Default::default()
        };
        d.no_erc.push([0.0, -200.0]);
        let mut f = SchFile::default();
        f.sheets.push(crate::schematic::SavedSheet {
            file: "a.SchDoc".into(),
            sheet: Sheet {
                drawing: d,
                ..Default::default()
            },
            ..Default::default()
        });
        assert!(
            run(&mut f.clone(), "unpin T1 | 1").is_err(),
            "pin 1 is wired to R1"
        );
        run(&mut f, "unpin T1 | 2,3").unwrap();
        let d = &f.sheets[0].sheet.drawing;
        let nums: Vec<_> = d.pins.iter().map(|p| (p.part, p.number.as_str())).collect();
        assert_eq!(nums, [(0, "1"), (1, "1")]);
        assert_eq!(d.wires.len(), 1);
        assert!(d.tags.is_empty() && d.no_erc.is_empty() && d.shapes.is_empty());
        let texts: Vec<_> = d.texts.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, ["1"]);
    }
}
