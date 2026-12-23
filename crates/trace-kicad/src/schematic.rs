//! `.kicad_sch` schematics (KiCad 6 and later). The sheets of a project
//! come as one Trace schematic. A file that several sheet symbols use is
//! copied for each, since KiCad numbers the parts of each place by itself.
//!
//! Global labels and power symbols become power ports, which join every
//! sheet; hierarchical labels become ports, joined to sheet entries.

use crate::geom::{bezier, Bow, P};
use crate::sexp::{Node, Reader};
use crate::symbol::{barred, draw, pin_kind};
use crate::Error;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use trace_altium::SchLibFile;
use trace_core::sch_edit::Xf;
use trace_core::sch_select::SchSel;
use trace_core::sch_sheet::{SheetSymbol, SymbolEntry};
use trace_core::schematic::*;
use trace_core::symbol::SymbolDef;
use trace_core::{sch_style, SavedSheet, SchFile};

pub enum Fail {
    Error(Error),
    Why(String),
}

impl From<String> for Fail {
    fn from(s: String) -> Fail {
        Fail::Why(s)
    }
}

/// Sheets below sheets go no deeper, and there are no more of them.
const DEEPEST: usize = 32;
const MOST: usize = 2000;

const NOTE: Rgb = [0, 0, 128];
const WIRE: Rgb = [0, 0, 128];
const LABEL: Rgb = [128, 0, 0];

fn mil(v: f64) -> f64 {
    (v / 0.0254 * 1000.0).round() / 1000.0
}

/// One use of a sheet's file.
struct Use {
    path: PathBuf,
    /// The file name Trace knows it by.
    name: String,
    /// KiCad's path of sheet ids to it.
    ids: String,
    depth: usize,
}

pub fn read(
    root: &Path,
    text_of: &dyn Fn(&Path) -> Result<String, Error>,
) -> Result<SchFile, Fail> {
    let mut texts: HashMap<PathBuf, String> = HashMap::new();
    let mut names: HashSet<String> = HashSet::new();
    let mut todo = vec![Use {
        path: root.to_path_buf(),
        name: free_name(&mut names, root, ""),
        ids: String::new(),
        depth: 0,
    }];
    let mut out = SchFile {
        version: env!("CARGO_PKG_VERSION").into(),
        scope: trace_core::hier::Scope::Hierarchical,
        ..Default::default()
    };
    let mut old: HashMap<String, (String, u32)> = HashMap::new();
    let mut alias = project_aliases(root, text_of);
    while let Some(mut u) = todo.pop() {
        if !texts.contains_key(&u.path) {
            match text_of(&u.path) {
                Ok(t) => {
                    texts.insert(u.path.clone(), t);
                }
                // A sheet that is not there leaves its symbol pointing at
                // nothing, as in KiCad.
                Err(_) if u.depth > 0 => continue,
                Err(e) => return Err(Fail::Error(e)),
            }
        }
        let text = &texts[&u.path];
        if text.trim_start().starts_with("EESchema") {
            return Err(Fail::Why(
                "this schematic is of KiCad 5 or older; save it once with a newer KiCad".into(),
            ));
        }
        let top = Reader::whole(text, &["kicad_sch"])?;
        if u.depth == 0 {
            u.ids = format!("/{}", top.string("uuid").unwrap_or_default());
            old = old_instances(&top, &u.ids);
        }
        let mut below = Vec::new();
        for a in top.all("bus_alias") {
            let m = a.get("members").map(|m| texts_of(m));
            let m = m.unwrap_or_default().iter().map(|m| barred(m)).collect();
            alias.insert(a.text(1).unwrap_or_default().into_owned(), m);
        }
        let sheet = one_sheet(&top, &u, &old, &mut |file, title, id| {
            let path = u.path.parent().unwrap_or(Path::new(".")).join(file);
            let name = free_name(&mut names, &path, title);
            if u.depth < DEEPEST && out.sheets.len() + todo.len() + below.len() < MOST {
                below.push(Use {
                    path,
                    name: name.clone(),
                    ids: format!("{}/{id}", u.ids),
                    depth: u.depth + 1,
                });
            }
            name
        });
        out.sheets.push(SavedSheet {
            file: u.name.clone(),
            sheet,
            ..Default::default()
        });
        // The first sheet symbol's sheet comes next.
        todo.extend(below.into_iter().rev());
    }
    // Names of buses that stand for others: any sheet may hold them.
    for s in &mut out.sheets {
        let d = &mut s.sheet.drawing;
        let mut any = false;
        for t in d.tags.iter_mut().filter(|t| t.text.contains(['{', '['])) {
            let full = spell(&t.text, &alias, 0);
            any |= full != t.text;
            t.text = full;
        }
        if any {
            d.connect();
        }
    }
    Ok(out)
}

fn texts_of(n: &Node) -> Vec<String> {
    let k = 1..=n.items().len() + 1;
    k.filter_map(|i| n.text(i))
        .map(|t| t.into_owned())
        .collect()
}

/// The bus aliases a project's `.kicad_pro` holds, as KiCad 9 keeps them.
fn project_aliases(
    root: &Path,
    text_of: &dyn Fn(&Path) -> Result<String, Error>,
) -> HashMap<String, Vec<String>> {
    let text = text_of(&root.with_extension("kicad_pro")).unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let list = v["schematic"]["bus_aliases"].as_object();
    let words = |v: &serde_json::Value| -> Vec<String> {
        (v.as_array().into_iter().flatten())
            .filter_map(|m| m.as_str().map(barred))
            .collect()
    };
    (list.into_iter().flatten())
        .map(|(k, v)| (k.clone(), words(v)))
        .collect()
}

/// A bus name with the aliases in its group written out.
fn spell(name: &str, alias: &HashMap<String, Vec<String>>, depth: usize) -> String {
    let Some((pre, inner)) = bus_group(name).filter(|_| depth < 8) else {
        return name.to_string();
    };
    let words: Vec<String> = inner
        .split([' ', ',', '\n', '\t'])
        .filter(|w| !w.is_empty())
        .map(|w| match alias.get(w) {
            Some(m) => {
                let all = spell(&format!("{{{}}}", m.join(" ")), alias, depth + 1);
                bus_group(&all).map_or(String::new(), |x| x.1.to_string())
            }
            None => w.to_string(),
        })
        .collect();
    format!("{pre}{{{}}}", words.join(" "))
}

/// A name no other sheet has: the file's, with the sheet symbol's after it
/// where the file is used again.
fn free_name(taken: &mut HashSet<String>, path: &Path, title: &str) -> String {
    let clean = |s: &str| -> String {
        s.trim()
            .chars()
            .map(|c| match c {
                '/' | '\\' | '|' | ':' | ' ' | '*' | '?' | '"' | '<' | '>' => '_',
                c => c,
            })
            .collect()
    };
    let stem = clean(&path.file_stem().unwrap_or_default().to_string_lossy());
    let mut name = stem.clone();
    let mut n = 1;
    while !taken.insert(name.to_ascii_uppercase()) {
        name = match (n, title.is_empty()) {
            (1, false) => format!("{stem}_{}", clean(title)),
            _ => format!("{stem}_{n}"),
        };
        n += 1;
    }
    format!("{name}.SchDoc")
}

/// KiCad 6 keeps every designator in the top sheet's file.
fn old_instances(top: &Node, root: &str) -> HashMap<String, (String, u32)> {
    let mut m = HashMap::new();
    for p in top
        .get("symbol_instances")
        .into_iter()
        .flat_map(|s| s.items())
    {
        if let (Some(at), Some(r)) = (p.text(1), p.string("reference")) {
            m.insert(
                format!("{root}{at}"),
                (r, p.value("unit").unwrap_or(1.0) as u32),
            );
        }
    }
    m
}

/// The designator and unit a symbol has in this use of its sheet.
fn instance(n: &Node, ids: &str, old: &HashMap<String, (String, u32)>) -> Option<(String, u32)> {
    let unit = n.value("unit").unwrap_or(1.0) as u32;
    for project in n.get("instances").into_iter().flat_map(|i| i.items()) {
        for p in project.all("path") {
            if p.text(1).is_some_and(|t| t == ids) {
                let u = p.value("unit").map_or(unit, |u| u as u32);
                return p.string("reference").map(|r| (r, u));
            }
        }
    }
    old.get(&format!("{ids}/{}", n.string("uuid")?)).cloned()
}

/// The paper's size in mil.
fn paper(top: &Node) -> [f64; 2] {
    let p = top.get("paper");
    let name = p.and_then(|p| p.text(1)).unwrap_or_default();
    let size = match &*name {
        "User" => p.and_then(|p| Some([p.num(2)?, p.num(3)?])),
        "A5" => Some([210.0, 148.0]),
        "A3" => Some([420.0, 297.0]),
        "A2" => Some([594.0, 420.0]),
        "A1" => Some([841.0, 594.0]),
        "A0" => Some([1189.0, 841.0]),
        "A" | "USLetter" => Some([279.4, 215.9]),
        "B" | "USLedger" => Some([431.8, 279.4]),
        "C" => Some([558.8, 431.8]),
        "D" => Some([863.6, 558.8]),
        "E" => Some([1117.6, 863.6]),
        "USLegal" => Some([355.6, 215.9]),
        _ => None,
    }
    .unwrap_or([297.0, 210.0]);
    let size = if p.is_some_and(|p| p.has("portrait")) {
        [size[1], size[0]]
    } else {
        size
    };
    size.map(mil)
}

/// What a sheet's symbols are drawn from.
struct Kit<'a> {
    defs: HashMap<String, &'a Node<'a>>,
    /// Every unit, by library name and body style.
    made: HashMap<(String, u32), Vec<LibSymbol>>,
    /// One unit, turned as placed.
    turned: HashMap<(String, u32, u32, (i64, u8)), LibSymbol>,
}

/// A symbol's turn (quarter turns counter-clockwise) and mirror (1 about
/// the x axis, 2 about the y axis).
fn turns(n: &Node) -> (i64, u8) {
    let q = n.get("at").and_then(|a| a.num(3)).unwrap_or(0.0) / 90.0;
    let m = match n.get("mirror").and_then(|m| m.text(1)).as_deref() {
        Some("x") => 1,
        Some("y") => 2,
        _ => 0,
    };
    ((q.round() as i64).rem_euclid(4), m)
}

/// The moves that make a turn and mirror, about the symbol's origin.
fn moves((q, m): (i64, u8)) -> Vec<Xf> {
    let mut v = vec![Xf::Turn([0.0, 0.0]); q as usize];
    match m {
        1 => v.push(Xf::MirrorY(0.0)),
        2 => v.push(Xf::MirrorX(0.0)),
        _ => {}
    }
    v
}

impl<'a> Kit<'a> {
    fn new(top: &'a Node<'a>) -> Kit<'a> {
        let defs = top.get("lib_symbols").into_iter().flat_map(|l| l.items());
        Kit {
            defs: defs
                .filter(|s| s.name() == "symbol")
                .map(|s| (s.text(1).unwrap_or_default().into_owned(), s))
                .collect(),
            made: HashMap::new(),
            turned: HashMap::new(),
        }
    }

    /// The library's symbol a placed one is of.
    fn def(&self, n: &Node) -> Option<(String, &'a Node<'a>)> {
        ["lib_name", "lib_id"].iter().find_map(|k| {
            let name = n.string(k)?;
            Some((name.clone(), *self.defs.get(&name)?))
        })
    }

    fn style(n: &Node) -> u32 {
        (n.value("body_style").or(n.value("convert"))).unwrap_or(1.0) as u32
    }

    /// Unit `unit` of a placed symbol, turned as it is placed, about 0,0.
    fn unit(&mut self, n: &Node, unit: u32) -> Option<LibSymbol> {
        let (name, def) = self.def(n)?;
        let turn = turns(n);
        let key = (name, Kit::style(n), unit, turn);
        if let Some(s) = self.turned.get(&key) {
            return Some(s.clone());
        }
        let plain = self.made.entry((key.0.clone(), key.1)).or_insert_with(|| {
            let mut d = SymbolDef::default();
            draw(def, &mut d, key.1);
            // The fields are drawn from the placed symbol's.
            d.comment = "\u{1}".into();
            d.show_comment = true;
            let mut lib = SchLibFile::new("");
            lib.symbols.push(d);
            lib.lib_symbols(0)
        });
        let s = plain.iter().find(|s| s.part == unit).or(plain.first());
        let mut s = s.cloned()?;
        for x in moves(turn) {
            s.drawing.xf_sel(&SchSel::part(0), x);
        }
        self.turned.insert(key, s.clone());
        Some(s)
    }
}

struct Sheeter<'a> {
    d: Sheet,
    /// The paper's height in mm, to turn y up.
    high: f64,
    kit: Kit<'a>,
}

fn one_sheet(
    top: &Node,
    u: &Use,
    old: &HashMap<String, (String, u32)>,
    below: &mut dyn FnMut(&str, &str, &str) -> String,
) -> Sheet {
    let size = paper(top);
    let mut s = Sheeter {
        d: Sheet {
            name: u.name.trim_end_matches(".SchDoc").to_string(),
            drawing: sch_style::new_sheet(size),
            ..Default::default()
        },
        high: size[1] * 0.0254,
        kit: Kit::new(top),
    };
    // Parts first, then what names nets, then the wires: nets are found
    // again with each part, and that is quick while there are no wires.
    let mut powers = Vec::new();
    for n in top.all("symbol") {
        let power = s.kit.def(n).is_some_and(|(_, d)| d.get("power").is_some());
        if power {
            powers.push(n);
        } else {
            s.part(n, instance(n, &u.ids, old));
        }
    }
    for n in top.items() {
        s.graphic(n);
    }
    for n in top.all("sheet") {
        s.sheet(n, below);
    }
    for n in powers {
        s.power(n);
    }
    for n in top.items() {
        s.label(n);
    }
    s.wires(top);
    if let Some(t) = top.get("title_block") {
        let mut fields = vec![];
        for (k, from) in [
            ("Project", "title"),
            ("Rev", "rev"),
            ("Date", "date"),
            ("Company", "company"),
        ] {
            fields.push((k.to_string(), t.string(from).unwrap_or_default()));
        }
        if fields.iter().any(|f| !f.1.is_empty()) {
            let mut d = s.d.drawing.clone();
            let before = d.shapes.len();
            sch_style::title_block(&mut d, &fields, &u.name, 1, 1);
            // It is wider than KiCad's: left out where it would lie on parts
            // or wires.
            let clear = match d.shapes.get(before).map(|s| &s.geom) {
                Some(SchGeom::Rect { min, max, .. }) => {
                    let on = |p: &Pt| p[0] > min[0] && p[1] < max[1];
                    !d.parts.iter().any(|p| on(&[p.max[0], p.min[1]]))
                        && !d.wires.iter().flatten().any(on)
                }
                _ => true,
            };
            if clear {
                s.d.drawing = d;
            }
        }
    }
    s.d.drawing.connect();
    s.d.wires = s.d.drawing.wires.len();
    s.d.junctions = s.d.drawing.junctions.len();
    for t in &s.d.drawing.tags {
        match t.kind {
            TagKind::Label => s.d.net_labels.push(t.text.clone()),
            TagKind::Power => s.d.power_ports.push(t.text.clone()),
            TagKind::Port => s.d.ports.push(t.text.clone()),
            _ => {}
        }
    }
    s.d.sheet_refs = (s.d.drawing.links.iter()).map(|l| l.file.clone()).collect();
    s.d
}

/// How a text stands: its quarter turns (0 or 1) and Altium justification.
/// `deg` and the justify list are the text's own, `by` the moves its
/// symbol makes.
fn stand(n: &Node, deg: f64, by: &[Xf], middle: bool) -> (u8, u8) {
    let j = n.get("effects").and_then(|e| e.get("justify"));
    let has = |w: &str| j.is_some_and(|j| j.has(w));
    let h = if has("left") {
        1.0
    } else if has("right") {
        -1.0
    } else {
        0.0
    };
    let v = if has("bottom") {
        1.0
    } else if has("top") {
        -1.0
    } else if middle {
        0.0
    } else {
        1.0
    };
    let turned = (deg / 90.0).round() as i64;
    // Which way it reaches from its anchor, along and across the words.
    let (along, across) = if turned.rem_euclid(2) == 1 {
        ([0.0, 1.0], [-1.0, 0.0])
    } else {
        ([1.0, 0.0], [0.0, 1.0])
    };
    let go = |mut p: Pt| {
        for x in by {
            p = x.apply(p);
        }
        p
    };
    let (a, c) = (go(along), go(across));
    let rot = u8::from(a[1].abs() > a[0].abs());
    let reach = [a[0] * h + c[0] * v, a[1] * h + c[1] * v];
    let (h, v) = if rot == 1 {
        (reach[1], -reach[0])
    } else {
        (reach[0], reach[1])
    };
    let col = |r: f64| {
        if r > 0.5 {
            0
        } else if r < -0.5 {
            2
        } else {
            1
        }
    };
    (rot, col(v) * 3 + col(h))
}

fn size_of(n: &Node) -> f64 {
    let f = n.get("effects").and_then(|e| e.get("font"));
    mil(f.and_then(|f| f.value("size")).unwrap_or(1.27)) * 1.6
}

fn bold_of(n: &Node) -> [bool; 2] {
    let f = n.get("effects").and_then(|e| e.get("font"));
    ["bold", "italic"].map(|k| f.is_some_and(|f| f.flag(k)))
}

fn hidden(n: &Node) -> bool {
    n.flag("hide") || n.get("effects").is_some_and(|e| e.flag("hide"))
}

fn rgb(n: Option<&Node>) -> Option<Rgb> {
    let c = n?.get("color")?;
    let v = [c.num(1)?, c.num(2)?, c.num(3)?];
    (c.num(4).unwrap_or(1.0) > 0.0).then(|| v.map(|x| x.clamp(0.0, 255.0) as u8))
}

impl Sheeter<'_> {
    fn at(&self, p: P) -> Pt {
        [mil(p[0]), mil(self.high - p[1])]
    }

    fn place(&self, n: &Node) -> Option<Pt> {
        n.xy("at").map(|p| self.at(p))
    }

    fn part(&mut self, n: &Node, inst: Option<(String, u32)>) {
        let field = |k: &str| {
            (n.all("property")
                .find(|p| p.text(1).is_some_and(|t| t == k)))
            .and_then(|p| p.text(2))
            .unwrap_or_default()
            .into_owned()
        };
        let (designator, unit) =
            inst.unwrap_or_else(|| (field("Reference"), n.value("unit").unwrap_or(1.0) as u32));
        let (Some(at), Some(mut lib)) = (self.place(n), self.kit.unit(n, unit)) else {
            return;
        };
        let value = field("Value");
        let footprint = field("Footprint");
        let lib_id = n.string("lib_id").unwrap_or_default();
        lib.symbol.library_ref = lib_id.split_once(':').map_or(&*lib_id, |x| x.1).to_string();
        lib.symbol.footprint = (footprint.split_once(':'))
            .map_or(&*footprint, |x| x.1)
            .to_string();
        let what = field("Description");
        if !what.is_empty() {
            lib.symbol.description = what;
        }
        lib.symbol.value = Some(value.clone()).filter(|v| !v.is_empty());
        let Some(i) = self.d.place_symbol_loose(&lib, at, &designator) else {
            return;
        };
        let me = Some(i as u32);
        // The designator and value where the sheet has them; other fields
        // only if they show.
        let full = self.d.drawing.parts[i].full_designator();
        let own = |t: &SchText| t.part == me && (t.text == full || t.text == "\u{1}");
        self.d.drawing.texts.retain(|t| !own(t));
        let by = moves(turns(n));
        for p in n.all("property") {
            let (Some(k), Some(v)) = (p.text(1), p.text(2)) else {
                continue;
            };
            let text = match &*k {
                "Reference" => full.clone(),
                "Value" => value.clone(),
                _ => v.into_owned(),
            };
            let (Some(at), false) = (self.place(p), hidden(p) || text.trim().is_empty()) else {
                continue;
            };
            let deg = p.get("at").and_then(|a| a.num(3)).unwrap_or(0.0);
            let (rot, just) = stand(p, deg, &by, true);
            let [bold, italic] = bold_of(p);
            let text = if p.flag("show_name") && !matches!(&*k, "Reference" | "Value") {
                format!("{k}: {text}")
            } else {
                text
            };
            self.d.drawing.texts.push(SchText {
                at,
                text,
                size: size_of(p),
                color: rgb(p.get("effects").and_then(|e| e.get("font"))).unwrap_or(NOTE),
                rot,
                just,
                bold,
                italic,
                wrap: None,
                part: me,
            });
        }
        // Hidden pins still connect, and hidden supply pins are on the net
        // of their name.
        let Some((_, def)) = self.kit.def(n) else {
            return;
        };
        let style = Kit::style(n);
        for u in def.all("symbol") {
            let id = u.text(1).unwrap_or_default();
            let mut tail = id.rsplitn(3, '_').map(|s| s.parse::<u32>().unwrap_or(0));
            let (s, of) = (tail.next().unwrap_or(0), tail.next().unwrap_or(0));
            if (s != 0 && s != style) || (of != 0 && of != unit) {
                continue;
            }
            for q in u.all("pin").filter(|q| q.flag("hide")) {
                let (Some(name), Some(number), Some(p)) =
                    (q.string("name"), q.string("number"), q.xy("at"))
                else {
                    continue;
                };
                let p = by.iter().fold(p.map(mil), |p, x| x.apply(p));
                let p = [at[0] + p[0], at[1] + p[1]];
                let kind = q.text(1).unwrap_or_default();
                self.d.drawing.pins.push(SchPin {
                    at: p,
                    base: p,
                    part: i as u32,
                    name: barred(&name),
                    number,
                    kind: pin_kind(&kind),
                });
                if kind == "no_connect" {
                    self.d.drawing.no_erc.push(p);
                }
                if kind == "power_in" && !name.is_empty() && name != "~" {
                    self.d.drawing.tags.push(NetTag {
                        at: vec![p],
                        text: barred(&name),
                        kind: TagKind::Power,
                        graphic: None,
                        params: Vec::new(),
                    });
                }
            }
        }
    }

    /// A power symbol: a port naming its net, drawn as Altium draws them.
    fn power(&mut self, n: &Node) {
        let value = (n
            .all("property")
            .find(|p| p.text(1).is_some_and(|k| k == "Value")))
        .and_then(|p| p.text(2))
        .unwrap_or_default();
        let Some(at) = self.place(n) else { return };
        let Some((_, def)) = self.kit.def(n) else {
            return;
        };
        let text = barred(&value);
        if text.trim().is_empty() {
            return;
        }
        // Only supply inputs name a net: PWR_FLAG does not.
        let names = |q: &Node| q.text(1).is_some_and(|k| k == "power_in");
        if !def.all("symbol").any(|u| u.all("pin").any(names)) {
            return;
        }
        let local = def.get("power").is_some_and(|p| p.has("local"));
        // Where the pin is, and which way the symbol stands from it.
        let (mut pin, mut sum, mut count) = (None, [0.0; 2], 0.0);
        for u in def.all("symbol") {
            for q in u.items() {
                match q.name() {
                    "pin" => pin = pin.or(q.xy("at")),
                    "polyline" => {
                        for p in (q.get("pts").into_iter())
                            .flat_map(|p| p.all("xy").filter_map(Node::pair).collect::<Vec<_>>())
                        {
                            sum = [sum[0] + p[0], sum[1] + p[1]];
                            count += 1.0;
                        }
                    }
                    "circle" | "arc" | "rectangle" => {
                        for p in ["center", "start", "end"].iter().filter_map(|k| q.xy(k)) {
                            sum = [sum[0] + p[0], sum[1] + p[1]];
                            count += 1.0;
                        }
                    }
                    _ => {}
                }
            }
        }
        let pin = pin.unwrap_or([0.0, 0.0]);
        let mut out = [
            sum[0] / f64::max(count, 1.0) - pin[0],
            sum[1] / f64::max(count, 1.0) - pin[1],
        ];
        let mut to = pin.map(mil);
        for x in moves(turns(n)) {
            out = x.apply(out);
            to = x.apply(to);
        }
        let at = [at[0] + to[0], at[1] + to[1]];
        let orient = match (out[0].abs() > out[1].abs(), out[0] > 0.0, out[1] >= 0.0) {
            (true, true, _) => 0,
            (false, _, true) => 1,
            (true, false, _) => 2,
            (false, _, false) => 3,
        };
        let id = n.string("lib_id").unwrap_or_default().to_ascii_uppercase();
        let id = id.rsplit(':').next().unwrap_or_default();
        let style = if id.starts_with("EARTH") {
            6
        } else if id.contains("GNDA") || id.contains("AGND") || id.contains("GNDS") {
            5
        } else if id.contains("GND") || id == "VSS" {
            4
        } else {
            2
        };
        if local {
            self.d.drawing.add_label_loose(at, &text);
            return;
        }
        self.tag(trace_altium::power_port_drawing(at, &text, style, orient));
    }

    fn tag(&mut self, g: Drawing) {
        self.d.drawing.add_drawn_tag_loose(&g);
    }

    fn label(&mut self, n: &Node) {
        let kind = n.name();
        if !matches!(
            kind,
            "label"
                | "global_label"
                | "hierarchical_label"
                | "netclass_flag"
                | "directive_label"
                | "no_connect"
        ) {
            return;
        }
        let Some(at) = self.place(n) else { return };
        let text = barred(&n.text(1).unwrap_or_default());
        let deg = n.get("at").and_then(|a| a.num(3)).unwrap_or(0.0);
        let way = ((deg / 90.0).round() as i64).rem_euclid(4);
        match kind {
            "no_connect" => {
                self.d.drawing.add_no_erc(at);
            }
            "netclass_flag" | "directive_label" => {
                let class = n
                    .all("property")
                    .find(|p| {
                        p.text(1)
                            .is_some_and(|k| k == "Netclass" || k == "Net Class")
                    })
                    .and_then(|p| p.text(2))
                    .unwrap_or_default();
                if !class.is_empty() {
                    self.d.drawing.add_directive(at, &class, &[]);
                }
            }
            _ if text.trim().is_empty() => {}
            "label" => {
                let t = self.d.drawing.add_label_loose(at, &text);
                let g = self.d.drawing.tags[t].graphic.unwrap_or(0) as usize;
                let (rot, just) = match way {
                    1 => (1, 0),
                    2 => (0, 2),
                    3 => (1, 2),
                    _ => (0, 0),
                };
                if let Some(t) = self.d.drawing.texts.get_mut(g) {
                    (t.rot, t.just, t.size, t.color) = (rot, just, size_of(n), LABEL);
                }
            }
            "global_label" => {
                self.tag(trace_altium::power_port_drawing(at, &text, 1, way));
            }
            _ => {
                let arrows = match n.string("shape").as_deref() {
                    Some("input") => [2, 1],
                    Some("output") => [1, 2],
                    Some("bidirectional") | Some("tri_state") => [3, 3],
                    _ => [0, 0],
                };
                let size = trace_core::sch_tidy::port_length(&text, 100.0).max(200.0);
                let long = (size / 50.0).ceil() * 50.0;
                // From its left or lower end; it connects at `at`.
                let (from, up) = match way {
                    1 => (at, true),
                    2 => ([at[0] - long, at[1]], false),
                    3 => ([at[0], at[1] - long], true),
                    _ => (at, false),
                };
                let back = way >= 2;
                self.tag(trace_altium::port_look(
                    from,
                    &text,
                    long,
                    arrows[usize::from(back)],
                    up,
                    if back { 2 } else { 1 },
                ));
                // The far end is no connection in KiCad.
                if let Some(t) = self.d.drawing.tags.last_mut() {
                    t.at.sort_by(|a, b| {
                        let d = |p: &Pt| (p[0] - at[0]).hypot(p[1] - at[1]);
                        d(a).total_cmp(&d(b))
                    });
                    t.at.truncate(1);
                }
            }
        }
    }

    fn sheet(&mut self, n: &Node, below: &mut dyn FnMut(&str, &str, &str) -> String) {
        let (Some(at), Some(size)) = (n.xy("at"), n.xy("size")) else {
            return;
        };
        let field = |names: [&str; 2]| {
            (n.all("property"))
                .find(|p| p.text(1).is_some_and(|k| names.contains(&&*k)))
                .and_then(|p| p.text(2))
                .unwrap_or_default()
        };
        let title = field(["Sheetname", "Sheet name"]);
        let file = field(["Sheetfile", "Sheet file"]);
        let id = n.string("uuid").unwrap_or_default();
        let name = below(&file, &title, &id);
        let (a, b) = (self.at(at), self.at([at[0] + size[0], at[1] + size[1]]));
        let mut s = SheetSymbol {
            min: [a[0], b[1]],
            max: [b[0], a[1]],
            name: title.replace(' ', "_"),
            file: name,
            entries: Vec::new(),
        };
        for p in n.all("pin") {
            let (Some(q), Some(name)) = (self.place(p), p.text(1)) else {
                continue;
            };
            let gaps = [
                q[0] - s.min[0],
                s.max[0] - q[0],
                s.max[1] - q[1],
                q[1] - s.min[1],
            ];
            let side = (0..4)
                .min_by(|&i, &j| gaps[i].abs().total_cmp(&gaps[j].abs()))
                .unwrap_or(0) as u8;
            let dist = if side < 2 { gaps[2] } else { gaps[0] };
            s.entries.push(SymbolEntry {
                tag: None,
                name: barred(&name),
                side,
                dist,
            });
        }
        self.d.drawing.add_sheet_symbol(&s);
    }

    fn shape(&mut self, geom: SchGeom, n: &Node) {
        let stroke = n.get("stroke");
        let width = stroke.and_then(|s| s.value("width")).unwrap_or(0.0);
        let kind = stroke.and_then(|s| s.string("type"));
        let fill = n.get("fill");
        let fill = match fill.and_then(|f| f.string("type")).as_deref() {
            Some("none") | None => None,
            Some("outline") => Some(NOTE),
            Some("background") => Some(trace_core::symbol::BODY_YELLOW),
            _ => rgb(fill).or(Some([255, 255, 255])),
        };
        self.d.drawing.shapes.push(SchShape {
            geom,
            width: if width > 0.0 { mil(width) } else { 0.0 },
            stroke: Some(rgb(stroke).unwrap_or(NOTE)),
            fill,
            dashed: kind.is_some_and(|k| k != "default" && k != "solid"),
            part: None,
            wire: None,
            tag: None,
        });
    }

    fn graphic(&mut self, n: &Node) {
        let p = |k: &str| n.xy(k).map(|p| self.at(p));
        match n.name() {
            "polyline" | "bezier" => {
                let mut v: Vec<P> = (n.get("pts").into_iter())
                    .flat_map(|p| p.all("xy").filter_map(Node::pair).collect::<Vec<_>>())
                    .collect();
                if n.name() == "bezier" {
                    v = bezier(&v);
                }
                let mut v: Vec<Pt> = v.into_iter().map(|q| self.at(q)).collect();
                if v.len() < 2 {
                    return;
                }
                let g = if v.len() > 3 && v[0] == v[v.len() - 1] {
                    v.pop();
                    SchGeom::Poly(v)
                } else {
                    SchGeom::Line(v)
                };
                self.shape(g, n);
            }
            "rectangle" => {
                if let (Some(a), Some(b)) = (p("start"), p("end")) {
                    self.shape(rect(a, b), n);
                }
            }
            "circle" => {
                if let (Some(c), Some(r)) = (p("center"), n.value("radius")) {
                    let g = SchGeom::Arc {
                        c,
                        r: [mil(r); 2],
                        start: 0.0,
                        end: 360.0,
                    };
                    self.shape(g, n);
                }
            }
            "arc" => {
                if let (Some(a), Some(m), Some(b)) = (p("start"), p("mid"), p("end")) {
                    let g = match Bow::through(a, m, b) {
                        Some(w) => SchGeom::Arc {
                            c: w.c,
                            r: [w.r; 2],
                            start: w.from,
                            end: w.from + w.sweep(),
                        },
                        None => SchGeom::Line(vec![a, b]),
                    };
                    self.shape(g, n);
                }
            }
            "text" | "text_box" => {
                let text = n.text(1).unwrap_or_default().replace("\\n", "\n");
                let Some(mut at) = self.place(n) else { return };
                if text.trim().is_empty() {
                    return;
                }
                let deg = n.get("at").and_then(|a| a.num(3)).unwrap_or(0.0);
                let (mut rot, mut just) = stand(n, deg, &[], true);
                let mut wrap = None;
                if let Some(size) = n.xy("size").filter(|_| n.name() == "text_box") {
                    let b = [at[0] + mil(size[0]), at[1] - mil(size[1])];
                    self.shape(rect(at, b), n);
                    // From the box's top left corner.
                    let m = 40.0;
                    at = [at[0].min(b[0]) + m, at[1].max(b[1]) - m];
                    wrap = Some(mil(size[0]).abs() - 2.0 * m);
                    (rot, just) = (0, 6);
                }
                let [bold, italic] = bold_of(n);
                let color = rgb(n.get("effects").and_then(|e| e.get("font"))).unwrap_or(NOTE);
                let size = size_of(n);
                // A line at a time, as Trace's texts are.
                let lines: Vec<&str> = text.split('\n').collect();
                let step = size * 1.05;
                let row = just / 3;
                let all = step * (lines.len() as f64 - 1.0);
                let first = match row {
                    2 => 0.0,
                    1 => all / 2.0,
                    _ => all,
                };
                if wrap.is_some() {
                    self.d.drawing.texts.push(SchText {
                        at,
                        text: text.clone(),
                        size,
                        color,
                        rot,
                        just,
                        bold,
                        italic,
                        wrap,
                        part: None,
                    });
                    return;
                }
                for (k, l) in lines.iter().enumerate().filter(|l| !l.1.trim().is_empty()) {
                    let down = first - step * k as f64;
                    let at = if rot == 1 {
                        [at[0] - down, at[1]]
                    } else {
                        [at[0], at[1] + down]
                    };
                    self.d.drawing.texts.push(SchText {
                        at,
                        text: l.to_string(),
                        size,
                        color,
                        rot,
                        just,
                        bold,
                        italic,
                        wrap: None,
                        part: None,
                    });
                }
            }
            "image" => {
                let Some(c) = self.place(n) else { return };
                let data: String = (n.get("data").into_iter())
                    .flat_map(|d| {
                        (1..d.items().len() + 2)
                            .filter_map(|k| d.text(k))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                let bytes = from_base64(&data);
                let Some([w, h]) = picture_size(&bytes) else {
                    return;
                };
                let s = n.value("scale").unwrap_or(1.0) / 2.0;
                self.d.drawing.images.push(SchImage {
                    min: [c[0] - w * s, c[1] - h * s],
                    max: [c[0] + w * s, c[1] + h * s],
                    keep_aspect: true,
                    data: std::sync::Arc::new(bytes),
                });
            }
            _ => {}
        }
    }

    fn wires(&mut self, top: &Node) {
        let line = |n: &Node| -> Vec<Pt> {
            (n.get("pts").into_iter())
                .flat_map(|p| p.all("xy").filter_map(Node::pair).collect::<Vec<_>>())
                .map(|q| self.at(q))
                .collect()
        };
        let runs: Vec<Vec<Pt>> = top.all("wire").map(line).filter(|w| w.len() >= 2).collect();
        let buses: Vec<Vec<Pt>> = top.all("bus").map(line).filter(|w| w.len() >= 2).collect();
        let dots: Vec<Pt> = top.all("junction").filter_map(|j| self.place(j)).collect();
        let entries: Vec<[Pt; 2]> = top
            .all("bus_entry")
            .filter_map(|e| {
                let (a, s) = (e.xy("at")?, e.xy("size")?);
                Some([self.at(a), self.at([a[0] + s[0], a[1] + s[1]])])
            })
            .collect();
        let d = &mut self.d.drawing;
        // What ends or meets here keeps two wires apart.
        let key = |p: &Pt| [(p[0] * 10.0).round() as i64, (p[1] * 10.0).round() as i64];
        let mut stops: HashSet<[i64; 2]> = dots.iter().map(key).collect();
        stops.extend(d.pins.iter().map(|p| key(&p.at)));
        stops.extend(d.tags.iter().flat_map(|t| &t.at).map(key));
        for w in chain(runs, &stops) {
            let k = d.wires.len() as u32;
            d.shapes.push(SchShape {
                geom: SchGeom::Line(w.clone()),
                width: 10.0,
                stroke: Some(WIRE),
                fill: None,
                dashed: false,
                part: None,
                wire: Some(k),
                tag: None,
            });
            d.wires.push(w);
        }
        d.buses.extend(chain(buses, &HashSet::new()));
        // From the bus to the wire.
        let on_bus = |d: &Drawing, p: Pt| {
            let near = |s: &[Pt]| {
                let [a, b] = [s[0], s[1]];
                let l = [b[0] - a[0], b[1] - a[1]];
                let t = ((p[0] - a[0]) * l[0] + (p[1] - a[1]) * l[1])
                    / (l[0] * l[0] + l[1] * l[1]).max(1e-9);
                let t = t.clamp(0.0, 1.0);
                (a[0] + t * l[0] - p[0]).hypot(a[1] + t * l[1] - p[1]) < 1.0
            };
            d.buses.iter().any(|b| b.windows(2).any(near))
        };
        for [a, b] in entries {
            let e = if !on_bus(d, a) && on_bus(d, b) {
                [b, a]
            } else {
                [a, b]
            };
            d.bus_entries.push(e);
        }
        for at in dots {
            d.junctions.push(at);
            d.shapes.push(SchShape {
                geom: SchGeom::Arc {
                    c: at,
                    r: [20.0, 20.0],
                    start: 0.0,
                    end: 360.0,
                },
                width: 0.0,
                stroke: None,
                fill: Some(WIRE),
                dashed: false,
                part: None,
                wire: None,
                tag: None,
            });
        }
    }
}

fn rect(a: Pt, b: Pt) -> SchGeom {
    SchGeom::Rect {
        min: [a[0].min(b[0]), a[1].min(b[1])],
        max: [a[0].max(b[0]), a[1].max(b[1])],
        r: [0.0, 0.0],
    }
}

/// Joins straight pieces end to end where exactly two meet and nothing
/// else does, and leaves out the points a line runs straight through.
fn chain(runs: Vec<Vec<Pt>>, stops: &HashSet<[i64; 2]>) -> Vec<Vec<Pt>> {
    let key = |p: &Pt| [(p[0] * 10.0).round() as i64, (p[1] * 10.0).round() as i64];
    let mut ends: HashMap<[i64; 2], Vec<usize>> = HashMap::new();
    for (i, r) in runs.iter().enumerate() {
        for p in [&r[0], &r[r.len() - 1]] {
            ends.entry(key(p)).or_default().push(i);
        }
    }
    let mut used = vec![false; runs.len()];
    let mut out = Vec::new();
    for i in 0..runs.len() {
        if std::mem::replace(&mut used[i], true) {
            continue;
        }
        let mut line = runs[i].clone();
        for _ in 0..2 {
            loop {
                let end = key(&line[line.len() - 1]);
                let Some(v) = ends
                    .get(&end)
                    .filter(|v| v.len() == 2 && !stops.contains(&end))
                else {
                    break;
                };
                let Some(&j) = v.iter().find(|&&j| !used[j]) else {
                    break;
                };
                used[j] = true;
                let mut next = runs[j].clone();
                if key(&next[0]) != end {
                    next.reverse();
                }
                line.extend(next.into_iter().skip(1));
            }
            line.reverse();
        }
        let mut k = 1;
        while k + 1 < line.len() {
            let (a, b, c) = (line[k - 1], line[k], line[k + 1]);
            let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
            let turn = (u[0] * v[1] - u[1] * v[0]).abs();
            if turn < 1e-3 && u[0] * v[0] + u[1] * v[1] >= 0.0 {
                line.remove(k);
            } else {
                k += 1;
            }
        }
        out.push(line);
    }
    out
}

fn from_base64(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

/// A picture's size in mil: KiCad takes 300 dots per inch where the file
/// does not say.
fn picture_size(b: &[u8]) -> Option<[f64; 2]> {
    let be =
        |i: usize| -> Option<u32> { Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?)) };
    let mut dpi = 300.0;
    let (w, h) = if b.starts_with(b"\x89PNG") {
        // The pHYs chunk, before the picture's data.
        let mut i = 8;
        while let (Some(len), Some(kind)) = (be(i), b.get(i + 4..i + 8)) {
            if kind == b"IDAT" {
                break;
            }
            if kind == b"pHYs" && b.get(i + 16) == Some(&1) {
                let d = be(i + 8)? as f64 * 0.0254;
                if d > 1.0 {
                    dpi = d;
                }
            }
            i += len as usize + 12;
        }
        (be(16)?, be(20)?)
    } else if b.starts_with(b"\xff\xd8") {
        let mut i = 2;
        loop {
            let (m, len) = (
                *b.get(i + 1)?,
                u16::from_be_bytes([*b.get(i + 2)?, *b.get(i + 3)?]),
            );
            if matches!(m, 0xc0..=0xcf if m != 0xc4 && m != 0xc8 && m != 0xcc) {
                let two = |k: usize| Some(u16::from_be_bytes([*b.get(k)?, *b.get(k + 1)?]) as u32);
                break (two(i + 7)?, two(i + 5)?);
            }
            i += len as usize + 2;
        }
    } else if b.starts_with(b"BM") {
        let le = |i: usize| -> Option<u32> {
            Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
        };
        (le(18)?, le(22)?)
    } else {
        return None;
    };
    Some([w as f64, h as f64].map(|v| v / dpi * 1000.0))
}
