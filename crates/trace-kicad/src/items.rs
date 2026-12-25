//! What boards and footprints share: layers, drawings, texts and pads.

use crate::geom::*;
use crate::sexp::Node;
use std::collections::{BTreeMap, HashMap};
use trace_core::footprint::{Footprint, FpText};
use trace_core::*;

/// The layers and nets of the file being read.
#[derive(Debug, Default)]
pub struct Ctx {
    /// Copper layers, two or more.
    pub copper: u8,
    pub by_number: HashMap<i64, u32>,
    pub by_name: HashMap<String, u32>,
    pub nets: Vec<String>,
}

impl Ctx {
    pub fn two_layers() -> Ctx {
        Ctx {
            copper: 2,
            ..Default::default()
        }
    }

    pub fn copper(&self, name: &str) -> Option<u8> {
        match name.strip_suffix(".Cu")? {
            "F" => Some(0),
            "B" => Some(self.copper - 1),
            s => {
                let n: u8 = s.strip_prefix("In")?.parse().ok()?;
                (n > 0 && n < self.copper - 1).then_some(n)
            }
        }
    }

    /// The layer an item is drawn on; `None` for the board's edge.
    pub fn layer(&self, name: &str) -> Option<LayerRef> {
        if let Some(l) = self.copper(name) {
            return Some(LayerRef::Copper(l));
        }
        Some(match name {
            "F.SilkS" | "F.Silkscreen" => LayerRef::TopSilk,
            "B.SilkS" | "B.Silkscreen" => LayerRef::BottomSilk,
            "F.Paste" => LayerRef::Other(35),
            "B.Paste" => LayerRef::Other(36),
            "F.Mask" => LayerRef::Other(37),
            "B.Mask" => LayerRef::Other(38),
            "Edge.Cuts" => return None,
            _ => LayerRef::Mechanical(match name {
                "Dwgs.User" => 2,
                "Cmts.User" => 3,
                "Eco1.User" => 4,
                "Eco2.User" => 5,
                "Margin" => 6,
                "F.Adhes" | "F.Adhesive" => 9,
                "B.Adhes" | "B.Adhesive" => 10,
                "F.Fab" => 13,
                "B.Fab" => 14,
                "F.CrtYd" | "F.Courtyard" => 15,
                "B.CrtYd" | "B.Courtyard" => 16,
                n => {
                    let k = n.strip_prefix("User.").and_then(|k| k.parse::<u8>().ok());
                    16 + k.unwrap_or(1).min(16)
                }
            }),
        })
    }

    /// The copper layers a list of names takes, `*.Cu` being all.
    pub fn coppers(&self, n: &Node) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        for i in 1..n.items().len() {
            match n.text(i).as_deref() {
                Some("*.Cu") => out.extend(0..self.copper),
                Some("F&B.Cu") => out.extend([0, self.copper - 1]),
                Some("*.In.Cu") => out.extend(1..self.copper - 1),
                Some(s) => out.extend(self.copper(s)),
                None => {}
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    pub fn add_net(&mut self, number: Option<i64>, name: &str) -> Option<u32> {
        let name = plain(name);
        if name.is_empty() {
            return None;
        }
        let k = match self.by_name.get(&name) {
            Some(&k) => k,
            None => {
                let k = self.nets.len() as u32;
                self.nets.push(name.clone());
                self.by_name.insert(name, k);
                k
            }
        };
        if let Some(n) = number {
            self.by_number.insert(n, k);
        }
        Some(k)
    }

    /// An item's `(net 3 "GND")`, `(net 3)` or `(net "GND")`.
    pub fn net(&mut self, n: &Node) -> Option<u32> {
        let net = n.get("net")?;
        match net.items().get(1)? {
            Node::Atom(s, false) => {
                let k = s.parse::<i64>().ok()?;
                match self.by_number.get(&k) {
                    Some(&k) => Some(k),
                    None if k > 0 => {
                        let name = net.text(2)?;
                        self.add_net(Some(k), &name)
                    }
                    None => None,
                }
            }
            Node::Atom(_, true) => self.add_net(None, &net.text(1)?),
            Node::List(_) => None,
        }
    }
}

/// KiCad's `{slash}` and its like, as the characters they stand for.
pub fn plain(s: &str) -> String {
    if !s.contains('{') {
        return s.to_string();
    }
    let mut out = s.to_string();
    for (k, v) in [
        ("{slash}", "/"),
        ("{backslash}", "\\"),
        ("{lt}", "<"),
        ("{gt}", ">"),
        ("{colon}", ":"),
        ("{dblquote}", "\""),
        ("{quote}", "'"),
        ("{space}", " "),
        ("{return}", " "),
        ("{tab}", " "),
        ("{bar}", "|"),
        ("{brace}", "{"),
    ] {
        if out.contains(k) {
            out = out.replace(k, v);
        }
    }
    out
}

/// `text` with KiCad's `${NAME}` (and the old `%R`, `%V`) filled in.
pub fn filled(text: &str, get: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        let Some(j) = rest[i..].find('}') else { break };
        let name = &rest[i + 2..i + j];
        match get(name) {
            Some(v) => out.push_str(&v),
            None => out.push_str(&rest[i..=i + j]),
        }
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    match out.trim() {
        "%R" => get("REFERENCE").unwrap_or(out),
        "%V" => get("VALUE").unwrap_or(out),
        _ => out,
    }
}

/// A text as the file has it, placed on the board.
#[derive(Clone, Debug)]
pub struct Text {
    pub text: String,
    pub layer: LayerRef,
    /// Its anchor, and where the text lies from it: -1 for an anchor at
    /// the left or top, 0 in the middle, 1 at the right or bottom.
    pub at: P,
    pub just: [i8; 2],
    pub deg: f64,
    pub mirror: bool,
    /// Height, width over height, stroke (mm).
    pub height: f64,
    pub wide: f64,
    pub stroke: f64,
}

/// One line of a text as Trace draws it.
#[derive(Clone, Debug)]
pub struct Line {
    pub text: String,
    /// Start of the baseline.
    pub at: P,
    /// Its length, where it is not the font's own.
    pub length: Option<f64>,
}

impl Text {
    pub fn read(n: &Node, text: String, ctx: &Ctx, frame: &Frame, upright: bool) -> Option<Text> {
        let layer = ctx.layer(&n.get("layer")?.text(1)?)?;
        let at = n.get("at")?;
        let deg = at.num(3).unwrap_or(0.0);
        Text::styled(n, text, layer, frame.put(at.pair()?), deg, upright)
    }

    fn styled(
        n: &Node,
        text: String,
        layer: LayerRef,
        at: P,
        deg: f64,
        upright: bool,
    ) -> Option<Text> {
        let fx = n.get("effects");
        let font = fx.and_then(|e| e.get("font"));
        let [h, w] = font.and_then(|f| f.xy("size")).unwrap_or([1.0, 1.0]);
        if !(h > 1e-3 && w > 1e-3) || text.trim().is_empty() {
            return None;
        }
        let mut stroke = font.and_then(|f| f.value("thickness")).unwrap_or(0.0);
        if stroke <= 0.0 {
            let bold = font.is_some_and(|f| f.flag("bold"));
            stroke = h * if bold { 0.2 } else { 0.15 };
        }
        let just = fx.and_then(|e| e.get("justify"));
        let j = |a: &str, b: &str| match just {
            Some(j) if j.has(a) => -1,
            Some(j) if j.has(b) => 1,
            _ => 0,
        };
        // Texts that keep upright are never read upside down.
        let mut deg = deg.rem_euclid(360.0);
        if upright && deg > 90.0 && deg <= 270.0 {
            deg -= 180.0;
        }
        Some(Text {
            text,
            layer,
            at,
            just: [j("left", "right"), j("top", "bottom")],
            deg: deg.rem_euclid(360.0),
            mirror: just.is_some_and(|j| j.has("mirror")),
            height: h,
            wide: w / h,
            stroke,
        })
    }

    pub fn lines(&self) -> Vec<Line> {
        const PITCH: f64 = 1.62;
        let rows: Vec<&str> = self.text.lines().collect();
        let block = (rows.len().max(1) - 1) as f64 * PITCH * self.height;
        let (s, c) = turn(self.deg);
        let mut out = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            if row.trim().is_empty() {
                continue;
            }
            // A library's designator and value stand for short texts.
            let like = match *row {
                ".Designator" => "R12",
                ".Comment" => "100n",
                r => r,
            };
            let (strokes, _) = font::strokes(like);
            let xs = strokes.iter().flatten().map(|q| q[0]);
            let (lo, hi) = xs.fold((f64::MAX, f64::MIN), |a, x| (a.0.min(x), a.1.max(x)));
            if lo > hi {
                continue;
            }
            let long = (hi - lo) * self.height * self.wide;
            let mut x = match self.just[0] {
                -1 => 0.0,
                0 => -long / 2.0,
                _ => -long,
            };
            if self.mirror {
                x = -x;
            }
            // From the anchor down to the last line's baseline.
            let last = match self.just[1] {
                -1 => -self.height - block,
                0 => -(self.height + block) / 2.0,
                _ => 0.0,
            };
            let y = last + block - i as f64 * PITCH * self.height;
            out.push(Line {
                text: row.to_string(),
                at: [self.at[0] + x * c - y * s, self.at[1] + x * s + y * c],
                length: ((self.wide - 1.0).abs() > 0.01).then_some(long),
            });
        }
        out
    }

    pub fn note(&self, l: Line) -> note::Note {
        note::Note {
            what: note::What::Text {
                text: l.text,
                at: point(l.at),
                rotation_deg: self.deg,
                length: l.length.map(mm),
            },
            layer: self.layer.clone(),
            height: mm(self.height),
            width: mm(self.stroke),
            mirror: self.mirror,
        }
    }
}

/// Items read, in board coordinates.
#[derive(Clone, Debug, Default)]
pub struct Items {
    pub pads: Vec<Pad>,
    pub tracks: Vec<Track>,
    pub arcs: Vec<Arc>,
    pub areas: Vec<Polygon>,
    pub texts: Vec<Text>,
    /// Lines on the board's edge layer, in runs.
    pub edges: Vec<Vec<P>>,
}

pub fn polygon(layer: LayerRef, net: Option<u32>, outline: Vec<Point>) -> Polygon {
    Polygon {
        layer,
        net,
        outline,
        holes: Vec::new(),
        pour: None,
        component: None,
        teardrop: false,
    }
}

/// A shape's points; arcs among them in chords.
pub fn ring(n: &Node, frame: &Frame) -> Vec<P> {
    let Some(pts) = n.get("pts") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for q in pts.items() {
        match q.name() {
            "xy" => out.extend(q.pair().map(|p| frame.put(p))),
            "arc" => {
                let p = |k: &str| q.xy(k).map(|p| frame.put(p));
                if let (Some(a), Some(m), Some(b)) = (p("start"), p("mid"), p("end")) {
                    match Bow::through(a, m, b) {
                        Some(w) => {
                            let mut c = w.chords();
                            if dist(c[0], a) > dist(c[0], b) {
                                c.reverse();
                            }
                            out.extend(c);
                        }
                        None => out.extend([a, b]),
                    }
                }
            }
            _ => {}
        }
    }
    out.dedup_by(|a, b| dist(*a, *b) < 1e-7);
    if out.len() > 1 && dist(out[0], out[out.len() - 1]) < 1e-7 {
        out.pop();
    }
    out
}

/// A drawing item's lines, arcs and filled ring.
enum Shape {
    Run(Vec<P>, bool),
    Bow(Bow),
    None,
}

fn shape(n: &Node, frame: &Frame) -> Shape {
    let p = |k: &str| n.xy(k).map(|p| frame.put(p));
    let kind = n.name();
    let kind = kind.strip_prefix("gr_").or(kind.strip_prefix("fp_"));
    match kind.unwrap_or(n.name()) {
        "line" => match (p("start"), p("end")) {
            (Some(a), Some(b)) => Shape::Run(vec![a, b], false),
            _ => Shape::None,
        },
        "rect" => match (n.xy("start"), n.xy("end")) {
            (Some(a), Some(b)) => {
                let r = n.value("radius").unwrap_or(0.0);
                let (w, h) = ((b[0] - a[0]).abs(), (b[1] - a[1]).abs());
                let c = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
                let r = rect(w, h, r.min(w / 2.0).min(h / 2.0), [0.0; 4]);
                let put = |q: P| frame.put([c[0] + q[0], c[1] - q[1]]);
                Shape::Run(r.into_iter().map(put).collect(), true)
            }
            _ => Shape::None,
        },
        "circle" => match (p("center"), p("end")) {
            (Some(c), Some(e)) => Shape::Bow(Bow::circle(c, dist(c, e))),
            _ => Shape::None,
        },
        "arc" => match (p("start"), p("mid"), p("end")) {
            (Some(a), Some(m), Some(b)) => match Bow::through(a, m, b) {
                Some(w) => Shape::Bow(w),
                None => Shape::Run(vec![a, b], false),
            },
            // Before KiCad 6: the centre, one end and the angle,
            // clockwise.
            (Some(c), None, Some(e)) => {
                let a = (e[1] - c[1]).atan2(e[0] - c[0]).to_degrees();
                let sweep = n.value("angle").unwrap_or(360.0).clamp(-360.0, 360.0);
                let (from, to) = if sweep > 0.0 {
                    (a - sweep, a)
                } else {
                    (a, a - sweep)
                };
                Shape::Bow(Bow {
                    c,
                    r: dist(c, e),
                    from,
                    to,
                })
            }
            _ => Shape::None,
        },
        "poly" => Shape::Run(ring(n, frame), true),
        "curve" | "bezier" => Shape::Run(bezier(&ring(n, frame)), false),
        _ => Shape::None,
    }
}

fn is_filled(n: &Node) -> bool {
    match n.get("fill") {
        Some(f) => !matches!(f.text(1).as_deref(), Some("no" | "none")),
        // Polygons of the older files are always filled.
        None => n.name().ends_with("_poly"),
    }
}

fn line_width(n: &Node) -> f64 {
    (n.get("stroke").and_then(|s| s.value("width")))
        .or(n.value("width"))
        .unwrap_or(0.0)
        .max(0.0)
}

impl Items {
    /// A line, arc, circle, rectangle, polygon or curve. False when `n`
    /// is none of these.
    pub fn draw(&mut self, n: &Node, ctx: &mut Ctx, frame: &Frame) -> bool {
        let s = shape(n, frame);
        if matches!(s, Shape::None) {
            return false;
        }
        let names = n.get("layer").or(n.get("layers"));
        let net = ctx.net(n);
        let Some(names) = names else { return true };
        let width = line_width(n);
        let filled = is_filled(n);
        for i in 1..names.items().len() {
            let Some(name) = names.text(i) else { continue };
            if name == "knockout" {
                continue;
            }
            match ctx.layer(&name) {
                None => self.edges.push(match &s {
                    Shape::Run(r, true) if r.len() >= 3 => {
                        let mut r = r.clone();
                        r.push(r[0]);
                        r
                    }
                    Shape::Run(r, _) => r.clone(),
                    Shape::Bow(b) => b.chords(),
                    Shape::None => continue,
                }),
                Some(l) => {
                    let net = net.filter(|_| matches!(l, LayerRef::Copper(_)));
                    self.put(&s, l, net, width, filled)
                }
            }
        }
        true
    }

    fn put(&mut self, s: &Shape, layer: LayerRef, net: Option<u32>, width: f64, filled: bool) {
        match s {
            Shape::Run(r, closed) => {
                if filled && *closed && r.len() >= 3 {
                    self.areas
                        .push(polygon(layer.clone(), net, points(&ccw(r.clone()))));
                }
                if width > 0.0 {
                    let n = r.len();
                    let last = if *closed && n > 2 { n } else { n.max(1) - 1 };
                    for i in 0..last {
                        self.track(layer.clone(), net, r[i], r[(i + 1) % n], width);
                    }
                }
            }
            Shape::Bow(b) => {
                if filled && b.sweep() >= 360.0 {
                    let mut c = b.chords();
                    c.pop();
                    self.areas.push(polygon(layer.clone(), net, points(&c)));
                }
                if width > 0.0 && b.r > 0.0 {
                    self.arc(layer, net, b, width);
                }
            }
            Shape::None => {}
        }
    }

    pub fn track(&mut self, layer: LayerRef, net: Option<u32>, a: P, b: P, width: f64) {
        self.tracks.push(Track {
            layer,
            net,
            start: point(a),
            end: point(b),
            width: mm(width),
            component: None,
            text: false,
        });
    }

    pub fn arc(&mut self, layer: LayerRef, net: Option<u32>, b: &Bow, width: f64) {
        self.arcs.push(Arc {
            layer,
            net,
            center: point(b.c),
            radius: mm(b.r),
            start_deg: b.from,
            end_deg: if b.sweep() >= 360.0 {
                b.from + 360.0
            } else {
                b.to
            },
            width: mm(width),
            component: None,
        });
    }

    /// A pad: its copper, and the mask and paste openings that are pads
    /// of their own. `own` are the margins of the footprint around it.
    fn pad(&mut self, n: &Node, ctx: &mut Ctx, frame: &Frame, own: &Margins) {
        let (Some(at), Some(layers)) = (n.get("at"), n.get("layers")) else {
            return;
        };
        let Some(p) = at.pair() else { return };
        let deg = at.num(3).unwrap_or(0.0);
        let kind = n.text(2).unwrap_or_default().into_owned();
        let shape = n.text(3).unwrap_or_default().into_owned();
        let [w, h] = n.xy("size").unwrap_or([0.0, 0.0]);
        let hole = frame.put(p);
        let own_axes = Frame { at: hole, deg };
        let drill = n.get("drill").filter(|_| kind.contains("thru_hole"));
        let offset = n.get("drill").and_then(|d| d.xy("offset"));
        let centre = offset.map_or(hole, |o| own_axes.put(o));
        let (mut bore, mut slot, mut slot_deg) = (0.0, 0.0, 0.0);
        if let Some(d) = drill {
            if d.has("oval") {
                let a = d.num(2).unwrap_or(0.0);
                let b = d.num(3).unwrap_or(a);
                bore = a.min(b);
                if (a - b).abs() > 1e-6 {
                    slot = a.max(b);
                    slot_deg = if b > a { deg + 90.0 } else { deg }.rem_euclid(180.0);
                }
            } else {
                bore = d.num(1).unwrap_or(0.0);
            }
        }
        // A bare hole with no number has no copper, plated or not.
        let bare = n.text(1).is_none_or(|s| s.is_empty())
            && n.get("net").is_none()
            && w <= bore.max(slot) + 1e-6
            && h <= bore.max(slot) + 1e-6;
        let plated = kind != "np_thru_hole" && !bare;
        let net = ctx.net(n).filter(|_| plated);
        let axes = Frame { at: centre, deg };
        let (kind_of, mut outline, extra) = pad_copper(n, &shape, w, h, &axes);
        // Copper off the hole's centre: given by its outline.
        let through = bore > 0.0;
        if through && dist(centre, hole) > 1e-6 && outline.is_empty() {
            outline = ring_of(kind_of, w, h, &axes);
        }
        let has = |s: &str| (1..layers.items().len()).any(|i| layers.text(i).as_deref() == Some(s));
        let mask = [
            has("F.Mask") || has("*.Mask") || has("F&B.Mask"),
            has("B.Mask") || has("*.Mask") || has("F&B.Mask"),
        ];
        let paste = [
            has("F.Paste") || has("*.Paste") || has("F&B.Paste"),
            has("B.Paste") || has("*.Paste") || has("F&B.Paste"),
        ];
        let mine = own.inner(n);
        let coppers = ctx.coppers(layers);
        let last = ctx.copper - 1;
        let fab = |sides: [bool; 2]| Fab {
            mask: mine.mask.map(mm),
            paste: mine.paste(w, h).map(mm),
            tent_top: sides[0] && !mask[0],
            tent_bottom: sides[1] && !mask[1],
            no_paste: !((sides[0] && paste[0]) || (sides[1] && paste[1])),
            unplated: !plated,
            join: mine.join(n, through),
            slot: mm(slot),
            slot_deg,
            ..Default::default()
        };
        let one = |layer: LayerRef, fab: Fab| Pad {
            layer,
            net,
            component: None,
            name: n.text(1).unwrap_or_default().into_owned(),
            at: point(if through { hole } else { centre }),
            size_x: mm(w),
            size_y: mm(h),
            hole: mm(bore),
            shape: kind_of,
            rotation_deg: deg.rem_euclid(360.0),
            outline: points(&outline),
            stack: Vec::new(),
            fab,
        };
        if through {
            self.pads.push(one(LayerRef::AllCopper, fab([true, true])));
        } else if coppers.is_empty() {
            // An opening in the mask or paste alone.
            let r = if outline.is_empty() {
                ring_of(kind_of, w, h, &axes)
            } else {
                outline
            };
            for (on, id) in [(paste[0], 35), (paste[1], 36), (mask[0], 37), (mask[1], 38)] {
                if on && r.len() >= 3 {
                    self.areas
                        .push(polygon(LayerRef::Other(id), None, points(&r)));
                }
            }
            return;
        } else {
            for l in coppers.iter().copied() {
                let f = if l == 0 {
                    fab([true, false])
                } else if l == last {
                    fab([false, true])
                } else {
                    Fab {
                        join: mine.join(n, through),
                        ..Default::default()
                    }
                };
                self.pads.push(one(LayerRef::Copper(l), f));
            }
        }
        // Pieces of a custom pad that do not touch it.
        for r in extra {
            for l in coppers.iter().copied() {
                self.areas
                    .push(polygon(LayerRef::Copper(l), net, points(&r)));
            }
        }
    }
}

/// Mask and paste margins (mm), a pad's own over its footprint's.
#[derive(Clone, Copy, Debug, Default)]
struct Margins {
    mask: Option<f64>,
    paste: Option<f64>,
    ratio: Option<f64>,
    /// KiCad's `zone_connect`: 0 none, 1 thermal, 2 solid, 3 thermal for
    /// through-hole pads alone.
    joins: Option<f64>,
}

impl Margins {
    fn inner(&self, n: &Node) -> Margins {
        let own = |k: &str, was: Option<f64>| n.value(k).or(was);
        Margins {
            mask: own("solder_mask_margin", self.mask),
            paste: own("solder_paste_margin", self.paste),
            ratio: own("solder_paste_margin_ratio", self.ratio)
                .or_else(|| n.value("solder_paste_ratio")),
            joins: own("zone_connect", self.joins),
        }
    }

    /// How pours join a pad that says so; 0 leaves a size to the pour.
    fn join(&self, n: &Node, through: bool) -> Option<Join> {
        let mil = |k: &str| n.value(k).unwrap_or(0.0) / 0.0254;
        Some(match self.joins? as i32 {
            0 => Join::None { gap: 0.0 },
            1 => Join::Relief {
                gap: mil("thermal_gap"),
                width: mil("thermal_bridge_width"),
                spokes: 4,
                diagonal: false,
            },
            2 => Join::Direct,
            3 if !through => Join::Direct,
            3 => Join::Relief {
                gap: mil("thermal_gap"),
                width: mil("thermal_bridge_width"),
                spokes: 4,
                diagonal: false,
            },
            _ => return None,
        })
    }

    fn paste(&self, w: f64, h: f64) -> Option<f64> {
        if self.paste.is_none() && self.ratio.is_none() {
            return None;
        }
        Some(self.paste.unwrap_or(0.0) + self.ratio.unwrap_or(0.0) * w.min(h))
    }
}

/// A plain pad shape as a ring on the board.
fn ring_of(shape: PadShape, w: f64, h: f64, axes: &Frame) -> Vec<P> {
    let r = match shape {
        PadShape::Round if (w - h).abs() < 1e-9 => {
            let mut c = Bow::circle([0.0, 0.0], w / 2.0).chords();
            c.pop();
            c
        }
        PadShape::Round => rect(w, h, w.min(h) / 2.0, [0.0; 4]),
        PadShape::Rect => rect(w, h, 0.0, [0.0; 4]),
        PadShape::Octagon => rect(w, h, 0.0, [w.min(h) * 0.2929; 4]),
    };
    on_axes(&r, axes)
}

fn on_axes(r: &[P], axes: &Frame) -> Vec<P> {
    r.iter().map(|q| axes.put([q[0], -q[1]])).collect()
}

/// A pad's shape: its kind, its exact outline where the kind does not
/// say it all, and pieces apart from it.
fn pad_copper(
    n: &Node,
    shape: &str,
    w: f64,
    h: f64,
    axes: &Frame,
) -> (PadShape, Vec<P>, Vec<Vec<P>>) {
    match shape {
        "circle" | "oval" => (PadShape::Round, Vec::new(), Vec::new()),
        "roundrect" => {
            let ratio = n.value("roundrect_rratio").unwrap_or(0.25).clamp(0.0, 0.5);
            let short = w.min(h);
            let mut cut = [0.0; 4];
            if let Some(c) = n.get("chamfer") {
                let size = short * n.value("chamfer_ratio").unwrap_or(0.0).clamp(0.0, 0.5);
                for (k, name) in ["bottom_left", "bottom_right", "top_right", "top_left"]
                    .into_iter()
                    .enumerate()
                {
                    if c.has(name) {
                        cut[k] = size;
                    }
                }
            }
            let cuts = cut.iter().filter(|c| **c > 1e-6).count();
            if cuts == 0 && ratio > 0.4999 {
                return (PadShape::Round, Vec::new(), Vec::new());
            }
            if cuts == 0 && ratio * short < 1e-6 {
                return (PadShape::Rect, Vec::new(), Vec::new());
            }
            if cuts == 4 && (cut[0] / short - 0.2929).abs() < 1e-3 {
                return (PadShape::Octagon, Vec::new(), Vec::new());
            }
            let r = rect(w, h, ratio * short, cut);
            (PadShape::Rect, on_axes(&r, axes), Vec::new())
        }
        "trapezoid" => {
            // (rect_delta dy dx): the first widens the left side, the
            // second the bottom.
            let [dy, dx] = n.xy("rect_delta").unwrap_or([0.0, 0.0]);
            let (x, y, dx, dy) = (w / 2.0, h / 2.0, dx / 2.0, dy / 2.0);
            let r = [
                [-x - dx, -y - dy],
                [x + dx, -y + dy],
                [x - dx, y - dy],
                [-x + dx, y + dy],
            ];
            (PadShape::Rect, on_axes(&r, axes), Vec::new())
        }
        "custom" => {
            let round = !n
                .get("options")
                .and_then(|o| o.get("anchor"))
                .is_some_and(|a| a.has("rect"));
            let anchor = if round {
                PadShape::Round
            } else {
                PadShape::Rect
            };
            let mut rings = vec![ring_of(anchor, w, h, axes)];
            for q in n.get("primitives").map_or(&[][..], |p| p.items()) {
                let width = line_width(q);
                let filled = is_filled(q);
                let mut run = Vec::new();
                match self::shape(q, axes) {
                    Shape::Run(r, closed) => {
                        if closed && filled {
                            rings.push(r.clone());
                        }
                        run = r;
                        if closed && !run.is_empty() {
                            run.push(run[0]);
                        }
                    }
                    Shape::Bow(b) => {
                        run = b.chords();
                        if filled && b.sweep() >= 360.0 {
                            rings.push(run[..run.len() - 1].to_vec());
                        }
                    }
                    Shape::None => {}
                }
                if width > 0.0 {
                    rings.extend(run.windows(2).map(|s| capsule(s[0], s[1], width)));
                }
            }
            if rings.len() == 1 {
                return (anchor, Vec::new(), Vec::new());
            }
            let mut pieces: Vec<Vec<P>> = (union(rings).into_iter())
                .map(|s| {
                    if s.len() == 1 {
                        return s.into_iter().next().unwrap_or_default();
                    }
                    let holes: Vec<Vec<Point>> = s[1..].iter().map(|h| points(h)).collect();
                    geometry::fracture(&points(&s[0]), &holes)
                })
                .collect();
            if pieces.is_empty() {
                return (anchor, Vec::new(), Vec::new());
            }
            // The pad is the piece its anchor lies in.
            let k = pieces.iter().position(|r| inside(axes.at, r)).unwrap_or(0);
            let main = pieces.swap_remove(k);
            (PadShape::Rect, main, pieces)
        }
        _ => (PadShape::Rect, Vec::new(), Vec::new()),
    }
}

/// A 3D model file a footprint names.
#[derive(Clone, Debug)]
pub struct ModelAt {
    pub path: String,
    /// Millimetres from the part's origin, y up.
    pub offset: [f64; 3],
    pub scale: [f64; 3],
    pub rotate: [f64; 3],
}

/// A footprint, on a board or in a library.
#[derive(Clone, Debug, Default)]
pub struct Module {
    /// Its library's name for it, without the library.
    pub name: String,
    pub description: String,
    pub reference: String,
    pub value: String,
    pub fields: BTreeMap<String, String>,
    pub sheet: Option<String>,
    pub at: P,
    pub deg: f64,
    pub bottom: bool,
    pub locked: bool,
    pub net_tie: bool,
    pub items: Items,
    pub models: Vec<ModelAt>,
    /// A plain body for when no model is found, on the board's axes about
    /// the part's place.
    pub body: Option<Extrusion>,
}

impl Module {
    /// Reads a footprint and says how its texts read on the board
    /// (`library`: as they stand, the designator and value by name).
    pub fn read(n: &Node, ctx: &mut Ctx, library: bool) -> Module {
        let full = n.text(1).unwrap_or_default();
        let name = full.split_once(':').map_or(&*full, |(_, n)| n);
        let at = n.get("at").filter(|_| !library);
        let mut m = Module {
            name: plain(name),
            description: n.string("descr").unwrap_or_default(),
            at: at.and_then(Node::pair).map_or([0.0; 2], |p| [p[0], -p[1]]),
            deg: at.and_then(|a| a.num(3)).unwrap_or(0.0).rem_euclid(360.0),
            bottom: n.string("layer").is_some_and(|l| l == "B.Cu"),
            locked: n.flag("locked"),
            net_tie: n.get("net_tie_pad_groups").is_some(),
            sheet: n.string("sheetname").filter(|s| !s.is_empty()),
            ..Default::default()
        };
        let frame = Frame {
            at: m.at,
            deg: m.deg,
        };
        for p in n.all("property") {
            let (Some(k), Some(v)) = (p.text(1), p.text(2)) else {
                continue;
            };
            match &*k {
                "Reference" => m.reference = v.into_owned(),
                "Value" => m.value = v.into_owned(),
                k if k.starts_with("ki_") || k == "Footprint" => {}
                "Sheetname" | "Sheet name" if m.sheet.is_none() => m.sheet = Some(v.into_owned()),
                "Sheetfile" | "Sheet file" | "Sheetname" | "Sheet name" => {}
                k if !v.trim().is_empty() => {
                    m.fields.insert(k.to_string(), v.into_owned());
                }
                _ => {}
            }
        }
        for t in n.all("fp_text") {
            match t.text(1).as_deref() {
                Some("reference") => m.reference = t.text(2).unwrap_or_default().into_owned(),
                Some("value") => m.value = t.text(2).unwrap_or_default().into_owned(),
                _ => {}
            }
        }
        let own = Margins::default().inner(n);
        let get = |k: &str| match k.to_ascii_uppercase().as_str() {
            "REFERENCE" => Some(m.reference.clone()),
            "VALUE" => Some(m.value.clone()),
            _ => m.fields.get(k).cloned(),
        };
        let mut items = Items::default();
        for q in n.items() {
            match q.name() {
                "pad" => items.pad(q, ctx, &frame, &own),
                "fp_text" | "property" => {
                    let hidden = q.flag("hide") || q.get("effects").is_some_and(|e| e.flag("hide"));
                    if hidden {
                        continue;
                    }
                    let what = q.text(1).unwrap_or_default().to_ascii_lowercase();
                    let text = q.text(2).unwrap_or_default();
                    let text = match what.as_str() {
                        "reference" if library => ".Designator".to_string(),
                        "value" if library => ".Comment".to_string(),
                        _ if library => match text.trim() {
                            "%R" | "${REFERENCE}" => ".Designator".to_string(),
                            "%V" | "${VALUE}" => ".Comment".to_string(),
                            t => t.to_string(),
                        },
                        _ => filled(&text, &get),
                    };
                    let free = q.flag("unlocked") || q.get("at").is_some_and(|a| a.has("unlocked"));
                    items.texts.extend(Text::read(q, text, ctx, &frame, !free));
                }
                "model" => {
                    let v = |k: &str, d: f64| {
                        let x = q.get(k).and_then(|o| o.get("xyz"));
                        [1, 2, 3].map(|i| x.and_then(|x| x.num(i)).unwrap_or(d))
                    };
                    // Before KiCad 6 (`at`) the offset was in inches.
                    let mut offset = v("offset", 0.0);
                    if q.get("offset").is_none() {
                        offset = v("at", 0.0).map(|x| x * 25.4);
                    }
                    if !q.flag("hide") {
                        m.models.push(ModelAt {
                            path: q.text(1).unwrap_or_default().into_owned(),
                            offset,
                            scale: v("scale", 1.0),
                            rotate: v("rotate", 0.0),
                        });
                    }
                }
                _ => {
                    items.draw(q, ctx, &frame);
                }
            }
        }
        m.items = items;
        m.body = m.standin();
        m
    }

    /// As a library's footprint.
    /// The body a standard package's name stands for: as long and wide as
    /// the name says, or as the fabrication layer draws it.
    fn standin(&self) -> Option<Extrusion> {
        let s = crate::package::shape(&self.name)?;
        let (sin, cos) = self.deg.to_radians().sin_cos();
        let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        let mut grow = |p: &Point| {
            let d = [
                p.x.mil() - mm(self.at[0]).mil(),
                p.y.mil() - mm(self.at[1]).mil(),
            ];
            let q = [d[0] * cos + d[1] * sin, d[1] * cos - d[0] * sin];
            b = [
                b[0].min(q[0]),
                b[1].min(q[1]),
                b[2].max(q[0]),
                b[3].max(q[1]),
            ];
        };
        let fab = LayerRef::Mechanical(if self.bottom { 14 } else { 13 });
        for t in self.items.tracks.iter().filter(|t| t.layer == fab) {
            grow(&t.start);
            grow(&t.end);
        }
        if let Some([l, w]) = s.size {
            let c = if b[0] < b[2] {
                [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0]
            } else {
                [0.0; 2]
            };
            // Along the pads.
            let p = &self.items.pads;
            let flat = p.len() < 2 || {
                let d = [
                    p[1].at.x.mil() - p[0].at.x.mil(),
                    p[1].at.y.mil() - p[0].at.y.mil(),
                ];
                (d[0] * cos + d[1] * sin).abs() >= (d[1] * cos - d[0] * sin).abs()
            };
            let h = if flat { [l, w] } else { [w, l] }.map(|v| v / 0.0508);
            b = [c[0] - h[0], c[1] - h[1], c[0] + h[0], c[1] + h[1]];
        }
        if b[2] - b[0] < 5.0 || b[3] - b[1] < 5.0 {
            return None;
        }
        let at = |x: f64, y: f64| [x * cos - y * sin, x * sin + y * cos];
        Some(Extrusion {
            outline: vec![
                at(b[0], b[1]),
                at(b[2], b[1]),
                at(b[2], b[3]),
                at(b[0], b[3]),
            ],
            lo: mm(0.0),
            hi: mm(s.height),
            color: s.color,
        })
    }

    pub fn footprint(self) -> Footprint {
        let i = self.items;
        Footprint {
            name: self.name,
            description: self.description,
            pads: i.pads,
            tracks: i.tracks,
            arcs: i.arcs,
            regions: i.areas,
            bodies: self.body.into_iter().collect(),
            texts: (i.texts.iter())
                .flat_map(|t| {
                    t.lines().into_iter().map(|l| FpText {
                        layer: t.layer.clone(),
                        at: point(l.at),
                        height: mm(t.height),
                        width: mm(t.stroke),
                        rotation_deg: t.deg,
                        mirror: t.mirror,
                        text: l.text,
                    })
                })
                .collect(),
            ..Default::default()
        }
    }
}
