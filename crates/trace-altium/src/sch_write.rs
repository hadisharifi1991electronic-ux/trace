//! Writes a sheet as an Altium `.SchDoc`.
//!
//! A Trace sheet keeps what it draws (shapes, texts, pins, wires, net tags)
//! rather than Altium's records, so the writer works the records back out:
//! pins, wires, junctions, net labels, power ports, ports, sheet symbols and
//! the sheet border are recognised by drawing each candidate record with
//! the reader's own code and finding what it draws on the sheet. What is
//! left becomes plain graphics and text, owned by its part where it has
//! one. Reading the written file gives the same drawing back.
//!
//! When the sheet was read from a `.SchDoc`, that file's records fill in
//! what a drawing does not hold: each part's hidden parameters, library
//! links and footprint models, the sheet's parameters and settings.

use super::*;
use std::collections::HashMap;
use std::io::{Cursor, Write};
use trace_core::{SchShape, SchText};

/// The shapes and texts a record draws, by index into the sheet's lists.
type Found = (Vec<usize>, Vec<usize>);

/// One record being written, its fields in order.
#[derive(Clone, Default)]
pub(super) struct Rec(pub(super) Vec<(String, String)>);

impl Rec {
    pub(super) fn new(kind: i64) -> Rec {
        let mut r = Rec::default();
        r.set("RECORD", kind.to_string());
        r
    }
    pub(super) fn set(&mut self, k: &str, v: impl Into<String>) -> &mut Self {
        let k = k.to_ascii_uppercase();
        let v = v.into();
        match self.0.iter_mut().find(|(a, _)| *a == k) {
            Some(e) => e.1 = v,
            None => self.0.push((k, v)),
        }
        self
    }
    pub(super) fn remove(&mut self, k: &str) {
        let k = k.to_ascii_uppercase();
        self.0.retain(|(a, _)| *a != k);
    }
    pub(super) fn get(&self, k: &str) -> Option<&str> {
        let k = k.to_ascii_uppercase();
        self.0
            .iter()
            .find(|(a, _)| *a == k)
            .map(|(_, v)| v.as_str())
    }
    /// Takes over the fields `keys` that `from` has.
    fn copy(&mut self, from: &Props, keys: &[&str]) {
        for k in keys {
            if let Some(v) = from.get(k) {
                self.set(k, v);
            }
        }
    }
    pub(super) fn flag(&mut self, k: &str, on: bool) -> &mut Self {
        if on {
            self.set(k, "T");
        } else {
            self.remove(k);
        }
        self
    }
    /// A length in mil, as Altium's 10-mil units and a fraction.
    pub(super) fn len(&mut self, k: &str, mil: f64) -> &mut Self {
        let units = (mil / 10.0).floor();
        let mut frac = ((mil - units * 10.0) * 10_000.0).round() as i64;
        let mut units = units as i64;
        if frac >= 100_000 {
            units += 1;
            frac -= 100_000;
        }
        self.set(k, units.to_string());
        let fk = format!("{k}_FRAC");
        if frac != 0 {
            self.set(&fk, frac.to_string());
        } else {
            self.remove(&fk);
        }
        self
    }
    pub(super) fn at(&mut self, p: Pt) -> &mut Self {
        self.len("LOCATION.X", p[0]).len("LOCATION.Y", p[1])
    }
    pub(super) fn corner(&mut self, p: Pt) -> &mut Self {
        self.len("CORNER.X", p[0]).len("CORNER.Y", p[1])
    }
    pub(super) fn points(&mut self, pts: &[Pt]) -> &mut Self {
        self.set("LOCATIONCOUNT", pts.len().to_string());
        for (i, p) in pts.iter().enumerate() {
            self.len(&format!("X{}", i + 1), p[0]);
            self.len(&format!("Y{}", i + 1), p[1]);
        }
        self
    }
    pub(super) fn color(&mut self, k: &str, c: Rgb) -> &mut Self {
        let v = c[0] as i64 | (c[1] as i64) << 8 | (c[2] as i64) << 16;
        self.set(k, v.to_string())
    }
    pub(super) fn owner(&mut self, idx: usize) -> &mut Self {
        self.set("OWNERINDEX", idx.to_string())
    }
    pub(super) fn from_props(p: &Props) -> Rec {
        let mut r = Rec::new(p.int("RECORD").unwrap_or(0));
        let mut keys: Vec<(&String, &String)> = p.keys().filter(|(k, _)| *k != "RECORD").collect();
        keys.sort();
        for (k, v) in keys {
            r.set(k, v.clone());
        }
        r
    }
    pub(super) fn props(&self) -> Props {
        let mut p = Props::default();
        for (k, v) in &self.0 {
            p.set(k, v.clone());
        }
        p
    }
    /// The record's bytes: `|KEY=VALUE…` in Latin-1, and before a value
    /// that is not plain ASCII its UTF-8 copy, as Altium writes them. A
    /// bar, which would end the value, becomes a broken bar (`¦`), which
    /// Altium leaves out of the Latin-1 copy.
    pub(super) fn bytes(&self) -> Vec<u8> {
        let mut b = Vec::new();
        for (k, v) in &self.0 {
            if v.chars().all(|c| c.is_ascii() && c != '|' && c != '\0') {
                b.push(b'|');
                b.extend_from_slice(k.as_bytes());
                b.push(b'=');
                b.extend_from_slice(v.as_bytes());
                continue;
            }
            let clean = v.replace('|', "\u{a6}").replace('\0', " ");
            b.extend_from_slice(format!("|%UTF8%{k}=").as_bytes());
            b.extend_from_slice(clean.as_bytes());
            b.push(b'|');
            b.extend_from_slice(k.as_bytes());
            b.push(b'=');
            b.extend(clean.chars().filter(|&c| c != '\u{a6}').map(|c| {
                if (c as u32) < 256 {
                    c as u32 as u8
                } else {
                    b'?'
                }
            }));
        }
        b
    }
}

/// A record as stored: length (with its closing zero) and type 0.
pub(super) fn framed(body: &[u8]) -> Vec<u8> {
    let mut v = ((body.len() as u32 + 1) & 0x00ff_ffff)
        .to_le_bytes()
        .to_vec();
    v.extend_from_slice(body);
    v.push(0);
    v
}

/// Altium's line width steps.
pub(super) fn width_code(w: f64) -> i64 {
    if w <= 0.0 {
        0
    } else if w <= 15.0 {
        1
    } else if w <= 40.0 {
        2
    } else {
        3
    }
}

fn close(a: Pt, b: Pt) -> bool {
    (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01
}

fn same_pts(a: &[Pt], b: &[Pt]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(p, q)| close(*p, *q))
}

fn same_geom(a: &SchGeom, b: &SchGeom) -> bool {
    match (a, b) {
        (SchGeom::Line(x), SchGeom::Line(y)) | (SchGeom::Poly(x), SchGeom::Poly(y)) => {
            same_pts(x, y)
        }
        (
            SchGeom::Rect { min, max, r },
            SchGeom::Rect {
                min: m2,
                max: x2,
                r: r2,
            },
        ) => close(*min, *m2) && close(*max, *x2) && close(*r, *r2),
        (
            SchGeom::Arc { c, r, start, end },
            SchGeom::Arc {
                c: c2,
                r: r2,
                start: s2,
                end: e2,
            },
        ) => {
            close(*c, *c2) && close(*r, *r2) && (start - s2).abs() < 1e-3 && (end - e2).abs() < 1e-3
        }
        _ => false,
    }
}

fn key(p: Pt) -> (i64, i64) {
    (p[0].round() as i64, p[1].round() as i64)
}

fn anchor(g: &SchGeom) -> Pt {
    match g {
        SchGeom::Line(v) | SchGeom::Poly(v) => v.first().copied().unwrap_or([0.0, 0.0]),
        SchGeom::Rect { min, .. } => *min,
        SchGeom::Arc { c, .. } => *c,
    }
}

/// The sheet's shapes and texts, and which are already spoken for.
struct Pool<'a> {
    d: &'a Drawing,
    shape_used: Vec<bool>,
    text_used: Vec<bool>,
    shapes_at: HashMap<(i64, i64), Vec<usize>>,
    texts_at: HashMap<(i64, i64), Vec<usize>>,
}

impl<'a> Pool<'a> {
    fn new(d: &'a Drawing) -> Pool<'a> {
        let mut shapes_at: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for (i, s) in d.shapes.iter().enumerate() {
            shapes_at.entry(key(anchor(&s.geom))).or_default().push(i);
        }
        let mut texts_at: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for (i, t) in d.texts.iter().enumerate() {
            texts_at.entry(key(t.at)).or_default().push(i);
        }
        Pool {
            d,
            shape_used: vec![false; d.shapes.len()],
            text_used: vec![false; d.texts.len()],
            shapes_at,
            texts_at,
        }
    }

    fn near<'b>(
        map: &'b HashMap<(i64, i64), Vec<usize>>,
        p: Pt,
    ) -> impl Iterator<Item = usize> + 'b {
        let (x, y) = key(p);
        (-1..=1).flat_map(move |dx| {
            (-1..=1).flat_map(move |dy| map.get(&(x + dx, y + dy)).into_iter().flatten().copied())
        })
    }

    fn find_shape(&self, g: &SchShape, taken: &[usize]) -> Option<usize> {
        Self::near(&self.shapes_at, anchor(&g.geom)).find(|&i| {
            let s = &self.d.shapes[i];
            !self.shape_used[i]
                && !taken.contains(&i)
                && s.part == g.part
                && (s.width - g.width).abs() < 0.01
                && s.fill.is_some() == g.fill.is_some()
                && same_geom(&s.geom, &g.geom)
        })
    }

    fn find_text(&self, g: &SchText, taken: &[usize]) -> Option<usize> {
        Self::near(&self.texts_at, g.at).find(|&i| {
            let t = &self.d.texts[i];
            !self.text_used[i]
                && !taken.contains(&i)
                && t.part == g.part
                && t.text == g.text
                && t.rot == g.rot
                && t.just == g.just
                && close(t.at, g.at)
        })
    }

    /// The sheet's shapes and texts that `g` draws, if it draws nothing
    /// that is not there.
    fn find(&self, g: &Drawing) -> Option<Found> {
        let mut s = Vec::new();
        for sh in &g.shapes {
            s.push(self.find_shape(sh, &s)?);
        }
        let mut t = Vec::new();
        for tx in &g.texts {
            t.push(self.find_text(tx, &t)?);
        }
        Some((s, t))
    }

    fn take(&mut self, found: &Found) {
        for &i in &found.0 {
            self.shape_used[i] = true;
        }
        for &i in &found.1 {
            self.text_used[i] = true;
        }
    }
}

/// Font table: Altium font ids from 1.
struct Fonts {
    list: Vec<(i64, bool, bool, String)>,
}

impl Fonts {
    fn id(&mut self, t: &SchText) -> usize {
        let size = (t.size / FONT_SCALE).round().max(1.0) as i64;
        if let Some(i) = self
            .list
            .iter()
            .position(|f| f.0 == size && f.1 == t.bold && f.2 == t.italic)
        {
            return i + 1;
        }
        self.list
            .push((size, t.bold, t.italic, "Times New Roman".into()));
        self.list.len()
    }
}

/// The kinds of power port symbol Altium draws, by its STYLE number.
pub const POWER_STYLES: [(i64, &str); 11] = [
    (2, "Bar"),
    (1, "Arrow"),
    (0, "Circle"),
    (3, "Wave"),
    (4, "Power ground"),
    (5, "Signal ground"),
    (6, "Earth"),
    (7, "GOST arrow"),
    (8, "GOST power ground"),
    (9, "GOST earth"),
    (10, "GOST bar"),
];

/// A power port naming net `text` at `at`, drawn as Altium draws it:
/// `style` as in [`POWER_STYLES`], `orient` quarter turns from pointing
/// right. The drawing holds the port's tag, its symbol and its name.
pub fn power_port_drawing(at: Pt, text: &str, style: i64, orient: i64) -> Drawing {
    let mut r = Rec::new(POWER_PORT);
    r.set("OWNERPARTID", "-1")
        .at(at)
        .set("TEXT", text.to_string())
        .set("STYLE", style.to_string())
        .set("ORIENTATION", orient.rem_euclid(4).to_string())
        .set("SHOWNETNAME", "T")
        .set("FONTID", "1")
        .set("COLOR", "128");
    let props = r.props();
    draw(None, |b, k| power_port(b, k, &props))
}

/// A port naming net `name` at `at` (its left end), `width` mil long,
/// drawn as Altium draws it, pointing both ways. The drawing holds the
/// port's tag, outline and name.
pub fn port_drawing(at: Pt, name: &str, width: f64) -> Drawing {
    port_as(at, name, width, 100.0, 3, false, 0)
}

/// As `port_drawing`, with its arrows as in [`TagLook::Port`], standing up
/// or not, and `align` as Altium's ALIGNMENT.
pub fn port_look(at: Pt, name: &str, width: f64, arrows: i64, up: bool, align: i64) -> Drawing {
    port_as(at, name, width, 100.0, arrows, up, align)
}

/// A port from `at` (its left or bottom end), with arrows as in
/// [`TagLook::Port`] and `align` as Altium's ALIGNMENT.
fn port_as(
    at: Pt,
    name: &str,
    length: f64,
    height: f64,
    arrows: i64,
    vertical: bool,
    align: i64,
) -> Drawing {
    let mut r = Rec::new(PORT);
    r.set("OWNERPARTID", "-1")
        .at(at)
        .set("NAME", name.to_string())
        .len("WIDTH", length)
        .len("HEIGHT", height)
        .set("STYLE", (arrows + if vertical { 4 } else { 0 }).to_string())
        .set("ALIGNMENT", align.to_string())
        .set("TEXTFONTID", "1")
        .set("COLOR", "128")
        .set("AREACOLOR", "8454143")
        .set("TEXTCOLOR", "128");
    let props = r.props();
    draw(None, |b, k| port(b, k, &props))
}

/// How a placed port or power port is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TagLook {
    /// `style` as in [`POWER_STYLES`] (none when it is drawn as no Altium
    /// style is), `orient` quarter turns from pointing right, and whether
    /// its name shows.
    Power {
        style: Option<i64>,
        orient: i64,
        show: bool,
    },
    /// `arrows`: 0 none, 1 at the left (or bottom) end, 2 at the right (or
    /// top) end, 3 at both; `length` and `height` in mil.
    Port {
        arrows: i64,
        length: f64,
        height: f64,
    },
}

/// How tag `t` is drawn, when it is a port or power port with its own
/// drawing.
pub fn tag_look(d: &Drawing, t: usize) -> Option<TagLook> {
    let tag = d.tags.get(t)?;
    let shapes: Vec<&SchShape> = d
        .shapes
        .iter()
        .filter(|s| s.tag == Some(t as u32))
        .collect();
    let pts = shapes.iter().flat_map(|s| match &s.geom {
        SchGeom::Line(v) | SchGeom::Poly(v) => v.clone(),
        SchGeom::Rect { min, max, .. } => vec![*min, *max],
        SchGeom::Arc { c, r, .. } => vec![[c[0] - r[0], c[1] - r[1]], [c[0] + r[0], c[1] + r[1]]],
    });
    let (lo, hi) = pts.fold(([f64::MAX; 2], [f64::MIN; 2]), |(lo, hi), p| {
        (
            [lo[0].min(p[0]), lo[1].min(p[1])],
            [hi[0].max(p[0]), hi[1].max(p[1])],
        )
    });
    if shapes.is_empty() {
        return None;
    }
    match tag.kind {
        TagKind::Power => {
            let at = *tag.at.first()?;
            let show = tag.graphic.is_some();
            for (style, _) in POWER_STYLES {
                for orient in 0..4 {
                    let g = power_port_drawing(at, &tag.text, style, orient);
                    let all = g.shapes.len() == shapes.len()
                        && g.shapes
                            .iter()
                            .all(|a| shapes.iter().any(|b| same_geom(&a.geom, &b.geom)));
                    if all {
                        return Some(TagLook::Power {
                            style: Some(style),
                            orient,
                            show,
                        });
                    }
                }
            }
            // Some other symbol: it points where most of it lies.
            let (x, y) = ((lo[0] + hi[0]) / 2.0 - at[0], (lo[1] + hi[1]) / 2.0 - at[1]);
            let orient = match x.abs() > y.abs() {
                true => 2 * (x < 0.0) as i64,
                false => 1 + 2 * (y < 0.0) as i64,
            };
            Some(TagLook::Power {
                style: None,
                orient,
                show,
            })
        }
        TagKind::Port if tag.at.len() == 2 => {
            let (a, b) = (tag.at[0], tag.at[1]);
            let vertical = (b[0] - a[0]).abs() < (b[1] - a[1]).abs();
            let length = (b[0] - a[0]).hypot(b[1] - a[1]);
            let across = if vertical { 0 } else { 1 };
            // An arrow has a corner on the port's centre line at its end.
            let tip = |p: Pt| {
                shapes
                    .iter()
                    .any(|s| matches!(&s.geom, SchGeom::Poly(v) if v.iter().any(|&q| close(p, q))))
            };
            let (low, high) = if a[1 - across] <= b[1 - across] {
                (a, b)
            } else {
                (b, a)
            };
            Some(TagLook::Port {
                arrows: tip(low) as i64 + 2 * tip(high) as i64,
                length,
                height: hi[across] - lo[across],
            })
        }
        _ => None,
    }
}

/// Names port or power port `t` `name` and draws it as `look`. A port that
/// changes length keeps the end that connects. Returns false, changing
/// nothing, when it can't be drawn so.
pub fn restyle_tag(d: &mut Drawing, t: usize, name: &str, look: TagLook) -> bool {
    let Some(tag) = d.tags.get(t) else {
        return false;
    };
    let g = match (tag.kind, look) {
        (
            TagKind::Power,
            TagLook::Power {
                style,
                orient,
                show,
            },
        ) => {
            let Some(style) = style else {
                return false;
            };
            let mut g = power_port_drawing(tag.at[0], name, style, orient);
            if !show {
                g.texts.clear();
                g.tags[0].graphic = None;
            }
            g
        }
        (
            TagKind::Port,
            TagLook::Port {
                arrows,
                length,
                height,
            },
        ) if tag.at.len() == 2 && length > 0.0 && height > 0.0 => {
            let (a, b) = (tag.at[0], tag.at[1]);
            let vertical = (b[0] - a[0]).abs() < (b[1] - a[1]).abs();
            let along = vertical as usize;
            let (low, high) = if a[along] <= b[along] { (a, b) } else { (b, a) };
            let mut at = low;
            if d.end_used(t, high) && !d.end_used(t, low) {
                at[along] = high[along] - length;
            }
            // Where its name sits: at an end, or in the middle.
            let align = match tag.graphic.and_then(|i| d.texts.get(i as usize)) {
                Some(x) if x.just % 3 == 2 => 1,
                Some(x) if x.just % 3 == 0 => 2,
                _ => 0,
            };
            port_as(at, name, length, height, arrows, vertical, align)
        }
        _ => return false,
    };
    d.redraw_tag(t, &g);
    true
}

/// Draws one record with the reader's own code.
fn draw(part: Option<u32>, f: impl FnOnce(&mut Builder, usize)) -> Drawing {
    let recs: Vec<Props> = Vec::new();
    let mut b = Builder {
        recs: &recs,
        d: Drawing::default(),
        fonts: Vec::new(),
        part_of: vec![part],
        shown: HashMap::new(),
        doc_params: HashMap::new(),
        comp_params: HashMap::new(),
        file_name: String::new(),
    };
    f(&mut b, 0);
    b.d
}

/// What an existing `.SchDoc` adds: its records, by kind.
struct Original {
    recs: Vec<Props>,
    /// (designator, part id) -> component record index.
    parts: HashMap<(String, i64), usize>,
    children: HashMap<usize, Vec<usize>>,
    /// Records of the `Additional` stream (blankets).
    additional: Vec<Props>,
    file_name: String,
    /// The records every drawing of a single record starts from: the
    /// file header, the sheet (without its border) and its parameters.
    base: Vec<SchRecord>,
}

impl Original {
    /// The record of the sheet symbol `l` was: by its file, and with
    /// `exact` its name too, else its place. Not one `taken` already.
    fn sheet_symbol(
        &self,
        l: &trace_core::SheetLink,
        exact: bool,
        taken: &[Option<usize>],
    ) -> Option<usize> {
        let text = |k: usize, kind: i64| {
            (self.children.get(&k).into_iter().flatten())
                .find(|&&c| self.recs[c].int("RECORD") == Some(kind))
                .map(|&c| self.recs[c].str("TEXT").trim().to_string())
                .unwrap_or_default()
        };
        (0..self.recs.len()).find(|&k| {
            let same_place = || close(at(&self.recs[k]), [l.min[0], l.max[1]]);
            self.recs[k].int("RECORD") == Some(SHEET_SYMBOL)
                && !taken.contains(&Some(k))
                && if exact {
                    text(k, SHEET_FILE_NAME) == l.file.trim()
                        && text(k, SHEET_NAME) == l.name.trim()
                } else {
                    same_place()
                }
        })
    }

    fn read(path: &Path) -> Result<Original> {
        let mut c = Container::open(path)?;
        let data = c
            .stream("/FileHeader")?
            .ok_or_else(|| Error::MissingStream("FileHeader".into()))?;
        let recs = to_props(&split_sch(&data));
        let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
        for (k, p) in recs.iter().enumerate() {
            if let Some(o) = p.int("OWNERINDEX") {
                let o = (o + 1) as usize;
                if o < recs.len() && o != k {
                    children.entry(o).or_default().push(k);
                }
            }
        }
        let mut parts = HashMap::new();
        for (k, p) in recs.iter().enumerate() {
            if p.int("RECORD") != Some(COMPONENT) {
                continue;
            }
            let des = children
                .get(&k)
                .into_iter()
                .flatten()
                .find(|&&c| recs[c].int("RECORD") == Some(DESIGNATOR))
                .map(|&c| recs[c].str("TEXT"))
                .unwrap_or_default();
            parts.insert(
                (
                    des.to_ascii_uppercase(),
                    p.int("CURRENTPARTID").unwrap_or(1),
                ),
                k,
            );
        }
        let additional = match c.stream("/Additional")? {
            Some(a) => to_props(&split_sch(&a)),
            None => Vec::new(),
        };
        let mut o = Original {
            recs,
            parts,
            children,
            additional,
            file_name: path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            base: Vec::new(),
        };
        let mut base = vec![SchRecord::Text(Props::parse(
            "|HEADER=Protel for Windows - Schematic Capture Binary File Version 5.0",
        ))];
        let mut head = o
            .sheet()
            .map(Rec::from_props)
            .unwrap_or_else(|| Rec::new(SHEET));
        head.set("BORDERON", "F");
        base.push(SchRecord::Text(head.props()));
        base.extend(
            o.sheet_params()
                .into_iter()
                .map(|p| SchRecord::Text(p.clone())),
        );
        o.base = base;
        Ok(o)
    }

    /// The record that owns `k`, if any.
    fn owner_of(&self, k: usize) -> Option<usize> {
        let o = (self.recs[k].int("OWNERINDEX")? + 1) as usize;
        (o < self.recs.len() && o != k).then_some(o)
    }

    /// The sheet's own parameters (title block values).
    fn sheet_params(&self) -> Vec<&Props> {
        (0..self.recs.len())
            .filter(|&k| {
                self.recs[k].int("RECORD") == Some(PARAMETER) && self.owner_of(k).is_none()
            })
            .map(|k| &self.recs[k])
            .collect()
    }

    /// Record `k` and everything under it, moved by `shift`, numbered as
    /// if `k` were written at body index `base`.
    fn tree(&self, k: usize, shift: Pt, base: usize) -> Vec<Rec> {
        let mut ks = vec![k];
        self.subtree(k, &mut ks);
        let pos: HashMap<usize, usize> =
            ks.iter().enumerate().map(|(i, &r)| (r, base + i)).collect();
        ks.iter()
            .map(|&r| {
                let mut rec = moved(&self.recs[r], shift);
                if r == k {
                    rec.remove("OWNERINDEX");
                } else if let Some(&n) = self.owner_of(r).and_then(|o| pos.get(&o)) {
                    rec.owner(n);
                }
                rec
            })
            .collect()
    }

    /// What `tree` draws when read on its own, on this file's sheet.
    fn draw(&self, tree: &[Rec]) -> Sheet {
        let mut records = self.base.clone();
        for r in tree {
            records.push(SchRecord::Text(r.props()));
        }
        read_records(&records, String::new(), &self.file_name)
    }

    fn sheet(&self) -> Option<&Props> {
        self.recs.iter().find(|p| p.int("RECORD") == Some(SHEET))
    }

    /// Every record under `k`, depth first.
    fn subtree(&self, k: usize, out: &mut Vec<usize>) {
        for &c in self.children.get(&k).into_iter().flatten() {
            out.push(c);
            self.subtree(c, out);
        }
    }
}

/// A short id in Altium's style, the same for the same seed.
pub(super) fn unique_id(seed: u64) -> String {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
    (0..8)
        .map(|_| {
            x ^= x >> 33;
            x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
            (b'A' + (x % 26) as u8) as char
        })
        .collect()
}

/// `body` sorted into the original file's order: each record goes where
/// the run it belongs to (`marks`: from body index, original index) was in
/// the file, records owned by another go with their owner, and new ones
/// go last in the order they were made. Owner indices follow.
fn in_order(body: Vec<Rec>, marks: &[(usize, Option<usize>)]) -> Vec<Rec> {
    let n = body.len();
    let mut key = vec![(0usize, 0usize); n];
    let mut m = 0;
    for i in 0..n {
        while m + 1 < marks.len() && marks[m + 1].0 <= i {
            m += 1;
        }
        let own = match marks[m].1 {
            Some(k) => (k, 0),
            None => (usize::MAX, i),
        };
        let owner = body[i]
            .get("OWNERINDEX")
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&o| o < i);
        key[i] = owner.map_or(own, |o| key[o]);
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| (key[i], i));
    let mut at = vec![0; n];
    for (new, &old) in order.iter().enumerate() {
        at[old] = new;
    }
    let mut slots: Vec<Option<Rec>> = body.into_iter().map(Some).collect();
    order
        .iter()
        .map(|&old| {
            let mut r = slots[old].take().unwrap_or_default();
            if let Some(o) = r.get("OWNERINDEX").and_then(|v| v.parse::<usize>().ok()) {
                if o < n {
                    r.owner(at[o]);
                }
            }
            r
        })
        .collect()
}

/// A copy of an original record, moved by `shift`.
fn moved(p: &Props, shift: Pt) -> Rec {
    let mut r = Rec::from_props(p);
    if shift == [0.0, 0.0] {
        return r;
    }
    let mut keys: Vec<(String, f64)> = vec![
        ("LOCATION.X".into(), shift[0]),
        ("LOCATION.Y".into(), shift[1]),
        ("CORNER.X".into(), shift[0]),
        ("CORNER.Y".into(), shift[1]),
    ];
    for i in 1..=p.int("LOCATIONCOUNT").unwrap_or(0).max(0) {
        keys.push((format!("X{i}"), shift[0]));
        keys.push((format!("Y{i}"), shift[1]));
    }
    for (k, dv) in keys {
        if p.get(&k).is_some() {
            r.len(&k, len(p, &k) + dv);
        }
    }
    r
}

/// Which of the sheet's wires, junctions, net tags and sheet links a
/// record kept from the original file stands for.
struct Kept {
    wires: Vec<bool>,
    junctions: Vec<bool>,
    tags: Vec<bool>,
    links: Vec<bool>,
    no_erc: Vec<bool>,
    buses: Vec<bool>,
    bus_entries: Vec<bool>,
}

impl Kept {
    fn new(d: &Drawing) -> Kept {
        Kept {
            wires: vec![false; d.wires.len()],
            junctions: vec![false; d.junctions.len()],
            tags: vec![false; d.tags.len()],
            links: vec![false; d.links.len()],
            no_erc: vec![false; d.no_erc.len()],
            buses: vec![false; d.buses.len()],
            bus_entries: vec![false; d.bus_entries.len()],
        }
    }

    /// Marks what `g` holds as kept, if the sheet has all of it free.
    fn claim(&mut self, d: &Drawing, g: &Drawing) -> bool {
        fn pick<T>(
            done: &[bool],
            new: &mut Vec<usize>,
            all: &[T],
            want: impl Fn(&T) -> bool,
        ) -> bool {
            match (0..all.len()).find(|&i| !done[i] && !new.contains(&i) && want(&all[i])) {
                Some(i) => {
                    new.push(i);
                    true
                }
                None => false,
            }
        }
        let same_pts =
            |a: &[Pt], b: &[Pt]| a.len() == b.len() && a.iter().zip(b).all(|(p, q)| close(*p, *q));
        let (mut w, mut j, mut t, mut l) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut x = Vec::new();
        let (mut bs, mut be) = (Vec::new(), Vec::new());
        for gb in &g.buses {
            if !pick(&self.buses, &mut bs, &d.buses, |x| same_pts(x, gb)) {
                return false;
            }
        }
        for ge in &g.bus_entries {
            if !pick(&self.bus_entries, &mut be, &d.bus_entries, |x| {
                same_pts(x, ge)
            }) {
                return false;
            }
        }
        for gx in &g.no_erc {
            if !pick(&self.no_erc, &mut x, &d.no_erc, |m| close(*m, *gx)) {
                return false;
            }
        }
        for gw in &g.wires {
            if !pick(&self.wires, &mut w, &d.wires, |x| same_pts(x, gw)) {
                return false;
            }
        }
        for gj in &g.junctions {
            if !pick(&self.junctions, &mut j, &d.junctions, |x| close(*x, *gj)) {
                return false;
            }
        }
        for gt in &g.tags {
            if !pick(&self.tags, &mut t, &d.tags, |x| {
                x.kind == gt.kind && x.text == gt.text && same_pts(&x.at, &gt.at)
            }) {
                return false;
            }
        }
        for gl in &g.links {
            if !pick(&self.links, &mut l, &d.links, |x| {
                x.file == gl.file
                    && x.name == gl.name
                    && close(x.min, gl.min)
                    && close(x.max, gl.max)
            }) {
                return false;
            }
        }
        for i in w {
            self.wires[i] = true;
        }
        for i in j {
            self.junctions[i] = true;
        }
        for i in t {
            self.tags[i] = true;
        }
        for i in l {
            self.links[i] = true;
        }
        for i in x {
            self.no_erc[i] = true;
        }
        for i in bs {
            self.buses[i] = true;
        }
        for i in be {
            self.bus_entries[i] = true;
        }
        true
    }
}

fn image_name(data: &[u8], n: usize) -> String {
    let ext = if data.starts_with(b"\x89PNG") {
        "png"
    } else if data.starts_with(b"\xff\xd8") {
        "jpg"
    } else {
        "bmp"
    };
    format!("image{n}.{ext}")
}

/// Writes `sheet` as an Altium `.SchDoc`. With `original` (the `.SchDoc`
/// it was read from) parts keep their hidden parameters, library links and
/// models, and the sheet its parameters and settings.
pub fn write_schdoc(sheet: &Sheet, original: Option<&Path>) -> Result<Vec<u8>> {
    let orig = match original {
        Some(p) => Some(Original::read(p)?),
        None => None,
    };
    let d = &sheet.drawing;
    let mut pool = Pool::new(d);
    let mut body: Vec<Rec> = Vec::new();
    let mut fonts = Fonts { list: Vec::new() };
    if let Some(s) = orig.as_ref().and_then(|o| o.sheet()) {
        for i in 1..=s.int("FONTIDCOUNT").unwrap_or(0) {
            fonts.list.push((
                s.int(&format!("SIZE{i}")).unwrap_or(10),
                s.bool(&format!("BOLD{i}")),
                s.bool(&format!("ITALIC{i}")),
                s.get(&format!("FONTNAME{i}"))
                    .unwrap_or("Times New Roman")
                    .to_string(),
            ));
        }
    }
    if fonts.list.is_empty() {
        fonts
            .list
            .push((10, false, false, "Times New Roman".into()));
    }

    // ---- the sheet record (fonts are filled in at the end) ---------------
    let mut head = match orig.as_ref().and_then(|o| o.sheet()) {
        Some(p) => Rec::from_props(p),
        None => {
            let mut r = Rec::new(SHEET);
            r.set("USEMBCS", "T")
                .set("ISBOC", "T")
                .set("HOTSPOTGRIDON", "T")
                .set("HOTSPOTGRIDSIZE", "4")
                .set("SNAPGRIDON", "T")
                .set("SNAPGRIDSIZE", "10")
                .set("VISIBLEGRIDON", "T")
                .set("VISIBLEGRIDSIZE", "10")
                .set("SYSTEMFONT", "1");
            r
        }
    };
    {
        let p = head.props();
        let mut size = if p.bool("USECUSTOMSHEET") {
            [len(&p, "CUSTOMX"), len(&p, "CUSTOMY")]
        } else {
            sheet_size(p.int("SHEETSTYLE").unwrap_or(0))
        };
        if p.int("WORKSPACEORIENTATION") == Some(1) {
            size = [size[1], size[0]];
        }
        if !close(size, d.size) {
            head.set("USECUSTOMSHEET", "T")
                .remove("WORKSPACEORIENTATION");
            head.len("CUSTOMX", d.size[0]).len("CUSTOMY", d.size[1]);
        }
        head.color("AREACOLOR", d.paper);
        // The border, if the sheet shows it.
        let mut with = head.clone();
        with.set("BORDERON", "T");
        let p = with.props();
        let mut g = Drawing {
            size: d.size,
            ..Default::default()
        };
        border(&mut g, &p);
        match pool.find(&g) {
            Some(found) => {
                if let Some(&i) = found.0.first() {
                    if let Some(c) = d.shapes[i].stroke {
                        if with.get("COLOR").is_some() || c != [0, 0, 0] {
                            with.color("COLOR", c);
                        }
                    }
                }
                pool.take(&found);
                head = with;
            }
            None => {
                head.remove("BORDERON");
                head.set("BORDERON", "F");
            }
        }
    }
    body.push(head);
    // Where each run of records came from in the original file, so they
    // can be written back in its order (which is the order they draw in).
    let mut marks: Vec<(usize, Option<usize>)> = vec![(0, Some(0))];
    // Sheet parameters (title block values), as they were.
    let mut kept = Kept::new(d);
    if let Some(o) = &orig {
        let np = o.base.len() - 2;
        for k in 0..o.recs.len() {
            if o.recs[k].int("RECORD") == Some(PARAMETER) && o.owner_of(k).is_none() {
                marks.push((body.len(), Some(k)));
                body.push(Rec::from_props(&o.recs[k]));
            }
        }
        // Every other record of the file that still draws what it drew is
        // kept as it was, with all it holds that a drawing does not.
        for k in 0..o.recs.len() {
            if o.owner_of(k).is_some() {
                continue;
            }
            match o.recs[k].int("RECORD") {
                None | Some(SHEET) | Some(COMPONENT) | Some(PARAMETER) | Some(IMAGE) => continue,
                _ => {}
            }
            let g = o.draw(&o.tree(k, [0.0, 0.0], 1 + np)).drawing;
            if g.shapes.is_empty()
                && g.texts.is_empty()
                && g.buses.is_empty()
                && g.bus_entries.is_empty()
            {
                continue;
            }
            let Some(found) = pool.find(&g) else { continue };
            if !kept.claim(d, &g) {
                continue;
            }
            pool.take(&found);
            let base = body.len();
            marks.push((base, Some(k)));
            body.extend(o.tree(k, [0.0, 0.0], base));
        }
    }
    let np = orig.as_ref().map_or(0, |o| o.base.len() - 2);

    // ---- parts ------------------------------------------------------------
    let mut pins_of: Vec<Vec<usize>> = vec![Vec::new(); d.parts.len()];
    for (i, p) in d.pins.iter().enumerate() {
        if let Some(v) = pins_of.get_mut(p.part as usize) {
            v.push(i);
        }
    }
    for (pi, part) in d.parts.iter().enumerate() {
        let sym = sheet.symbols.get(part.symbol).cloned().unwrap_or_default();
        let des = if sym.designator.is_empty() {
            part.designator.clone()
        } else {
            sym.designator.clone()
        };
        let pid = Some(pi as u32);
        // The designator text, and the unit letter it shows.
        let mut unit = 1i64;
        let mut des_text = None;
        for (ti, t) in d.texts.iter().enumerate() {
            if t.part != pid || pool.text_used[ti] {
                continue;
            }
            if t.text == des {
                des_text = Some(ti);
                break;
            }
            if let Some(rest) = t.text.strip_prefix(des.as_str()) {
                let mut cs = rest.chars();
                if let (Some(c @ 'A'..='Z'), None) = (cs.next(), cs.next()) {
                    unit = (c as u8 - b'A' + 1) as i64;
                    des_text = Some(ti);
                    break;
                }
            }
        }
        let o_comp = orig.as_ref().and_then(|o| {
            o.parts
                .get(&(des.to_ascii_uppercase(), unit))
                .map(|&k| (o, k))
        });
        // Where the part moved to since the file was read: by its first pin.
        let mut shift = [0.0, 0.0];
        if let Some((o, k)) = o_comp {
            let first_old = o
                .children
                .get(&k)
                .into_iter()
                .flatten()
                .map(|&c| &o.recs[c])
                .find(|c| {
                    let u = c.int("OWNERPARTID").unwrap_or(-1);
                    c.int("RECORD") == Some(PIN)
                        && c.int("PINCONGLOMERATE").unwrap_or(0) & 4 == 0
                        && (u <= 0 || u == unit)
                        && c.int("OWNERPARTDISPLAYMODE").unwrap_or(0)
                            == o.recs[k].int("DISPLAYMODE").unwrap_or(0)
                });
            if let (Some(op), Some(&first)) = (first_old, pins_of[pi].first()) {
                let num = op.str("DESIGNATOR");
                let new = pins_of[pi]
                    .iter()
                    .map(|&i| &d.pins[i])
                    .find(|p| p.number == num)
                    .unwrap_or(&d.pins[first]);
                let ob = at(op);
                shift = [new.base[0] - ob[0], new.base[1] - ob[1]];
            }
            // A part that still draws as it did is kept whole, with its
            // other units, display modes and everything else it holds.
            let old = o.draw(&o.tree(k, shift, 1 + np));
            let mut g = old.drawing;
            for s in &mut g.shapes {
                s.part = s.part.map(|_| pi as u32);
            }
            for t in &mut g.texts {
                t.part = t.part.map(|_| pi as u32);
            }
            let same = old.symbols.first().is_some_and(|o| {
                o.designator == sym.designator
                    && o.value == sym.value
                    && o.footprint == sym.footprint
                    && o.library_ref == sym.library_ref
                    && o.description == sym.description
            });
            if same && g.pins.len() == pins_of[pi].len() {
                if let Some(found) = pool.find(&g) {
                    pool.take(&found);
                    let base = body.len();
                    marks.push((base, Some(k)));
                    body.extend(o.tree(k, shift, base));
                    continue;
                }
            }
        }
        let ci = body.len();
        marks.push((ci, o_comp.map(|(_, k)| k)));
        let mut comp = match o_comp {
            Some((o, k)) => Rec::from_props(&o.recs[k]),
            None => {
                let mut r = Rec::new(COMPONENT);
                r.set("LIBREFERENCE", sym.library_ref.clone())
                    .set("DESIGNITEMID", sym.library_ref.clone())
                    .set("DISPLAYMODECOUNT", "1")
                    .set("LIBRARYPATH", "*")
                    .set("SOURCELIBRARYNAME", "*")
                    .set("TARGETFILENAME", "*")
                    .set("AREACOLOR", "11599871")
                    .set("COLOR", "128")
                    .set("PARTIDLOCKED", "F")
                    .set("UNIQUEID", unique_id(pi as u64 + 1));
                r
            }
        };
        if !sym.description.is_empty() {
            comp.set("COMPONENTDESCRIPTION", sym.description.clone());
        }
        comp.set("OWNERPARTID", "-1")
            .set("CURRENTPARTID", unit.to_string())
            .set("DISPLAYMODE", "0");
        let count = comp.props().int("PARTCOUNT").unwrap_or(2).max(
            if des_text.is_some_and(|t| d.texts[t].text != des) {
                (unit + 1).max(3)
            } else {
                2
            },
        );
        comp.set("PARTCOUNT", count.to_string());
        comp.set("ALLPINCOUNT", pins_of[pi].len().to_string());
        if let Some((o, k)) = o_comp {
            let oa = at(&o.recs[k]);
            comp.at([oa[0] + shift[0], oa[1] + shift[1]]);
        } else {
            let a = pins_of[pi]
                .first()
                .map(|&i| d.pins[i].at)
                .unwrap_or(part.min);
            comp.at(a);
        }
        body.push(comp);

        // Designator.
        let mut drec = Rec::new(DESIGNATOR);
        drec.owner(ci)
            .set("OWNERPARTID", "-1")
            .set("NAME", "Designator")
            .set("TEXT", des.clone())
            .set("READONLYSTATE", "1");
        match des_text {
            Some(ti) => {
                let t = &d.texts[ti];
                text_fields(&mut drec, t, &mut fonts);
                pool.text_used[ti] = true;
            }
            None => {
                drec.at(part.min).set("ISHIDDEN", "T");
            }
        }
        body.push(drec);

        // Parameters: visible ones from the part's texts, hidden ones from
        // the file it came from.
        let mut named: Vec<String> = Vec::new();
        let old_visible: Vec<&Props> = match o_comp {
            Some((o, k)) => o
                .children
                .get(&k)
                .into_iter()
                .flatten()
                .map(|&c| &o.recs[c])
                .filter(|c| c.int("RECORD") == Some(PARAMETER) && !c.bool("ISHIDDEN"))
                .collect(),
            None => Vec::new(),
        };
        for ti in 0..d.texts.len() {
            let t = &d.texts[ti];
            if t.part != pid || pool.text_used[ti] {
                continue;
            }
            let from_old = old_visible.iter().find(|c| {
                let v = c.str("TEXT");
                !named.contains(&c.str("NAME").to_ascii_uppercase())
                    && (v == t.text
                        || (c.bool("SHOWNAME") && t.text == format!("{}: {v}", c.str("NAME"))))
            });
            let (name, show_name, value) = match from_old {
                Some(c) => (c.str("NAME"), c.bool("SHOWNAME"), c.str("TEXT")),
                None if Some(&t.text) == sym.value.as_ref()
                    && !named.contains(&"COMMENT".to_string()) =>
                {
                    ("Comment".to_string(), false, t.text.clone())
                }
                None => continue,
            };
            let mut r = Rec::new(PARAMETER);
            r.owner(ci)
                .set("OWNERPARTID", "-1")
                .set("NAME", name.clone())
                .set("TEXT", value)
                .flag("SHOWNAME", show_name);
            text_fields(&mut r, t, &mut fonts);
            named.push(name.to_ascii_uppercase());
            pool.text_used[ti] = true;
            body.push(r);
        }
        let mut models = false;
        if let Some((o, k)) = o_comp {
            // Hidden parameters and the model list, moved with the part.
            let mut sub = Vec::new();
            for &c in o.children.get(&k).into_iter().flatten() {
                let p = &o.recs[c];
                let kind = p.int("RECORD");
                let hidden_param = kind == Some(PARAMETER)
                    && (p.bool("ISHIDDEN") || p.get("LOCATION.X").is_none())
                    && !named.contains(&p.str("NAME").to_ascii_uppercase());
                let unit_of = p.int("OWNERPARTID").unwrap_or(-1);
                let mode = p.int("OWNERPARTDISPLAYMODE").unwrap_or(0);
                let other = (unit_of > 0 && unit_of != unit)
                    || mode != o.recs[k].int("DISPLAYMODE").unwrap_or(0);
                if hidden_param || kind == Some(44) || other {
                    sub.push(c);
                    if kind == Some(44) {
                        models = true;
                        o.subtree(c, &mut sub);
                    }
                }
            }
            let mut map: HashMap<usize, usize> = HashMap::new();
            map.insert(k, ci);
            for c in sub {
                let p = &o.recs[c];
                let mut r = moved(p, shift);
                // What the sheet changed since: the value and the footprint.
                if p.int("RECORD") == Some(PARAMETER) && p.str("NAME").eq_ignore_ascii_case("VALUE")
                {
                    if let Some(v) = &sym.value {
                        r.set("TEXT", v.clone());
                    }
                }
                if p.int("RECORD") == Some(IMPLEMENTATION)
                    && p.str("MODELTYPE").eq_ignore_ascii_case("PCBLIB")
                    && p.bool("ISCURRENT")
                    && !sym.footprint.is_empty()
                    && p.str("MODELNAME") != sym.footprint
                {
                    r.set("MODELNAME", sym.footprint.clone());
                    if p.get("MODELDATAFILEENTITY0").is_some() {
                        r.set("MODELDATAFILEENTITY0", sym.footprint.clone());
                    }
                }
                let owner = (p.int("OWNERINDEX").unwrap_or(-1) + 1) as usize;
                match map.get(&owner) {
                    Some(&n) => {
                        r.owner(n);
                    }
                    None => continue,
                }
                if p.int("RECORD") == Some(PARAMETER) {
                    named.push(p.str("NAME").to_ascii_uppercase());
                }
                map.insert(c, body.len());
                body.push(r);
            }
        }
        for (name, v) in [
            (
                "Comment",
                sym.value.clone().unwrap_or_else(|| sym.library_ref.clone()),
            ),
            ("Value", sym.value.clone().unwrap_or_default()),
        ] {
            if v.is_empty() || named.contains(&name.to_ascii_uppercase()) {
                continue;
            }
            let mut r = Rec::new(PARAMETER);
            r.owner(ci)
                .set("OWNERPARTID", "-1")
                .at(part.min)
                .set("ISHIDDEN", "T")
                .set("NAME", name)
                .set("TEXT", v);
            body.push(r);
        }
        if !models && !sym.footprint.is_empty() {
            let li = body.len();
            let mut l = Rec::new(44);
            l.owner(ci);
            body.push(l);
            let mi = body.len();
            let mut m = Rec::new(IMPLEMENTATION);
            m.owner(li)
                .set("USECOMPONENTLIBRARY", "T")
                .set("MODELNAME", sym.footprint.clone())
                .set("MODELTYPE", "PCBLIB")
                .set("DATAFILECOUNT", "1")
                .set("MODELDATAFILEENTITY0", sym.footprint.clone())
                .set("MODELDATAFILEKIND0", "PCBLib")
                .set("ISCURRENT", "T")
                .set("UNIQUEID", unique_id(1000 + pi as u64));
            body.push(m);
            for kind in [46, 48] {
                let mut r = Rec::new(kind);
                r.owner(mi);
                body.push(r);
            }
        }

        // Pins: the record that draws each pin's line, name, number and edge
        // marks as found on the sheet.
        for &i in &pins_of[pi] {
            let p = &d.pins[i];
            let v = [p.at[0] - p.base[0], p.at[1] - p.base[1]];
            let length = v[0].hypot(v[1]);
            let orient = if v[0].abs() >= v[1].abs() {
                if v[0] >= 0.0 {
                    0
                } else {
                    2
                }
            } else if v[1] >= 0.0 {
                1
            } else {
                3
            };
            let mut best: Option<(Rec, Found)> = None;
            for combo in 0..16u8 {
                let mut r = Rec::new(PIN);
                r.owner(ci)
                    .set("OWNERPARTID", unit.to_string())
                    .at(p.base)
                    .len("PINLENGTH", length)
                    .set("NAME", p.name.clone())
                    .set("DESIGNATOR", p.number.clone())
                    .set("ELECTRICAL", p.kind.altium_number().to_string());
                let mut flags = orient;
                if combo & 1 != 0 {
                    flags |= 0x08;
                }
                if combo & 2 != 0 {
                    flags |= 0x10;
                }
                r.set("PINCONGLOMERATE", flags.to_string());
                if combo & 4 != 0 {
                    r.set("SYMBOL_OUTEREDGE", "1");
                }
                if combo & 8 != 0 {
                    r.set("SYMBOL_INNEREDGE", "3");
                }
                let props = r.props();
                let g = draw(pid, |b, k| pin(b, k, &props));
                if let Some(found) = pool.find(&g) {
                    let n = found.0.len() + found.1.len();
                    if best
                        .as_ref()
                        .is_none_or(|b| b.1 .0.len() + b.1 .1.len() < n)
                    {
                        best = Some((r, found));
                    }
                }
            }
            let rec = match best {
                Some((mut r, found)) => {
                    if let Some(c) = found.0.first().and_then(|&s| d.shapes[s].stroke) {
                        r.color("COLOR", c);
                    }
                    pool.take(&found);
                    r
                }
                None => {
                    let mut r = Rec::new(PIN);
                    r.owner(ci)
                        .set("OWNERPARTID", unit.to_string())
                        .at(p.base)
                        .len("PINLENGTH", length)
                        .set("NAME", p.name.clone())
                        .set("DESIGNATOR", p.number.clone())
                        .set("ELECTRICAL", p.kind.altium_number().to_string())
                        .set("PINCONGLOMERATE", (orient | 0x18).to_string());
                    r
                }
            };
            body.push(rec);
        }
        // The part's own graphics are written further down, once every
        // net tag and junction has taken what it draws.
        let _ = ci;
    }
    let comp_index: Vec<usize> = {
        let mut v = Vec::new();
        for (k, r) in body.iter().enumerate() {
            if r.get("RECORD") == Some("1") {
                v.push(k);
            }
        }
        v
    };

    marks.push((body.len(), None));

    // ---- wiring -----------------------------------------------------------
    for (wi, w) in d.wires.iter().enumerate() {
        if kept.wires[wi] {
            continue;
        }
        let mut r = Rec::new(WIRE);
        r.set("OWNERPARTID", "-1").points(w);
        let found = d
            .shapes
            .iter()
            .enumerate()
            .find(|(i, s)| s.wire == Some(wi as u32) && !pool.shape_used[*i]);
        match found {
            Some((i, s)) => {
                r.set("LINEWIDTH", width_code(s.width).max(1).to_string());
                if let Some(c) = s.stroke {
                    r.color("COLOR", c);
                }
                pool.shape_used[i] = true;
            }
            None => {
                r.set("LINEWIDTH", "1").set("COLOR", "8388608");
            }
        }
        body.push(r);
    }
    for (ji, &j) in d.junctions.iter().enumerate() {
        if kept.junctions[ji] {
            continue;
        }
        let mut r = Rec::new(JUNCTION);
        r.set("OWNERPARTID", "-1").at(j);
        let g = draw(None, |b, _| {
            b.d.shapes.push(SchShape {
                geom: SchGeom::Arc {
                    c: j,
                    r: [20.0, 20.0],
                    start: 0.0,
                    end: 360.0,
                },
                width: 0.0,
                stroke: None,
                fill: Some([0, 0, 0]),
                dashed: false,
                part: None,
                wire: None,
                tag: None,
            })
        });
        if let Some(found) = pool.find(&g) {
            if let Some(c) = d.shapes[found.0[0]].fill {
                r.color("COLOR", c);
            }
            pool.take(&found);
        }
        body.push(r);
    }

    for (xi, &x) in d.no_erc.iter().enumerate() {
        if kept.no_erc[xi] {
            continue;
        }
        let mut r = Rec::new(NO_ERC);
        r.set("OWNERPARTID", "-1")
            .at(x)
            .set("ISACTIVE", "T")
            .set("SYMBOL", "Thin Cross")
            .set("COLOR", "255");
        let g = trace_core::sch_select::no_erc_drawing(x);
        if let Some(found) = pool.find(&g) {
            pool.take(&found);
        }
        body.push(r);
    }

    for (bi, bus) in d.buses.iter().enumerate() {
        if kept.buses[bi] {
            continue;
        }
        let mut r = Rec::new(BUS);
        r.set("OWNERPARTID", "-1")
            .points(bus)
            .set("LINEWIDTH", "2")
            .set("COLOR", "8388608");
        body.push(r);
    }
    for (ei, e) in d.bus_entries.iter().enumerate() {
        if kept.bus_entries[ei] {
            continue;
        }
        let mut r = Rec::new(BUS_ENTRY);
        r.set("OWNERPARTID", "-1")
            .at(e[0])
            .corner(e[1])
            .set("LINEWIDTH", "1")
            .set("COLOR", "8388608");
        body.push(r);
    }

    // ---- net tags ---------------------------------------------------------
    let mut sheet_boxes: Vec<(usize, Pt, Pt)> = Vec::new();
    // The records changed symbols had, for what a drawing does not hold.
    let mut was: Vec<Option<usize>> = vec![None; d.links.len()];
    for exact in [true, false] {
        for (li, l) in d.links.iter().enumerate() {
            if !kept.links[li] && was[li].is_none() {
                was[li] = orig.as_ref().and_then(|o| o.sheet_symbol(l, exact, &was));
            }
        }
    }
    let mut was_of: HashMap<usize, usize> = HashMap::new();
    for (li, link) in d.links.iter().enumerate() {
        if kept.links[li] {
            continue;
        }
        let mut r = Rec::new(SHEET_SYMBOL);
        r.set("OWNERPARTID", "-1")
            .at([link.min[0], link.max[1]])
            .len("XSIZE", link.max[0] - link.min[0])
            .len("YSIZE", link.max[1] - link.min[1])
            .set("ISSOLID", "T")
            .set("UNIQUEID", unique_id(5000 + body.len() as u64));
        if let (Some(o), Some(k)) = (&orig, was[li]) {
            r.copy(&o.recs[k], &["UNIQUEID", "SYMBOLTYPE"]);
            was_of.insert(body.len(), k);
        }
        let props = r.props();
        let (mn, mx) = (link.min, link.max);
        let g = draw(None, |b, k| {
            b.shape(k, rect(mn, mx, [0.0, 0.0]), &props, true)
        });
        if let Some(found) = pool.find(&g) {
            let s = &d.shapes[found.0[0]];
            if let Some(c) = s.stroke {
                r.color("COLOR", c);
            }
            match s.fill {
                Some(c) => {
                    r.color("AREACOLOR", c);
                }
                None => {
                    r.remove("ISSOLID");
                }
            }
            r.set("LINEWIDTH", width_code(s.width).to_string());
            pool.take(&found);
        }
        let si = body.len();
        body.push(r);
        sheet_boxes.push((si, link.min, link.max));
        // Its file name, and its name: the free texts above the box.
        let mut fname = Rec::new(SHEET_FILE_NAME);
        fname
            .owner(si)
            .set("OWNERPARTID", "-1")
            .set("TEXT", link.file.clone());
        let own = d.symbol_texts(li);
        let ft = own[1].filter(|&i| !pool.text_used[i]);
        match ft {
            Some(i) => {
                text_fields(&mut fname, &d.texts[i], &mut fonts);
                pool.text_used[i] = true;
            }
            None => {
                fname
                    .at([link.min[0], link.min[1] - 100.0])
                    .set("ISHIDDEN", "T");
            }
        }
        let nt = own[0].filter(|&i| !pool.text_used[i]).or_else(|| {
            // A sheet saved before symbols held their names.
            (0..d.texts.len()).find(|&i| {
                let t = &d.texts[i];
                link.name.is_empty()
                    && !pool.text_used[i]
                    && t.part.is_none()
                    && t.at[0] >= link.min[0] - 1.0
                    && t.at[0] <= link.max[0]
                    && t.at[1] >= link.max[1]
                    && t.at[1] <= link.max[1] + 200.0
            })
        });
        let mut sname = Rec::new(SHEET_NAME);
        sname.owner(si).set("OWNERPARTID", "-1");
        match nt {
            Some(i) => {
                sname.set("TEXT", d.texts[i].text.clone());
                text_fields(&mut sname, &d.texts[i], &mut fonts);
                pool.text_used[i] = true;
            }
            None => {
                let stem = link
                    .file
                    .rsplit_once('.')
                    .map(|s| s.0)
                    .unwrap_or(&link.file);
                let name = if link.name.is_empty() {
                    stem
                } else {
                    &link.name
                };
                sname
                    .set("TEXT", name.to_string())
                    .at([link.min[0], link.max[1] + 50.0])
                    .set("ISHIDDEN", "T");
            }
        }
        body.push(sname);
        body.push(fname);
    }
    for (ti, tag) in d.tags.iter().enumerate() {
        if kept.tags[ti] {
            continue;
        }
        let Some(&loc) = tag.at.first() else { continue };
        match tag.kind {
            TagKind::Label => {
                let mut r = Rec::new(NET_LABEL);
                r.set("OWNERPARTID", "-1")
                    .at(loc)
                    .set("TEXT", tag.text.clone());
                match tag
                    .graphic
                    .map(|g| g as usize)
                    .filter(|&g| g < d.texts.len())
                {
                    Some(g) => {
                        let t = &d.texts[g];
                        r.set("ORIENTATION", t.rot.to_string())
                            .set("JUSTIFICATION", t.just.to_string());
                        let f = fonts.id(t);
                        r.set("FONTID", f.to_string()).color("COLOR", t.color);
                        pool.text_used[g] = true;
                    }
                    None => {
                        r.set("COLOR", "128");
                    }
                }
                body.push(r);
            }
            TagKind::Power => body.push(power_rec(&mut pool, &mut fonts, tag, loc)),
            TagKind::Directive => {
                // A Parameter Set directive with a ClassName parameter, as
                // Altium's Place > Directives > Net Class makes.
                let si = body.len();
                // Its stem and ring are the record's own drawing.
                for (i, sh) in d.shapes.iter().enumerate() {
                    if sh.tag == Some(ti as u32) {
                        pool.shape_used[i] = true;
                    }
                }
                let mut r = Rec::new(PARAMETER_SET);
                r.set("OWNERPARTID", "-1")
                    .at(loc)
                    .set("ORIENTATION", directive_orientation(d, ti, loc))
                    .set("COLOR", "255")
                    .set(
                        "NAME",
                        if tag.text.is_empty() {
                            "Directive".to_string()
                        } else {
                            tag.text.clone()
                        },
                    );
                if let Some(g) = tag
                    .graphic
                    .map(|g| g as usize)
                    .filter(|&g| g < d.texts.len())
                {
                    pool.text_used[g] = true;
                }
                body.push(r);
                let class =
                    (!tag.text.trim().is_empty()).then_some(("ClassName", tag.text.as_str()));
                let rest = tag.params.iter().map(|(n, v)| (n.as_str(), v.as_str()));
                for (name, text) in class.into_iter().chain(rest) {
                    let mut c = Rec::new(PARAMETER);
                    c.owner(si)
                        .set("OWNERPARTID", "-1")
                        .at(loc)
                        .set("NAME", name.to_string())
                        .set("TEXT", text.to_string())
                        .set("ISHIDDEN", "T");
                    body.push(c);
                }
            }
            TagKind::Port => {
                let mut r = port_rec(&mut pool, &mut fonts, tag);
                if let Some(kind) = harness_type_of(d, ti) {
                    r.set("HARNESSTYPE", kind);
                }
                body.push(r);
            }
            TagKind::SheetEntry => {
                let near = |a: f64, b: f64| (a - b).abs() < 0.01;
                let within = |v: f64, lo: f64, hi: f64| v >= lo - 0.01 && v <= hi + 0.01;
                let Some(&(si, min, max)) = sheet_boxes.iter().find(|(_, mn, mx)| {
                    ((near(loc[0], mn[0]) || near(loc[0], mx[0])) && within(loc[1], mn[1], mx[1]))
                        || ((near(loc[1], mn[1]) || near(loc[1], mx[1]))
                            && within(loc[0], mn[0], mx[0]))
                }) else {
                    continue;
                };
                let (side, dist) = if (loc[0] - min[0]).abs() < 0.01 {
                    (0, max[1] - loc[1])
                } else if (loc[0] - max[0]).abs() < 0.01 {
                    (1, max[1] - loc[1])
                } else if (loc[1] - max[1]).abs() < 0.01 {
                    (2, loc[0] - min[0])
                } else {
                    (3, loc[0] - min[0])
                };
                let units = (dist / 100.0).floor();
                let frac = ((dist - units * 100.0) * 10_000.0).round() as i64;
                let mut r = Rec::new(SHEET_ENTRY);
                r.owner(si)
                    .set("OWNERPARTID", "-1")
                    .set("SIDE", side.to_string())
                    .set("DISTANCEFROMTOP", (units as i64).to_string())
                    .set("NAME", tag.text.clone())
                    .set("IOTYPE", "0")
                    .set("STYLE", "0")
                    .set("ARROWKIND", "Block & Triangle");
                if frac != 0 {
                    r.set("DISTANCEFROMTOP_FRAC1", frac.to_string());
                }
                if let (Some(o), Some(&k)) = (&orig, was_of.get(&si)) {
                    let old = (o.children.get(&k).into_iter().flatten()).find(|&&c| {
                        o.recs[c].int("RECORD") == Some(SHEET_ENTRY)
                            && o.recs[c].str("NAME") == tag.text
                    });
                    if let Some(&c) = old {
                        let keys = ["IOTYPE", "STYLE", "ARROWKIND", "HARNESSTYPE", "UNIQUEID"];
                        r.copy(&o.recs[c], &keys);
                    }
                }
                // Draw it as the reader would, to find its glyph and text.
                for id in candidate_fonts(&pool, &tag.text, &mut fonts) {
                    let mut c = r.clone();
                    c.set("TEXTFONTID", id.to_string());
                    let props = c.props();
                    let g = draw(None, |b, k| sheet_entry(b, k, &props, min, max));
                    if let Some(found) = pool.find(&g) {
                        if let Some(s) = found.0.first().map(|&i| &d.shapes[i]) {
                            if let Some(col) = s.stroke {
                                c.color("COLOR", col);
                            }
                            if let Some(col) = s.fill {
                                c.color("AREACOLOR", col);
                            }
                        }
                        if let Some(&t) = found.1.first() {
                            c.color("TEXTCOLOR", d.texts[t].color);
                        }
                        pool.take(&found);
                        r = c;
                        break;
                    }
                }
                body.push(r);
            }
        }
    }

    // Blankets, kept in the side stream, where they still are.
    let mut extra: Vec<Rec> = Vec::new();
    if let Some(o) = &orig {
        for p in &o.additional {
            if p.int("RECORD") != Some(BLANKET) {
                continue;
            }
            let g = Drawing {
                shapes: vec![blanket(p)],
                ..Default::default()
            };
            if let Some(found) = pool.find(&g) {
                pool.take(&found);
                extra.push(Rec::from_props(p));
            }
        }
    }

    // ---- what is left: graphics and text ----------------------------------
    // Text frames first, so each claims the box it is drawn in.
    let mut frames: Vec<(usize, Rec)> = Vec::new();
    for (i, t) in d.texts.iter().enumerate() {
        if !pool.text_used[i] && (t.wrap.is_some() || t.text.contains('\n')) {
            frames.push((i, frame_rec(&mut pool, t, &mut fonts)));
            pool.text_used[i] = true;
        }
    }
    // Part graphics go under their component.
    let mut owned: Vec<Rec> = Vec::new();
    for (i, s) in d.shapes.iter().enumerate() {
        if pool.shape_used[i] {
            continue;
        }
        let (owner, unit) = match s.part.and_then(|p| comp_index.get(p as usize)) {
            Some(&c) => (
                Some(c),
                body[c].get("CURRENTPARTID").unwrap_or("1").to_string(),
            ),
            None => (None, "-1".to_string()),
        };
        let mut r = shape_rec(s);
        r.set("OWNERPARTID", unit);
        if let Some(c) = owner {
            r.owner(c).set("ISNOTACCESIBLE", "T");
        }
        owned.push(r);
    }
    let mut frames = frames.into_iter().peekable();
    for (i, t) in d.texts.iter().enumerate() {
        let framed = frames.next_if(|(f, _)| *f == i).map(|(_, r)| r);
        if pool.text_used[i] && framed.is_none() {
            continue;
        }
        let (owner, unit) = match t.part.and_then(|p| comp_index.get(p as usize)) {
            Some(&c) => (
                Some(c),
                body[c].get("CURRENTPARTID").unwrap_or("1").to_string(),
            ),
            None => (None, "-1".to_string()),
        };
        let mut r = if let Some(r) = framed {
            r
        } else {
            let mut r = Rec::new(LABEL);
            r.set("TEXT", t.text.clone());
            text_fields(&mut r, t, &mut fonts);
            r
        };
        r.set("OWNERPARTID", unit);
        if let Some(c) = owner {
            r.owner(c);
        }
        owned.push(r);
    }
    // Pictures, kept in the Storage stream.
    let mut store: Vec<(String, &[u8])> = Vec::new();
    for (n, im) in d.images.iter().enumerate() {
        // A picture kept from the original keeps its name.
        let kept_as = body.iter().find_map(|r| {
            if r.get("RECORD") != Some("30") {
                return None;
            }
            let p = r.props();
            let (a, c) = (at(&p), corner(&p));
            let (mn, mx) = (
                [a[0].min(c[0]), a[1].min(c[1])],
                [a[0].max(c[0]), a[1].max(c[1])],
            );
            let name = p.str("FILENAME");
            (close(mn, im.min) && close(mx, im.max) && !store.iter().any(|(s, _)| *s == name))
                .then_some(name)
        });
        if let Some(name) = kept_as {
            store.push((name, im.data.as_slice()));
            continue;
        }
        let name = image_name(&im.data, n + 1);
        let mut r = Rec::new(IMAGE);
        r.set("OWNERPARTID", "-1")
            .at(im.min)
            .corner(im.max)
            .set("EMBEDIMAGE", "T")
            .flag("KEEPASPECT", im.keep_aspect)
            .set("FILENAME", name.clone());
        owned.push(r);
        store.push((name, im.data.as_slice()));
    }
    body.extend(owned);

    // ---- the original order, then fonts and the file -------------------------
    let mut body = in_order(body, &marks);

    let head = &mut body[0];
    let old: Vec<String> = head
        .0
        .iter()
        .map(|(k, _)| k.clone())
        .filter(|k| {
            // Rotation, underline and strike-out of the file's own fonts stay.
            ["SIZE", "BOLD", "ITALIC", "FONTNAME"]
                .iter()
                .any(|f| k.strip_prefix(f).is_some_and(|n| n.parse::<u32>().is_ok()))
        })
        .collect();
    for k in old {
        head.remove(&k);
    }
    head.set("FONTIDCOUNT", fonts.list.len().to_string());
    for (i, f) in fonts.list.iter().enumerate() {
        let n = i + 1;
        head.set(&format!("SIZE{n}"), f.0.to_string());
        if f.1 {
            head.set(&format!("BOLD{n}"), "T");
        }
        if f.2 {
            head.set(&format!("ITALIC{n}"), "T");
        }
        head.set(&format!("FONTNAME{n}"), f.3.clone());
    }

    let mut stream = framed(
        format!(
            "|HEADER=Protel for Windows - Schematic Capture Binary File Version 5.0|WEIGHT={}|MINORVERSION=10|UNIQUEID={}",
            body.len(),
            unique_id(sheet.name.len() as u64 + body.len() as u64)
        )
        .as_bytes(),
    );
    for r in &body {
        stream.extend(framed(&r.bytes()));
    }
    let mut storage = framed(format!("|HEADER=Icon storage|WEIGHT={}", store.len()).as_bytes());
    for (name, data) in &store {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(data)?;
        let z = z.finish()?;
        let mut e = vec![0xD0u8, name.len().min(255) as u8];
        e.extend(name.bytes().take(255));
        e.extend((z.len() as u32).to_le_bytes());
        e.extend(&z);
        storage.extend(((e.len() as u32) | 0x0100_0000).to_le_bytes());
        storage.extend(e);
    }
    let first = extra.len();
    extra.extend(harness_recs(
        d,
        orig.as_ref().map(|o| o.additional.as_slice()),
        first,
    ));
    let mut additional =
        framed(b"|HEADER=Protel for Windows - Schematic Capture Binary File Version 5.0");
    for r in &extra {
        additional.extend(framed(&r.bytes()));
    }

    let mut cf = cfb::CompoundFile::create(Cursor::new(Vec::new()))?;
    cf.create_stream("/FileHeader")?.write_all(&stream)?;
    cf.create_stream("/Storage")?.write_all(&storage)?;
    cf.create_stream("/Additional")?.write_all(&additional)?;
    cf.flush()?;
    Ok(cf.into_inner().into_inner())
}

/// The harness type a port's or sheet entry's bundle carries: the type
/// of the first harness connector on it.
fn harness_type_of(d: &Drawing, tag: usize) -> Option<String> {
    let b = d.bundles.iter().find(|b| b.tags.contains(&(tag as u32)))?;
    b.harnesses
        .iter()
        .filter_map(|&h| d.harnesses.get(h as usize))
        .map(|h| h.kind.trim().to_string())
        .find(|k| !k.is_empty())
}

/// The sheet's harness connectors (with their entries and type) and
/// signal harnesses, as records of the Additional stream that follow
/// `first` records there. A connector or line the original file had in
/// the same place keeps its colours, fonts and id.
fn harness_recs(d: &Drawing, old: Option<&[Props]>, first: usize) -> Vec<Rec> {
    let old = old.unwrap_or(&[]);
    let kind = |p: &Props| p.int("RECORD");
    let mut out: Vec<Rec> = Vec::new();
    let children = |k: usize, want: i64| -> Vec<&Props> {
        old.iter()
            .filter(|c| {
                kind(c) == Some(want) && c.int("OWNERINDEX").map(|o| (o + 1) as usize) == Some(k)
            })
            .collect()
    };
    let mut used = vec![false; old.len()];
    for (hi, h) in d.harnesses.iter().enumerate() {
        let top_left = [h.min[0], h.max[1]];
        let size = [h.max[0] - h.min[0], h.max[1] - h.min[1]];
        let found = (0..old.len()).find(|&k| {
            !used[k] && kind(&old[k]) == Some(HARNESS_CONNECTOR) && close(at(&old[k]), top_left)
        });
        let mut r = match found {
            Some(k) => {
                used[k] = true;
                Rec::from_props(&old[k])
            }
            None => {
                let mut r = Rec::new(HARNESS_CONNECTOR);
                r.set("OWNERPARTID", "-1")
                    .set("COLOR", "8388736")
                    .set("AREACOLOR", "16767708")
                    .set("LINEWIDTH", "1")
                    .set("UNIQUEID", unique_id(9000 + hi as u64));
                r
            }
        };
        r.remove("OWNERINDEX");
        r.at(top_left)
            .len("XSIZE", size[0])
            .len("YSIZE", size[1])
            .len("PRIMARYCONNECTIONPOSITION", h.primary)
            .set("INDEXINSHEET", "-1");
        // The record's place in the stream (owners count from 0 after
        // the stream's header record).
        let own = first + out.len();
        out.push(r);
        let old_entries = found
            .map(|k| children(k, HARNESS_ENTRY))
            .unwrap_or_default();
        for (ei, e) in h.entries.iter().enumerate() {
            let mut r = match old_entries.iter().find(|p| p.str("NAME") == e.name) {
                Some(p) => Rec::from_props(p),
                None => {
                    let mut r = Rec::new(HARNESS_ENTRY);
                    r.set("OWNERPARTID", "-1")
                        .set("COLOR", "8388736")
                        .set("AREACOLOR", "16767708")
                        .set("TEXTCOLOR", "8388736")
                        .set("TEXTFONTID", "1")
                        .set("TEXTSTYLE", "Full")
                        .set("UNIQUEID", unique_id(9500 + hi as u64 * 64 + ei as u64));
                    r
                }
            };
            let units = (e.dist / 100.0).floor();
            let frac = ((e.dist - units * 100.0) * 10_000.0).round() as i64;
            r.remove("DISTANCEFROMTOP_FRAC1");
            r.set("OWNERINDEX", own.to_string())
                .set("SIDE", e.side.to_string())
                .set("DISTANCEFROMTOP", (units as i64).to_string())
                .set("NAME", e.name.clone());
            if frac != 0 {
                r.set("DISTANCEFROMTOP_FRAC1", frac.to_string());
            }
            out.push(r);
        }
        let old_type = found.and_then(|k| children(k, HARNESS_TYPE).into_iter().next());
        let mut t = match old_type {
            Some(p) => Rec::from_props(p),
            None => {
                let mut t = Rec::new(HARNESS_TYPE);
                t.set("OWNERPARTID", "-1")
                    .set("COLOR", "8388736")
                    .set("FONTID", "1")
                    .set("UNIQUEID", unique_id(9900 + hi as u64));
                t
            }
        };
        t.set("OWNERINDEX", own.to_string())
            .set("TEXT", h.kind.clone())
            .at([h.min[0], h.max[1] + 20.0]);
        out.push(t);
    }
    for (si, line) in d.signal_harnesses.iter().enumerate() {
        let found = (0..old.len()).find(|&k| {
            !used[k] && kind(&old[k]) == Some(SIGNAL_HARNESS) && same_pts(&points(&old[k]), line)
        });
        let mut r = match found {
            Some(k) => {
                used[k] = true;
                Rec::from_props(&old[k])
            }
            None => {
                let mut r = Rec::new(SIGNAL_HARNESS);
                r.set("OWNERPARTID", "-1")
                    .set("COLOR", "8388736")
                    .set("LINEWIDTH", "2")
                    .set("UNIQUEID", unique_id(9950 + si as u64));
                r
            }
        };
        r.points(line);
        out.push(r);
    }
    out
}

/// Location, orientation, justification, font and colour of a text.
fn text_fields(r: &mut Rec, t: &SchText, fonts: &mut Fonts) {
    r.at(t.at)
        .set("ORIENTATION", t.rot.to_string())
        .set("JUSTIFICATION", t.just.to_string())
        .set("FONTID", fonts.id(t).to_string())
        .color("COLOR", t.color);
}

/// Font ids that may draw a text: those of unused texts with these words.
fn candidate_fonts(pool: &Pool, text: &str, fonts: &mut Fonts) -> Vec<usize> {
    let mut ids: Vec<usize> = Vec::new();
    for (i, t) in pool.d.texts.iter().enumerate() {
        if !pool.text_used[i] && t.text == text {
            let id = fonts.id(t);
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    if ids.is_empty() {
        ids.push(1);
    }
    ids
}

fn power_rec(pool: &mut Pool, fonts: &mut Fonts, tag: &trace_core::NetTag, loc: Pt) -> Rec {
    let d = pool.d;
    let mut base = Rec::new(POWER_PORT);
    base.set("OWNERPARTID", "-1")
        .at(loc)
        .set("TEXT", tag.text.clone())
        .set(
            "UNIQUEID",
            unique_id(
                (key(loc).0 as u64)
                    .wrapping_mul(31)
                    .wrapping_add(key(loc).1 as u64),
            ),
        );
    let ids = candidate_fonts(pool, &tag.text, fonts);
    let mut best: Option<(Rec, Found)> = None;
    for show in [true, false] {
        for style in 0..=10 {
            for orient in 0..4 {
                for &id in if show { &ids[..] } else { &ids[..1] } {
                    let mut r = base.clone();
                    r.set("STYLE", style.to_string())
                        .set("ORIENTATION", orient.to_string())
                        .set("SHOWNETNAME", if show { "T" } else { "F" })
                        .set("FONTID", id.to_string());
                    let props = r.props();
                    let g = draw(None, |b, k| power_port(b, k, &props));
                    if let Some(found) = pool.find(&g) {
                        let n = found.0.len() + found.1.len();
                        if best
                            .as_ref()
                            .is_none_or(|b| b.1 .0.len() + b.1 .1.len() < n)
                        {
                            best = Some((r, found));
                        }
                    }
                }
            }
        }
        if best.is_some() {
            break;
        }
    }
    match best {
        Some((mut r, found)) => {
            if let Some(c) = found.0.first().and_then(|&s| d.shapes[s].stroke) {
                r.color("COLOR", c);
            }
            pool.take(&found);
            r
        }
        None => {
            base.set("STYLE", "2")
                .set("SHOWNETNAME", "T")
                .set("COLOR", "128");
            base
        }
    }
}

fn port_rec(pool: &mut Pool, fonts: &mut Fonts, tag: &trace_core::NetTag) -> Rec {
    let d = pool.d;
    let (mut a, mut e) = (tag.at[0], *tag.at.get(1).unwrap_or(&tag.at[0]));
    let vertical = (a[0] - e[0]).abs() < 0.01 && (a[1] - e[1]).abs() > 0.01;
    // Altium's ports run from their location up or right: one drawn the
    // other way (a tidied port, say) starts from its other end.
    if (if vertical { e[1] - a[1] } else { e[0] - a[0] }) < 0.0 {
        std::mem::swap(&mut a, &mut e);
    }
    let w = if vertical { e[1] - a[1] } else { e[0] - a[0] };
    let mut base = Rec::new(PORT);
    base.set("OWNERPARTID", "-1")
        .at(a)
        .set("NAME", tag.text.clone())
        .len("WIDTH", w)
        .set("IOTYPE", "0")
        .set(
            "UNIQUEID",
            unique_id(
                (key(a).0 as u64)
                    .wrapping_mul(37)
                    .wrapping_add(key(a).1 as u64),
            ),
        );
    // Heights: 100 mil, or what an outline across the port says.
    let mut heights = vec![100.0];
    for s in &d.shapes {
        if let SchGeom::Poly(v) = &s.geom {
            let (lo, hi) = v.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
                let t = if vertical { p[0] - a[0] } else { p[1] - a[1] };
                (lo.min(t), hi.max(t))
            });
            let along = v.iter().all(|p| {
                let s = if vertical { p[1] - a[1] } else { p[0] - a[0] };
                s > -0.01 && s < w + 0.01
            });
            if along && lo < 0.0 && hi > 0.0 && (hi + lo).abs() < 0.01 {
                let h = hi * 2.0;
                if !heights.iter().any(|x| (x - h).abs() < 0.01) {
                    heights.push(h);
                }
            }
        }
    }
    let ids = candidate_fonts(pool, &tag.text, fonts);
    for &h in &heights {
        for style in 0..4 {
            for align in 0..3 {
                for &id in &ids {
                    let mut r = base.clone();
                    r.len("HEIGHT", h)
                        .set("STYLE", (style + if vertical { 4 } else { 0 }).to_string())
                        .set("ALIGNMENT", align.to_string())
                        .set("TEXTFONTID", id.to_string());
                    let props = r.props();
                    let g = draw(None, |b, k| port(b, k, &props));
                    if let Some(found) = pool.find(&g) {
                        if let Some(s) = found.0.first().map(|&i| &d.shapes[i]) {
                            if let Some(c) = s.stroke {
                                r.color("COLOR", c);
                            }
                            if let Some(c) = s.fill {
                                r.color("AREACOLOR", c);
                            }
                        }
                        if let Some(&t) = found.1.first() {
                            r.color("TEXTCOLOR", d.texts[t].color);
                        }
                        pool.take(&found);
                        return r;
                    }
                }
            }
        }
    }
    // Not drawn exactly as Altium would (a tidied port, say): still take
    // its own outline and name off the sheet, so they are not written again
    // as loose lines and text over the port, and keep their font and colours.
    // The outline's own height, else the default.
    let h = heights.get(1).copied().unwrap_or(heights[0]);
    let (lo, hi) = (w.min(0.0) - 10.0, w.max(0.0) + 10.0);
    let inside = |p: Pt| {
        let (s, t) = if vertical {
            (p[1] - a[1], p[0] - a[0])
        } else {
            (p[0] - a[0], p[1] - a[1])
        };
        s >= lo && s <= hi && t.abs() <= h / 2.0 + 10.0
    };
    let mut found: Found = (Vec::new(), Vec::new());
    for (i, s) in d.shapes.iter().enumerate() {
        if pool.shape_used[i] {
            continue;
        }
        if let SchGeom::Poly(v) = &s.geom {
            if v.len() >= 3 && v.iter().all(|&p| inside(p)) {
                found.0.push(i);
            }
        }
    }
    if let Some(t) = (0..d.texts.len())
        .find(|&i| !pool.text_used[i] && d.texts[i].text == tag.text && inside(d.texts[i].at))
    {
        found.1.push(t);
    }
    // Arrow ends: a corner of the outline on the port's centre line at an end.
    let (mut left, mut right) = (false, false);
    for &i in &found.0 {
        if let SchGeom::Poly(v) = &d.shapes[i].geom {
            for p in v {
                let (s, t) = if vertical {
                    (p[1] - a[1], p[0] - a[0])
                } else {
                    (p[0] - a[0], p[1] - a[1])
                };
                // At the port's location (style's start) or its far end.
                if t.abs() < 1.0 && s.abs() < 1.0 {
                    left = true;
                }
                if t.abs() < 1.0 && (s - w).abs() < 1.0 {
                    right = true;
                }
            }
        }
    }
    let style = match (left, right) {
        (true, true) => 3,
        (true, false) => 1,
        (false, true) => 2,
        _ => 0,
    } + if vertical { 4 } else { 0 };
    base.len("HEIGHT", h).set("STYLE", style.to_string());
    if let Some(s) = found.0.first().map(|&i| &d.shapes[i]) {
        if let Some(c) = s.stroke {
            base.color("COLOR", c);
        }
        if let Some(c) = s.fill {
            base.color("AREACOLOR", c);
        }
    }
    if let Some(&t) = found.1.first() {
        base.color("TEXTCOLOR", d.texts[t].color)
            .set("TEXTFONTID", fonts.id(&d.texts[t]).to_string());
    }
    pool.take(&found);
    base
}

/// A text frame for a wrapped or multi-line text, with the rectangle drawn
/// around it if there is one.
fn frame_rec(pool: &mut Pool, t: &SchText, fonts: &mut Fonts) -> Rec {
    let d = pool.d;
    let mut r = Rec::new(TEXT_FRAME);
    let align = match t.just {
        7 => 2,
        8 => 3,
        _ => 1,
    };
    // A rectangle the text sits in the top of, the same margin all round.
    let mut found = None;
    for (i, s) in d.shapes.iter().enumerate() {
        if pool.shape_used[i] || s.part != t.part {
            continue;
        }
        let SchGeom::Rect { min, max, r: rr } = &s.geom else {
            continue;
        };
        if rr[0] != 0.0 || rr[1] != 0.0 {
            continue;
        }
        let m = max[1] - t.at[1];
        if m < -0.01 {
            continue;
        }
        let x = match align {
            2 => (min[0] + max[0]) / 2.0,
            3 => max[0] - m,
            _ => min[0] + m,
        };
        let wrap_ok = match t.wrap {
            Some(w) => (w - (max[0] - min[0] - 2.0 * m).max(10.0)).abs() < 0.01,
            None => true,
        };
        if (x - t.at[0]).abs() < 0.01 && wrap_ok && t.at[1] >= min[1] {
            found = Some((i, *min, *max, m));
            break;
        }
    }
    let lines = t.text.lines().count().max(1) as f64;
    let (min, max, margin) = match found {
        Some((i, min, max, m)) => {
            let s = &d.shapes[i];
            match s.fill {
                Some(c) => {
                    r.set("ISSOLID", "T").color("AREACOLOR", c);
                }
                None => {
                    r.set("ISSOLID", "F");
                }
            }
            if let Some(c) = s.stroke {
                r.set("SHOWBORDER", "T").color("COLOR", c);
            }
            r.set("LINEWIDTH", width_code(s.width).to_string());
            pool.shape_used[i] = true;
            (min, max, m)
        }
        None => {
            let w = t.wrap.unwrap_or(
                t.size * 0.6 * t.text.lines().map(|l| l.len()).max().unwrap_or(1) as f64,
            );
            let h = t.size * 1.3 * lines;
            let x0 = match align {
                2 => t.at[0] - w / 2.0,
                3 => t.at[0] - w,
                _ => t.at[0],
            };
            r.set("ISSOLID", "F");
            ([x0, t.at[1] - h], [x0 + w, t.at[1]], 0.0)
        }
    };
    r.at(min)
        .corner(max)
        .len("TEXTMARGIN", margin)
        .set("ALIGNMENT", align.to_string())
        .flag("WORDWRAP", t.wrap.is_some())
        .set("CLIPTORECT", "T")
        .set("FONTID", fonts.id(t).to_string())
        .color("TEXTCOLOR", t.color)
        .set("TEXT", t.text.replace('\n', "~1"));
    r
}

/// The record for a graphic.
fn shape_rec(s: &SchShape) -> Rec {
    let mut r = match &s.geom {
        SchGeom::Line(v) if v.len() == 2 => {
            let mut r = Rec::new(LINE);
            r.at(v[0]).corner(v[1]);
            r
        }
        SchGeom::Line(v) => {
            let mut r = Rec::new(POLYLINE);
            r.points(v);
            r
        }
        SchGeom::Poly(v) => {
            let mut r = Rec::new(POLYGON);
            r.points(v);
            r
        }
        SchGeom::Rect { min, max, r: rr } if rr[0] == 0.0 && rr[1] == 0.0 => {
            let mut r = Rec::new(RECTANGLE);
            r.at(*min).corner(*max);
            r
        }
        SchGeom::Rect { min, max, r: rr } => {
            let mut r = Rec::new(ROUND_RECT);
            r.at(*min)
                .corner(*max)
                .len("CORNERXRADIUS", rr[0])
                .len("CORNERYRADIUS", rr[1]);
            r
        }
        SchGeom::Arc {
            c,
            r: rr,
            start,
            end,
        } => {
            let full = (end - start - 360.0).abs() < 1e-6 && start.abs() < 1e-6;
            let kind = if full {
                ELLIPSE
            } else if s.fill.is_some() {
                PIECHART
            } else if (rr[0] - rr[1]).abs() < 0.01 {
                ARC
            } else {
                ELLIPTICAL_ARC
            };
            let mut r = Rec::new(kind);
            r.at(*c).len("RADIUS", rr[0]);
            if kind == ELLIPSE || kind == ELLIPTICAL_ARC {
                r.len("SECONDARYRADIUS", rr[1]);
            }
            if !full {
                r.set("STARTANGLE", format!("{:.3}", start.rem_euclid(360.0)))
                    .set("ENDANGLE", format!("{:.3}", end.rem_euclid(360.0)));
            }
            r
        }
    };
    r.set("LINEWIDTH", width_code(s.width).to_string());
    match s.stroke.or(s.fill) {
        Some(c) => {
            r.color("COLOR", c);
        }
        None => {
            r.set("COLOR", "0");
        }
    }
    if let Some(c) = s.fill {
        r.set("ISSOLID", "T").color("AREACOLOR", c);
    }
    if s.dashed {
        r.set("LINESTYLE", "1");
    }
    r
}

/// Which way a directive's stem points (Altium's ORIENTATION: 0 right, 1
/// up, 2 left, 3 down), from its drawn stem; up when it has none.
fn directive_orientation(d: &Drawing, t: usize, loc: Pt) -> String {
    let stem = d.shapes.iter().find_map(|s| match &s.geom {
        SchGeom::Line(p) if s.tag == Some(t as u32) && p.len() == 2 => Some(p[1]),
        _ => None,
    });
    let o = match stem.map(|p| [p[0] - loc[0], p[1] - loc[1]]) {
        Some([x, y]) if x.abs() > y.abs() => {
            if x > 0.0 {
                0
            } else {
                2
            }
        }
        Some([_, y]) if y < 0.0 => 3,
        _ => 1,
    };
    o.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_core::sch_edit::Xf;
    use trace_core::sch_select::SchSel;

    fn round_trip(sheet: &Sheet, name: &str) -> Sheet {
        let bytes = write_schdoc(sheet, None).unwrap();
        let p = std::env::temp_dir().join(format!("trace-{name}-{}.SchDoc", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        let back = crate::read_schdoc(&p).unwrap();
        std::fs::remove_file(&p).ok();
        back
    }

    /// A placed port and power ports are renamed and drawn another way,
    /// stay joined to their wire, and save as Altium records.
    /// A placed sheet symbol comes back whole; moved and renamed, it keeps
    /// the ids and I/O types its first file gave it.
    #[test]
    fn sheet_symbols_are_edited_and_saved() {
        use trace_core::sch_sheet::SheetSymbol;
        let mut sheet = Sheet::default();
        sheet.drawing.size = [11500.0, 7600.0];
        let mut s = SheetSymbol {
            min: [2000.0, 3000.0],
            max: [3000.0, 4000.0],
            name: "CH1".into(),
            file: "Amp.SchDoc".into(),
            entries: Vec::new(),
        };
        s.add_entry("CLK", 0);
        s.add_entry("OUT", 1);
        s.add_entry("EN", 2);
        sheet.drawing.add_sheet_symbol(&s);
        let dir = std::env::temp_dir().join(format!("trace-sheetsym-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("a.SchDoc");
        // Ids and types as Altium would have written them.
        let bytes = write_schdoc(&sheet, None).unwrap();
        std::fs::write(&first, bytes).unwrap();
        let names = |s: &SheetSymbol| {
            let mut v: Vec<_> = (s.entries.iter())
                .map(|e| (e.name.clone(), e.side, e.dist))
                .collect();
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        };
        let mut back = read_schdoc(&first).unwrap();
        let got = back.drawing.sheet_symbol(0).unwrap();
        assert_eq!((&got.name, &got.file), (&s.name, &s.file));
        assert_eq!((got.min, got.max), (s.min, s.max));
        assert_eq!(names(&got), names(&s));
        assert_eq!(back.drawing.shapes.len(), sheet.drawing.shapes.len());
        assert!(back.drawing.select_all().shapes.is_empty());
        let id = |p: &Path| {
            let o = Original::read(p).unwrap();
            let r = o
                .recs
                .iter()
                .find(|r| r.int("RECORD") == Some(SHEET_SYMBOL));
            r.unwrap().str("UNIQUEID")
        };
        // Moved, renamed and an entry more.
        let mut n = got.moved(trace_core::sch_edit::Xf::Shift([500.0, -300.0]));
        n.add_entry("RST", 0);
        back.drawing.set_sheet_symbol(0, &n);
        let second = dir.join("b.SchDoc");
        std::fs::write(&second, write_schdoc(&back, Some(&first)).unwrap()).unwrap();
        assert_eq!(id(&first), id(&second));
        let mut again = read_schdoc(&second).unwrap();
        let got = again.drawing.sheet_symbol(0).unwrap();
        assert_eq!(names(&got), names(&n));
        assert_eq!(again.drawing.links.len(), 1);
        assert_eq!(again.drawing.texts.len(), back.drawing.texts.len());
        let mut n = got.clone();
        n.name = "FRONT".into();
        again.drawing.set_sheet_symbol(0, &n);
        let third = dir.join("c.SchDoc");
        std::fs::write(&third, write_schdoc(&again, Some(&second)).unwrap()).unwrap();
        assert_eq!(id(&first), id(&third));
        let got = read_schdoc(&third)
            .unwrap()
            .drawing
            .sheet_symbol(0)
            .unwrap();
        assert_eq!(got.name, "FRONT");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ports_are_restyled_and_saved() {
        let mut sheet = Sheet::default();
        sheet.drawing.size = [11000.0, 8500.0];
        let d = &mut sheet.drawing;
        d.add_wire(vec![[2000.0, 1000.0], [3000.0, 1000.0]]);
        // The port's right end is on the wire.
        let p = d
            .add_drawn_tag(&port_drawing([1500.0, 1000.0], "CLK", 500.0))
            .unwrap();
        let v = d
            .add_drawn_tag(&power_port_drawing([3000.0, 1000.0], "VCC", 2, 1))
            .unwrap();
        let port = TagLook::Port {
            arrows: 3,
            length: 500.0,
            height: 100.0,
        };
        assert_eq!(tag_look(d, p), Some(port));
        for (style, _) in POWER_STYLES {
            for orient in 0..4 {
                for show in [false, true] {
                    let want = TagLook::Power {
                        style: Some(style),
                        orient,
                        show,
                    };
                    assert!(restyle_tag(d, v, "3V3", want));
                    assert_eq!(tag_look(d, v), Some(want));
                }
            }
        }
        d.texts[d.tags[p].graphic.unwrap() as usize].color = [1, 2, 3];
        let port = TagLook::Port {
            arrows: 2,
            length: 900.0,
            height: 100.0,
        };
        assert!(restyle_tag(d, p, "CLK_100M", port));
        assert_eq!(tag_look(d, p), Some(port));
        // It grew to the left; the wire's end kept its hold.
        assert_eq!(d.tags[p].at, vec![[1100.0, 1000.0], [2000.0, 1000.0]]);
        assert_eq!(d.tags.len(), 2);
        assert_eq!((d.texts.len(), d.nets.len()), (2, 1));
        let back = round_trip(&sheet, "restyled").drawing;
        let find = |k: TagKind| back.tags.iter().position(|t| t.kind == k).unwrap();
        let (q, w) = (find(TagKind::Port), find(TagKind::Power));
        assert_eq!(back.tags[q].text, "CLK_100M");
        assert_eq!(back.tags[w].text, "3V3");
        assert_eq!(tag_look(&back, q), Some(port));
        assert_eq!(tag_look(&back, w), tag_look(&sheet.drawing, v));
        let t = &back.texts[back.tags[q].graphic.unwrap() as usize];
        assert_eq!(t.color, [1, 2, 3]);
        assert_eq!(
            (back.texts.len(), back.shapes.len()),
            (2, sheet.drawing.shapes.len())
        );
    }

    #[test]
    fn names_keep_their_size_and_colour() {
        let mut sheet = Sheet::default();
        sheet.drawing.size = [11000.0, 8500.0];
        let d = &mut sheet.drawing;
        d.add_wire(vec![[2000.0, 1000.0], [3000.0, 1000.0]]);
        d.add_label([2500.0, 1000.0], "CLK");
        d.add_drawn_tag(&port_drawing([1500.0, 1000.0], "CLK", 500.0));
        d.add_drawn_tag(&power_port_drawing([3000.0, 2000.0], "VCC", 2, 1));
        for t in 0..3 {
            d.style_tag(t, Some(140.0), Some([10, 120, 30]));
        }
        let back = round_trip(&sheet, "styled").drawing;
        assert_eq!(back.tags.len(), 3);
        assert_eq!(back.texts.len(), 3);
        assert_eq!(back.shapes.len(), sheet.drawing.shapes.len());
        for t in &back.tags {
            let x = &back.texts[t.graphic.unwrap() as usize];
            assert_eq!((x.size, x.color), (140.0, [10, 120, 30]), "{}", t.text);
        }
    }

    #[test]
    fn directives_keep_their_class_and_rules() {
        let mut sheet = Sheet::default();
        sheet.drawing.size = [11000.0, 8500.0];
        sheet
            .drawing
            .add_wire(vec![[1000.0, 1000.0], [2000.0, 1000.0]]);
        let params = vec![
            ("Impedance".to_string(), "50".to_string()),
            ("Width".to_string(), "8mil".to_string()),
        ];
        sheet
            .drawing
            .add_directive([1500.0, 1000.0], "RF50", &params);
        sheet
            .drawing
            .add_directive([2000.0, 1000.0], "", &params[..1]);
        let back = round_trip(&sheet, "directive");
        let dirs: Vec<&NetTag> = back
            .drawing
            .tags
            .iter()
            .filter(|t| t.kind == TagKind::Directive)
            .collect();
        assert_eq!(dirs.len(), 2);
        assert_eq!(dirs[0].text, "RF50");
        assert_eq!(dirs[0].params, params);
        assert_eq!(dirs[1].text, "");
        assert_eq!(dirs[1].params, params[..1]);
        // Its drawing is its own, not loose lines; it names no net.
        assert!(back
            .drawing
            .shapes
            .iter()
            .all(|s| s.tag.is_some() || s.wire.is_some()));
        assert!(back.drawing.nets.iter().all(|n| n.name.is_none()));
    }

    #[test]
    fn edited_graphics_and_texts_save_as_altium_records() {
        let mut sheet = Sheet::default();
        sheet.drawing.size = [11000.0, 8500.0];
        let d = &mut sheet.drawing;
        d.add_graphic(SchGeom::Rect {
            min: [1000.0, 1000.0],
            max: [3000.0, 2000.0],
            r: [0.0, 0.0],
        });
        d.add_free_text([1000.0, 5000.0], "note");
        let s = &mut d.shapes[0];
        s.geom = trace_core::sch_graphic::drag_handle(&s.geom, 2, [4000.0, 2500.0]).unwrap();
        (s.width, s.stroke, s.fill) = (30.0, Some([255, 0, 0]), Some([1, 2, 3]));
        s.dashed = true;
        let t = &mut d.texts[0];
        trace_core::sch_graphic::set_words(t, "first\nsecond");
        (t.size, t.color, t.bold, t.italic) = (240.0, [0, 128, 0], true, true);
        let (want, words) = (d.shapes[0].clone(), d.texts[0].clone());
        let back = round_trip(&sheet, "graphics").drawing;
        let s = &back.shapes[0];
        assert_eq!(format!("{s:?}"), format!("{want:?}"));
        let t = back.texts.iter().find(|t| t.text == words.text).unwrap();
        assert_eq!((t.at, t.just, t.size), (words.at, words.just, words.size));
        assert_eq!(
            (t.color, t.bold, t.italic),
            (words.color, words.bold, words.italic)
        );
    }

    #[test]
    fn placed_power_ports_and_no_erc_markers_save_as_altium_records() {
        let mut sheet = Sheet::default();
        sheet.drawing.size = [11000.0, 8500.0];
        sheet
            .drawing
            .add_wire(vec![[1000.0, 1000.0], [2000.0, 1000.0]]);
        let gnd = power_port_drawing([1000.0, 1000.0], "GND", 4, 3);
        let t = sheet.drawing.add_drawn_tag(&gnd).unwrap();
        let vcc = power_port_drawing([2000.0, 1000.0], "+3V3", 2, 1);
        let v = sheet.drawing.add_drawn_tag(&vcc).unwrap();
        sheet.drawing.add_no_erc([3000.0, 1000.0]);
        // The two ports name the one wire's net.
        let net = sheet
            .drawing
            .nets
            .iter()
            .find(|n| n.tags.len() == 2)
            .unwrap();
        assert_eq!(net.wires, vec![0]);
        // Turn one port and move the other with the wire.
        let c = sheet.drawing.tags[v].at[0];
        sheet.drawing.xf_sel(&SchSel::tag(v), Xf::Turn(c));
        sheet.drawing.xf_sel(
            &SchSel {
                tags: vec![t],
                ..Default::default()
            },
            Xf::Shift([0.0, -500.0]),
        );
        let back = round_trip(&sheet, "power");
        let mut ports = back.power_ports.clone();
        ports.sort();
        assert_eq!(ports, ["+3V3", "GND"]);
        assert_eq!(back.drawing.no_erc, vec![[3000.0, 1000.0]]);
        // Every stroke came back as the record it was, none as loose
        // graphics.
        assert_eq!(back.drawing.shapes.len(), sheet.drawing.shapes.len());
        let free = |d: &Drawing| {
            d.shapes
                .iter()
                .filter(|s| s.part.is_none() && s.wire.is_none() && s.tag.is_none())
                .count()
        };
        assert_eq!(free(&back.drawing), free(&sheet.drawing));
        let turned = back.drawing.tags.iter().find(|t| t.text == "+3V3").unwrap();
        assert_eq!(turned.at, vec![[2000.0, 1000.0]]);
        // Deleting a port takes its symbol and name with it.
        let n = sheet.drawing.shapes.len();
        let texts = sheet.drawing.texts.len();
        sheet.drawing.delete_tag(t);
        assert!(sheet.drawing.shapes.len() < n);
        assert_eq!(sheet.drawing.texts.len(), texts - 1);
        assert!(sheet
            .drawing
            .shapes
            .iter()
            .all(|s| s.tag.is_none_or(|x| x == 0)));
    }
}
