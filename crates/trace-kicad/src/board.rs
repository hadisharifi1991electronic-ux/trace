//! `.kicad_pcb` boards.

use crate::custom::World;
use crate::geom::*;
use crate::items::*;
use crate::project::{Class, Project};
use crate::sexp::{Node, Reader};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use trace_core::*;

const NAMES: [&str; 1] = ["kicad_pcb"];

/// Reads a board from its text and, when there is one, its project's
/// (`.kicad_pro`) for classes and rules, and its custom rules
/// (`.kicad_dru`). `dir` is where 3D models beside the board are looked for.
pub fn read(
    text: &str,
    project: Option<&str>,
    custom: Option<&str>,
    dir: Option<&Path>,
) -> Result<Board, String> {
    let mut b = Build {
        custom: custom.unwrap_or_default().to_string(),
        project: project.map(Project::read).unwrap_or_default(),
        ctx: Ctx::two_layers(),
        ..Default::default()
    };
    let mut r = Reader::open(text, &NAMES)?;
    let mut any = false;
    while let Some(n) = r.step()? {
        any |= matches!(n, Node::List(_));
        b.take(&n);
    }
    if !any {
        return Err("an empty KiCad board".into());
    }
    Ok(b.finish(dir))
}

/// A pad or via that has rings only on the layers it joins something on.
struct Bare {
    index: usize,
    ends: bool,
    zones: Vec<u8>,
}

#[derive(Default)]
struct Build {
    board: Board,
    ctx: Ctx,
    project: Project,
    items: Items,
    edges: Vec<Vec<P>>,
    layer_names: Vec<String>,
    thickness: f64,
    has_stack: bool,
    /// Where the board says its 0,0 is (y up).
    origin: Option<P>,
    mask: Option<f64>,
    paste: Option<f64>,
    sliver: Option<f64>,
    tented: [bool; 2],
    bare_vias: Vec<Bare>,
    bare_pads: Vec<Bare>,
    /// Zone clearance (mm) by net.
    gaps: Vec<(Option<u32>, f64)>,
    /// The text of the `.kicad_dru`.
    custom: String,
    /// Zones and rule areas with a name, for custom rules.
    areas: Vec<(String, Vec<Point>)>,
    /// Parts whose pads all have a clearance of their own (mm).
    local: Vec<(String, f64)>,
    models: HashMap<String, Option<u32>>,
    wanted: Vec<(u32, Module)>,
}

impl Build {
    fn take(&mut self, n: &Node) {
        match n.name() {
            "general" => self.thickness = n.value("thickness").unwrap_or(0.0),
            "layers" => self.layers(n),
            "setup" => self.setup(n),
            "net" => {
                if let (Some(k), Some(name)) = (n.num(1), n.text(2)) {
                    self.ctx.add_net(Some(k as i64), &name);
                }
            }
            "net_class" => self.project.old_class(n),
            "module" | "footprint" => self.part(n),
            "segment" => {
                let layer = n.string("layer").and_then(|l| self.ctx.copper(&l));
                let net = self.ctx.net(n);
                if let (Some(a), Some(b), Some(l)) = (n.xy("start"), n.xy("end"), layer) {
                    let f = Frame::BOARD;
                    let w = n.value("width").unwrap_or(0.0);
                    self.items
                        .track(LayerRef::Copper(l), net, f.put(a), f.put(b), w);
                }
            }
            "arc" => {
                self.items.draw(n, &mut self.ctx, &Frame::BOARD);
            }
            "via" => self.via(n),
            "zone" => self.zone(n, None),
            "gr_text" | "gr_text_box" => self.text(n),
            "dimension" => self.dimension(n),
            "group" | "generated" | "embedded_fonts" | "embedded_files" => {}
            s if s.starts_with("gr_") => {
                self.items.draw(n, &mut self.ctx, &Frame::BOARD);
            }
            _ => {}
        }
    }

    fn layers(&mut self, n: &Node) {
        // Each is (number "name" kind "the user's name").
        let coppers: Vec<(String, Option<String>)> = (n.items().iter().skip(1))
            .filter_map(|l| {
                let name = l.text(1)?.into_owned();
                (name.ends_with(".Cu")).then(|| (name, l.text(3).map(|s| s.into_owned())))
            })
            .collect();
        // A list's first item is its number, which is no name to `name()`.
        let count = coppers.len().clamp(2, 64) as u8;
        self.ctx.copper = count;
        self.layer_names = vec![String::new(); count as usize];
        for (name, user) in coppers {
            if let Some(k) = self.ctx.copper(&name) {
                self.layer_names[k as usize] =
                    user.filter(|u| !u.trim().is_empty()).unwrap_or(name);
            }
        }
    }

    fn setup(&mut self, n: &Node) {
        self.origin = n
            .xy("aux_axis_origin")
            .filter(|p| *p != [0.0, 0.0])
            .map(|p| [p[0], -p[1]]);
        self.mask = n.value("pad_to_mask_clearance");
        self.sliver = n.value("solder_mask_min_width");
        self.paste = n.value("pad_to_paste_clearance").filter(|v| v.abs() > 1e-9);
        // Vias are covered with mask unless the board says otherwise.
        self.tented = match n.get("tenting") {
            Some(t) if t.get("front").is_some() || t.get("back").is_some() => {
                [t.flag("front"), t.flag("back")]
            }
            Some(t) => [t.has("front"), t.has("back")],
            None => {
                let open = (n.get("pcbplotparams")).is_some_and(|p| {
                    matches!(p.string("viasonmask").as_deref(), Some("true" | "yes"))
                });
                [!open; 2]
            }
        };
        if let Some(s) = n.get("stackup") {
            self.stackup(s);
        }
    }

    fn stackup(&mut self, s: &Node) {
        let mut layers: Vec<StackLayer> = Vec::new();
        let mut copper = 0usize;
        for l in s.all("layer") {
            let name = l.text(1).unwrap_or_default().into_owned();
            let kind = l.string("type").unwrap_or_default().to_ascii_lowercase();
            let is_copper = name.ends_with(".Cu") || kind == "copper";
            let is_mask = kind.contains("solder mask") || name.ends_with(".Mask");
            // Silkscreen and paste have no part in the board's body.
            let what = if is_copper {
                LayerKind::Copper
            } else if is_mask {
                LayerKind::SolderMask
            } else if kind.contains("silk") || kind.contains("paste") {
                continue;
            } else {
                LayerKind::Dielectric
            };
            // Sheets of one dielectric follow each other in one list.
            let mut sheets: Vec<Vec<&Node>> = vec![Vec::new()];
            for q in l.items().iter().skip(2) {
                match q {
                    Node::Atom("addsublayer", _) => sheets.push(Vec::new()),
                    q => sheets.last_mut().expect("one at least").push(q),
                }
            }
            let many = sheets.len() > 1;
            for (k, sheet) in sheets.iter().enumerate() {
                let get = |name: &str| sheet.iter().find(|q| q.name() == name);
                let num = |name: &str| get(name).and_then(|q| q.num(1));
                let label = match what {
                    LayerKind::Copper => {
                        copper += 1;
                        (self.layer_names.get(copper - 1).cloned())
                            .filter(|s| !s.is_empty())
                            .unwrap_or(name.clone())
                    }
                    LayerKind::SolderMask if name.starts_with('F') => "Top Solder".into(),
                    LayerKind::SolderMask => "Bottom Solder".into(),
                    _ if many => format!("{} {}", capital(&name), k + 1),
                    _ => capital(&name),
                };
                layers.push(StackLayer {
                    name: label,
                    altium_id: None,
                    kind: what,
                    thickness: mm(num("thickness").unwrap_or(0.0).max(0.0)),
                    dielectric_constant: num("epsilon_r")
                        .or((what == LayerKind::SolderMask).then_some(3.5)),
                    loss_tangent: num("loss_tangent"),
                    roughness_um: None,
                    material: get("material").and_then(|q| q.text(1)).map(|s| s.into()),
                    spec_ghz: None,
                    etch_factor: None,
                });
            }
        }
        if copper == self.ctx.copper as usize {
            self.board.stackup.layers = layers;
            self.has_stack = true;
        }
    }

    fn part(&mut self, n: &Node) {
        let mut m = Module::read(n, &mut self.ctx, false);
        let own = |n: &Node| n.value("clearance").filter(|v| *v > 0.0);
        let whole = own(n);
        let gaps = n.all("pad").filter(|p| p.get("net").is_some());
        let gaps: Vec<Option<f64>> = gaps.map(|p| whole.or(own(p))).collect();
        let first_gap = gaps.first().copied().flatten();
        let local_gap = first_gap.filter(|g| gaps.iter().all(|x| *x == Some(*g)));
        let index = self.board.components.len() as u32;
        let me = Some(index);
        let first = self.items.pads.len();
        // Pads whose unused inner rings are left out, in file order; only
        // plated ones have them.
        for (k, p) in n
            .all("pad")
            .filter(|p| p.text(2).is_some_and(|t| t.contains("thru_hole")))
            .enumerate()
        {
            if p.flag("remove_unused_layers") {
                let at = (m.items.pads.iter().enumerate())
                    .filter(|(_, q)| q.layer == LayerRef::AllCopper)
                    .nth(k);
                if let Some((i, _)) = at {
                    self.bare_pads.push(Bare {
                        index: first + i,
                        ends: p.flag("keep_end_layers"),
                        zones: self.zones_of(p),
                    });
                }
            }
        }
        let mut items = std::mem::take(&mut m.items);
        for p in &mut items.pads {
            p.component = me;
        }
        for t in &mut items.tracks {
            t.component = me;
        }
        for a in &mut items.arcs {
            a.component = me;
        }
        for a in &mut items.areas {
            a.component = me;
        }
        for t in &items.texts {
            for l in t.lines() {
                let p = font::Placing {
                    at: point(l.at),
                    height: mm(t.height),
                    width: mm(t.stroke),
                    rotation_deg: t.deg,
                    mirror: t.mirror,
                    length: l.length.map(mm),
                };
                items
                    .tracks
                    .extend(font::text_tracks(&l.text, &p, t.layer.clone(), me));
            }
        }
        if let Some(g) = local_gap {
            self.local.push((m.reference.clone(), g));
        }
        self.items.pads.append(&mut items.pads);
        self.items.tracks.append(&mut items.tracks);
        self.items.arcs.append(&mut items.arcs);
        self.items.areas.append(&mut items.areas);
        self.edges.append(&mut items.edges);
        for z in n.all("zone") {
            self.zone(z, me);
        }
        let mut params = m.fields.clone();
        if !m.value.trim().is_empty() {
            params.insert("Value".into(), m.value.clone());
        }
        if m.net_tie {
            self.board.net_ties.push(m.reference.clone());
        }
        self.board.components.push(Component {
            designator: m.reference.clone(),
            footprint: m.name.clone(),
            library_ref: None,
            x: mm(m.at[0]),
            y: mm(m.at[1]),
            rotation_deg: m.deg,
            side: if m.bottom { Side::Bottom } else { Side::Top },
            sheet: m.sheet.clone(),
            params,
            locked: m.locked,
        });
        if !m.models.is_empty() || m.body.is_some() {
            self.wanted.push((index, m));
        }
    }

    /// The inner layers the file says a zone joins a pad or via on.
    fn zones_of(&self, n: &Node) -> Vec<u8> {
        n.get("zone_layer_connections")
            .map_or(Vec::new(), |z| self.ctx.coppers(z))
    }

    fn via(&mut self, n: &Node) {
        let Some(at) = n.xy("at") else { return };
        let layers = n.get("layers").map_or(Vec::new(), |l| self.ctx.coppers(l));
        let last = self.ctx.copper - 1;
        let (from, to) = match (layers.first(), layers.last()) {
            (Some(&a), Some(&b)) => (a, b),
            _ => (0, last),
        };
        let size = n.value("size").unwrap_or(0.0);
        let covered = |k: usize, side: &str| match n.get("tenting") {
            Some(t) => match t.string(side).as_deref() {
                Some("yes") => true,
                Some("no") => false,
                Some(_) => self.tented[k],
                None if t.has(side) => true,
                None if t.has("none") => false,
                None => self.tented[k],
            },
            None => self.tented[k],
        };
        let fab = Fab {
            tent_top: covered(0, "front"),
            tent_bottom: covered(1, "back"),
            ..Default::default()
        };
        let mut rings = Vec::new();
        if let Some(s) = n.get("padstack") {
            // Each layer's own size; "Inner" is every inner layer's.
            let mut d = vec![size; self.ctx.copper as usize];
            for l in s.all("layer") {
                let Some(v) = l.value("size") else { continue };
                match l.text(1).as_deref() {
                    Some("Inner") => d[1..last as usize].fill(v),
                    Some(name) => {
                        if let Some(k) = self.ctx.copper(name) {
                            d[k as usize] = v;
                        }
                    }
                    None => {}
                }
            }
            if d.iter().any(|v| (v - size).abs() > 1e-9) {
                rings = (from..=to).map(|l| (l, mm(d[l as usize]))).collect();
            }
        }
        if n.flag("remove_unused_layers") {
            self.bare_vias.push(Bare {
                index: self.board.geometry.vias.len(),
                ends: n.flag("keep_end_layers"),
                zones: self.zones_of(n),
            });
        }
        let net = self.ctx.net(n);
        self.board.geometry.vias.push(Via {
            net,
            from_layer: from,
            to_layer: to,
            at: point(Frame::BOARD.put(at)),
            diameter: mm(size),
            hole: mm(n.value("drill").unwrap_or(0.0)),
            rings,
            fab,
        });
    }

    fn zone(&mut self, n: &Node, component: Option<u32>) {
        let net = self.ctx.net(n);
        let f = Frame::BOARD;
        let layers = n.get("layers").or(n.get("layer"));
        let layers = layers.map_or(Vec::new(), |l| self.ctx.coppers(l));
        let rings: Vec<Vec<Point>> = n
            .all("polygon")
            .map(|p| points(&ring(p, &f)))
            .filter(|r| r.len() >= 3)
            .collect();
        if let Some(name) = n.string("name").filter(|s| !s.trim().is_empty()) {
            if component.is_none() {
                (self.areas).extend(rings.first().map(|r| (name, r.clone())));
            }
        }
        if let Some(k) = n.get("keepout") {
            let barred = |s: &str| k.string(s).as_deref() == Some("not_allowed");
            let mut what = 0;
            for (name, bit) in [
                ("tracks", geometry::bars::TRACK),
                ("vias", geometry::bars::VIA),
                ("copperpour", geometry::bars::COPPER),
                ("pads", geometry::bars::SMD_PAD | geometry::bars::TH_PAD),
            ] {
                if barred(name) {
                    what |= bit;
                }
            }
            if what == 0 {
                return;
            }
            let on: Vec<Option<u8>> = if layers.len() == self.ctx.copper as usize {
                vec![None]
            } else {
                layers.into_iter().map(Some).collect()
            };
            for r in &rings {
                for l in &on {
                    let mut p = polygon(LayerRef::keep(*l, what), None, r.clone());
                    p.component = component;
                    self.board.geometry.areas.push(p);
                }
            }
            return;
        }
        let drop = (n.get("attr")).is_some_and(|a| a.get("teardrop").is_some());
        let fill = n.get("fill");
        let fv = |k: &str| fill.and_then(|f| f.value(k));
        let connect = n.get("connect_pads");
        let gap = connect.and_then(|c| c.value("clearance")).unwrap_or(0.0);
        let mil = |v: f64| v / 0.0254;
        let relief = Join::Relief {
            gap: mil(fv("thermal_gap").unwrap_or(0.5)),
            width: mil(fv("thermal_bridge_width").unwrap_or(0.5)),
            spokes: 4,
            diagonal: false,
        };
        let has = |w: &str| connect.is_some_and(|c| c.has(w));
        let joins = if has("yes") {
            PourConnect {
                th_pads: Join::Direct,
                smd_pads: Join::Direct,
                vias: Join::Direct,
            }
        } else if has("no") {
            let none = Join::None { gap: mil(gap) };
            PourConnect {
                th_pads: none,
                smd_pads: none,
                vias: Join::Direct,
            }
        } else if has("thru_hole_only") {
            PourConnect {
                th_pads: relief,
                smd_pads: Join::Direct,
                vias: Join::Direct,
            }
        } else {
            PourConnect {
                th_pads: relief,
                smd_pads: relief,
                vias: Join::Direct,
            }
        };
        let hatch = fill
            .filter(|f| f.string("mode").as_deref() == Some("hatch"))
            .map(|f| {
                let w = f.value("hatch_thickness").unwrap_or(0.25);
                let deg = f.value("hatch_orientation").unwrap_or(0.0);
                Hatch {
                    style: if (deg.rem_euclid(90.0) - 45.0).abs() < 22.5 {
                        HatchStyle::Grid45
                    } else {
                        HatchStyle::Grid90
                    },
                    width: mil(w),
                    grid: mil(w + f.value("hatch_gap").unwrap_or(0.5)),
                }
            });
        let mut pours: Vec<(u8, u32)> = Vec::new();
        if !drop && component.is_none() {
            if gap > 0.0 {
                self.gaps.push((net, gap));
            }
            for r in &rings {
                for &l in &layers {
                    let index = self.board.geometry.pours.len() as u32;
                    pours.push((l, index));
                    self.board.geometry.pours.push(Pour {
                        layer: LayerRef::Copper(l),
                        net,
                        outline: r.clone(),
                        // 0: islands go, 1: they stay, 2: those under the area go.
                        remove_dead: fv("island_removal_mode").unwrap_or(0.0) == 0.0,
                        kicad: true,
                        min_width: mil(n.value("min_thickness").unwrap_or(0.0)),
                        // KiCad fills the highest priority first.
                        order: -(n.value("priority").unwrap_or(0.0) as i32),
                        min_island: if fv("island_removal_mode") == Some(2.0) {
                            fv("island_area_min").unwrap_or(0.0) / (0.0254 * 0.0254)
                        } else {
                            0.0
                        },
                        connect: Some(joins),
                        hatch,
                        shelved: false,
                    });
                }
            }
        }
        for p in n.all("filled_polygon") {
            let named = p.string("layer").and_then(|l| self.ctx.copper(&l));
            let Some(l) = named.or(layers.first().copied()) else {
                continue;
            };
            let (outline, holes) = unfold(&points(&ring(p, &f)));
            if outline.len() < 3 {
                continue;
            }
            self.board.geometry.polygons.push(Polygon {
                holes,
                pour: pours.iter().find(|p| p.0 == l).map(|p| p.1),
                component,
                teardrop: drop,
                ..polygon(LayerRef::Copper(l), net, outline)
            });
        }
    }

    fn text(&mut self, n: &Node) {
        let text = n.text(1).unwrap_or_default();
        let title = |k: &str| (k == "LAYER").then(|| n.string("layer")).flatten();
        let text = filled(&text, &title);
        let t = if n.get("at").is_some() {
            Text::read(n, text, &self.ctx, &Frame::BOARD, false)
        } else {
            None
        };
        if let Some(t) = t {
            self.write(&t);
        }
    }

    fn write(&mut self, t: &Text) {
        for l in t.lines() {
            self.note(t.note(l));
        }
    }

    fn note(&mut self, n: note::Note) {
        let strokes = n.strokes();
        if !strokes.is_empty() {
            self.items.tracks.extend(strokes);
            self.board.geometry.notes.push(n);
        }
    }

    fn dimension(&mut self, n: &Node) {
        let Some(layer) = n.string("layer").and_then(|l| self.ctx.layer(&l)) else {
            return;
        };
        let text = n.get("gr_text");
        let size = text
            .and_then(|t| t.get("effects")?.get("font")?.value("size"))
            .unwrap_or(1.0);
        let width = (n.get("style").and_then(|s| s.value("thickness")))
            .or(n.value("width"))
            .unwrap_or(0.15);
        let units = match n.get("format").and_then(|f| f.value("units")) {
            Some(u) if u < 2.0 => select::Units::Mil,
            _ => select::Units::Mm,
        };
        let ends = n.get("pts").map(|p| {
            (p.all("xy").filter_map(Node::pair))
                .map(|p| [p[0], -p[1]])
                .collect::<Vec<P>>()
        });
        let kind = n.string("type").unwrap_or_default();
        let style = select::TextStyle {
            layer: layer.clone(),
            height: size / 0.0254,
            width: width / 0.0254,
            rotation_deg: 0.0,
            mirror: false,
        };
        let high = n.value("height").unwrap_or(0.0);
        let known = match (ends.as_deref(), kind.as_str()) {
            (Some(&[a, b]), "aligned") => Some((a, b, -high)),
            // Measured along x or along y alone.
            (Some(&[a, b]), "orthogonal") => {
                if n.value("orientation").unwrap_or(0.0) == 0.0 {
                    let b = [b[0], a[1]];
                    Some((a, b, if b[0] > a[0] { -high } else { high }))
                } else {
                    let b = [a[0], b[1]];
                    Some((a, b, if b[1] < a[1] { high } else { -high }))
                }
            }
            _ => None,
        };
        if let Some((a, b, off)) = known.filter(|(a, b, _)| dist(*a, *b) > 1e-3) {
            let mil = |p: P| [p[0] / 0.0254, p[1] / 0.0254];
            self.note(note::Note::dimension(
                mil(a),
                mil(b),
                off / 0.0254,
                &style,
                units,
            ));
            return;
        }
        // The other kinds, and the older files: their lines and text.
        for q in n.items() {
            if let Some(p) = q.get("pts") {
                let r: Vec<P> = (p.all("xy").filter_map(Node::pair))
                    .map(|p| [p[0], -p[1]])
                    .collect();
                for s in r.windows(2) {
                    self.items.track(layer.clone(), None, s[0], s[1], width);
                }
            }
        }
        if kind == "leader" || kind == "radial" {
            if let Some(&[a, b]) = ends.as_deref() {
                self.items.track(layer, None, a, b, width);
            }
        }
        if let Some(t) = text {
            self.text(t);
        }
    }

    /// Outline and cut-outs from the edge layer's lines.
    fn outline(&mut self) {
        self.edges.append(&mut self.items.edges);
        let (mut closed, open) = rings(std::mem::take(&mut self.edges));
        if closed.is_empty() {
            // An outline left open somewhere: closed by its shortest way.
            closed.extend(
                open.into_iter()
                    .filter(|r| r.len() >= 3 && area(r).abs() > 1.0),
            );
        }
        let Some(k) = (0..closed.len())
            .max_by(|&a, &b| area(&closed[a]).abs().total_cmp(&area(&closed[b]).abs()))
        else {
            return;
        };
        let outer = ccw(closed.swap_remove(k));
        let g = &mut self.board.geometry;
        g.slots = (closed.iter())
            .filter(|r| inside(r[0], &outer))
            .map(|r| points(r))
            .collect();
        g.outline = points(&outer);
    }

    /// Rings of the pads and vias that have none where they join nothing.
    fn bare_rings(&mut self) {
        let last = self.ctx.copper - 1;
        if last < 2 || (self.bare_vias.is_empty() && self.bare_pads.is_empty()) {
            return;
        }
        let g = &mut self.board.geometry;
        // Where tracks end, by layer, to a micrometre.
        let key = |p: Point| (p.x.0.div_euclid(1000), p.y.0.div_euclid(1000));
        let mut ends: HashSet<(u8, i64, i64)> = HashSet::new();
        let mut mark = |l: &LayerRef, p: Point| {
            if let LayerRef::Copper(l) = l {
                let (x, y) = key(p);
                ends.insert((*l, x, y));
            }
        };
        for t in &g.tracks {
            mark(&t.layer, t.start);
            mark(&t.layer, t.end);
        }
        for a in &g.arcs {
            for deg in [a.start_deg, a.end_deg] {
                let (s, c) = turn(deg);
                let (cx, cy) = (a.center.x.mm(), a.center.y.mm());
                mark(
                    &a.layer,
                    point([cx + a.radius.mm() * c, cy + a.radius.mm() * s]),
                );
            }
        }
        let met = |l: u8, p: Point| {
            let (x, y) = key(p);
            (-1..=1).any(|i| (-1..=1).any(|j| ends.contains(&(l, x + i, y + j))))
        };
        let has = |b: &Bare, l: u8, (from, to): (u8, u8), p: Point| {
            (b.ends && (l == from || l == to)) || b.zones.contains(&l) || met(l, p)
        };
        for b in &self.bare_vias {
            let v = &mut g.vias[b.index];
            let span = (v.from_layer, v.to_layer);
            let had = std::mem::take(&mut v.rings);
            v.rings = (span.0..=span.1)
                .map(|l| {
                    let d = had.iter().find(|r| r.0 == l).map_or(v.diameter, |r| r.1);
                    (l, if has(b, l, span, v.at) { d } else { v.hole })
                })
                .collect();
            if v.rings.iter().all(|r| r.1 == v.diameter) {
                v.rings.clear();
            }
        }
        for b in &self.bare_pads {
            let Some(p) = g.pads.get_mut(b.index) else {
                continue;
            };
            let on: Vec<u8> = (0..=last).filter(|&l| has(b, l, (0, last), p.at)).collect();
            if on.len() == last as usize + 1 || on.is_empty() {
                continue;
            }
            p.stack = (on.into_iter())
                .map(|layer| Land {
                    layer,
                    shape: p.shape,
                    size_x: p.size_x,
                    size_y: p.size_y,
                    rotation_deg: p.rotation_deg,
                    outline: p.outline.clone(),
                })
                .collect();
        }
    }

    fn finish(mut self, dir: Option<&Path>) -> Board {
        self.outline();
        let items = std::mem::take(&mut self.items);
        let g = &mut self.board.geometry;
        g.pads = items.pads;
        g.tracks = items.tracks;
        g.arcs = items.arcs;
        for a in items.areas {
            if matches!(a.layer, LayerRef::Copper(_)) {
                g.polygons.push(a);
            } else {
                g.areas.push(a);
            }
        }
        g.per_layer_copper = true;
        self.bare_rings();
        self.board.nets = (self.ctx.nets.iter())
            .map(|n| Net {
                name: n.clone(),
                ..Default::default()
            })
            .collect();
        if !self.has_stack {
            let t = if self.thickness > 0.05 {
                self.thickness
            } else {
                1.6
            };
            let mut s = newdoc::stackup(self.ctx.copper.min(32), t / 0.0254);
            let coppers = s.layers.iter_mut().filter(|l| l.kind == LayerKind::Copper);
            for (l, name) in coppers.zip(&self.layer_names) {
                if !name.is_empty() {
                    l.name = name.clone();
                }
            }
            self.board.stackup = s;
        }
        self.bodies(dir);
        self.shift();
        let g = &self.board.geometry;
        self.board.stats = BoardStats {
            tracks: g.tracks.len(),
            vias: g.vias.len(),
            pads: g.pads.len(),
            polygons: g.polygons.len(),
        };
        self.board.diff_pairs = zcheck::name_pairs(&self.board);
        self.rules();
        connectivity::analyse(&mut self.board);
        self.board
    }

    /// KiCad's 0,0 is the corner of the paper: here it is the board's own
    /// origin where it has one, else the outline's lower left corner.
    fn shift(&mut self) {
        let g = &mut self.board.geometry;
        let low = |f: fn(&Point) -> i64| g.outline.iter().map(f).min();
        let o = match (self.origin, low(|p| p.x.0), low(|p| p.y.0)) {
            (Some(p), ..) => point(p),
            (None, Some(x), Some(y)) => Point {
                x: Length(x),
                y: Length(y),
            },
            _ => return,
        };
        let go = |p: &mut Point| {
            p.x.0 -= o.x.0;
            p.y.0 -= o.y.0;
        };
        let all = |v: &mut Vec<Point>| v.iter_mut().for_each(go);
        all(&mut g.outline);
        g.slots.iter_mut().for_each(all);
        for t in &mut g.tracks {
            go(&mut t.start);
            go(&mut t.end);
        }
        g.arcs.iter_mut().for_each(|a| go(&mut a.center));
        g.vias.iter_mut().for_each(|v| go(&mut v.at));
        for p in &mut g.pads {
            go(&mut p.at);
            all(&mut p.outline);
            p.stack.iter_mut().for_each(|l| all(&mut l.outline));
        }
        for p in g.polygons.iter_mut().chain(&mut g.areas) {
            all(&mut p.outline);
            p.holes.iter_mut().for_each(all);
        }
        g.pours.iter_mut().for_each(|p| all(&mut p.outline));
        self.areas.iter_mut().for_each(|a| all(&mut a.1));
        g.bodies.iter_mut().for_each(|b| go(&mut b.at));
        for n in &mut g.notes {
            match &mut n.what {
                note::What::Text { at, .. } => go(at),
                note::What::Dim { a, b, .. } => {
                    go(a);
                    go(b);
                }
                note::What::Gauge { points, .. } => all(points),
            }
        }
        for c in &mut self.board.components {
            c.x.0 -= o.x.0;
            c.y.0 -= o.y.0;
        }
    }

    /// 3D models kept beside the board or with KiCad (STEP files only);
    /// a standard package without one gets a plain body.
    fn bodies(&mut self, dir: Option<&Path>) {
        for (part, m) in std::mem::take(&mut self.wanted) {
            let had = self.board.geometry.bodies.len();
            for w in &m.models {
                let index = match self.models.get(&w.path) {
                    Some(k) => *k,
                    None => {
                        let k = dir
                            .and_then(|d| find_model(&w.path, d))
                            .map(|(name, step)| {
                                self.board.geometry.models.push(Model3d {
                                    name,
                                    step: std::sync::Arc::new(step),
                                });
                                self.board.geometry.models.len() as u32 - 1
                            });
                        self.models.insert(w.path.clone(), k);
                        k
                    }
                };
                let Some(model) = index.filter(|_| w.scale.iter().all(|s| (s - 1.0).abs() < 0.01))
                else {
                    continue;
                };
                // On the bottom the part's own y runs the other way.
                let y = if m.bottom { w.offset[1] } else { -w.offset[1] };
                let at = Frame {
                    at: m.at,
                    deg: m.deg,
                }
                .put([w.offset[0], y]);
                self.board.geometry.bodies.push(Body3d {
                    component: Some(part),
                    model,
                    at: point(at),
                    rotation_deg: 0.0,
                    // The part's own turn is in the last one (`Body3d`).
                    model_rotation_deg: [
                        -w.rotate[0],
                        -w.rotate[1],
                        -w.rotate[2] + if m.bottom { -m.deg } else { m.deg },
                    ],
                    standoff: mm(w.offset[2]),
                    bottom: m.bottom,
                    opacity: 1.0,
                    extruded: None,
                });
            }
            if let (Some(e), true) = (m.body, self.board.geometry.bodies.len() == had) {
                self.board.geometry.bodies.push(Body3d {
                    component: Some(part),
                    model: u32::MAX,
                    at: point(m.at),
                    rotation_deg: 0.0,
                    model_rotation_deg: [0.0; 3],
                    standoff: mm(0.0),
                    bottom: m.bottom,
                    opacity: 1.0,
                    extruded: Some(e),
                });
            }
        }
    }

    fn rules(&mut self) {
        let project = std::mem::take(&mut self.project);
        let by_class = project.sort_nets(&self.ctx.nets);
        let b = &mut self.board;
        let mil = |v: f64| rules::fmt_mil(v / 0.0254);
        let mut out: Vec<Rule> = Vec::new();
        let mut add = |kind: &str,
                       name: Option<String>,
                       scope: Option<Vec<String>>,
                       kv: &[(&str, Option<f64>)]| {
            if kv.iter().all(|(_, v)| v.is_none()) {
                return;
            }
            let mut r = rules::new_rule(&out, kind);
            for (k, v) in kv {
                if let Some(v) = v {
                    rules::set_param(&mut r, k, mil(*v));
                }
            }
            if let Some(n) = name {
                r.name = n;
            }
            if let Some(s) = scope {
                r.scope = s;
            }
            out.push(r);
        };
        // KiCad sets no greatest size: nothing on the board is over it.
        let g = &b.geometry;
        let most = [
            (g.tracks.iter().map(|t| t.width.0)).max(),
            (g.vias.iter().map(|v| v.diameter.0)).max(),
            (g.vias.iter().map(|v| v.hole.0)).max(),
        ]
        .map(|v| Length(v.unwrap_or(0)).mil() * 0.0254);
        let floor = &project.least;
        let over = |v: Option<f64>, low: Option<f64>| v.map(|v| v.max(low.unwrap_or(0.0)));
        // The least sizes are the board's own; a class only prefers.
        let min_or = |low: Option<f64>, v: Option<f64>| {
            low.filter(|v| *v > 0.0)
                .or(v.map(|v| if floor.known { 0.0 } else { v }))
        };
        for c in &project.classes {
            let class = c.name != "Default";
            let members = by_class.get(&c.name).cloned().unwrap_or_default();
            if class {
                if members.is_empty() {
                    continue;
                }
                b.net_classes.push(NetClass {
                    name: c.name.clone(),
                    members,
                });
            }
            let named = |k: &str| class.then(|| format!("{k}_{}", c.name));
            let one = rules::scope_of("InNetClass", &c.name);
            let scope = |second: bool| {
                class.then(|| {
                    if second {
                        vec![one.clone(), "All".to_string()]
                    } else {
                        vec![one.clone()]
                    }
                })
            };
            let gap = over(c.clearance, floor.clearance);
            add(
                "Clearance",
                named("Clearance"),
                scope(true),
                &[("GAP", gap), ("GENERICCLEARANCE", gap)],
            );
            // The two sides of a pair run at the pair's own gap.
            let close = c.pair_gap.filter(|g| *g > 0.0 && !b.diff_pairs.is_empty());
            if let (Some(g), Some(all)) = (close, gap) {
                if g < all {
                    let s = if class {
                        format!("InAnyDifferentialPair And {one}")
                    } else {
                        "InAnyDifferentialPair".to_string()
                    };
                    add(
                        "Clearance",
                        Some(format!("Clearance_Pairs_{}", c.name)),
                        Some(vec![s; 2]),
                        &[("GAP", close), ("GENERICCLEARANCE", close)],
                    );
                }
            }
            if class || close.is_some() {
                add(
                    "DiffPairsRouting",
                    named("DiffPairsRouting"),
                    scope(false),
                    &[
                        ("MINLIMIT", min_or(floor.clearance, close)),
                        ("MOSTFREQGAP", close),
                        ("MAXLIMIT", close.map(|g| g.max(1.0))),
                    ],
                );
            }
            // A pair's tracks have a width of their own.
            let pw = over(c.pair_track.filter(|w| *w > 0.0), floor.track);
            if let (Some(_), true) = (
                pw,
                !b.diff_pairs.is_empty() && pw != over(c.track, floor.track),
            ) {
                let s = if class {
                    format!("InAnyDifferentialPair And {one}")
                } else {
                    "InAnyDifferentialPair".to_string()
                };
                add(
                    "Width",
                    Some(format!("Width_Pairs_{}", c.name)),
                    Some(vec![s]),
                    &[
                        ("MINLIMIT", min_or(floor.track, pw)),
                        ("PREFEREDWIDTH", pw),
                        ("MAXLIMIT", pw.map(|w| w.max(5.0).max(most[0]))),
                    ],
                );
            }
            let w = over(c.track, floor.track);
            add(
                "Width",
                named("Width"),
                scope(false),
                &[
                    ("MINLIMIT", min_or(floor.track, w)),
                    ("PREFEREDWIDTH", w),
                    ("MAXLIMIT", w.map(|w| w.max(5.0).max(most[0]))),
                ],
            );
            add(
                "RoutingVias",
                named("RoutingVias"),
                scope(false),
                &[
                    ("MINWIDTH", min_or(floor.via, c.via)),
                    ("WIDTH", c.via),
                    ("MAXWIDTH", c.via.map(|v| v.max(1.27).max(most[1]))),
                    ("MINHOLEWIDTH", min_or(floor.drill, c.drill)),
                    ("HOLEWIDTH", c.drill),
                    ("MAXHOLEWIDTH", c.drill.map(|v| v.max(0.7112).max(most[2]))),
                ],
            );
        }
        // How far pours keep off: the gap most zones have is the board's,
        // the nets with others get their own.
        let mut count: BTreeMap<i64, usize> = BTreeMap::new();
        let mut by_net: BTreeMap<Option<u32>, f64> = BTreeMap::new();
        for (net, gap) in &self.gaps {
            *count.entry((gap * 1e4).round() as i64).or_default() += 1;
            let e = by_net.entry(*net).or_insert(*gap);
            *e = e.min(*gap);
        }
        let usual = (count.iter().max_by_key(|(_, n)| **n)).map(|(g, _)| *g as f64 / 1e4);
        if let Some(usual) = usual {
            // KiCad keeps the largest of the zone's gap and the two nets'
            // class gaps.
            let gap_of = |c: &str| {
                let c = project.classes.iter().find(|k| k.name == c);
                over(c.and_then(|c| c.clearance), floor.clearance).unwrap_or(0.0)
            };
            let base = gap_of("Default");
            let mut class_of: HashMap<&str, &str> = HashMap::new();
            for (c, nets) in &by_class {
                class_of.extend(nets.iter().map(|n| (n.as_str(), c.as_str())));
            }
            let mut groups: BTreeMap<i64, Vec<String>> = BTreeMap::new();
            for (n, g) in &by_net {
                let Some(net) = n.and_then(|n| b.nets.get(n as usize)) else {
                    continue;
                };
                let class = class_of.get(net.name.as_str()).unwrap_or(&"Default");
                let g = g.max(gap_of(class));
                if (g - usual.max(base)).abs() > 1e-4 || g < base {
                    let to = groups.entry((g * 1e4).round() as i64).or_default();
                    to.push(rules::scope_of("InNet", &net.name));
                }
            }
            let mut all: Vec<(String, String, f64)> = (groups.into_iter().enumerate())
                .map(|(k, (g, nets))| {
                    let nets = match &nets[..] {
                        [one] => one.clone(),
                        many => format!("({})", many.join(" Or ")),
                    };
                    let name = format!("Clearance_Pour_{}", k + 1);
                    (name, format!("InPolygon And {nets}"), g as f64 / 1e4)
                })
                .collect();
            all.push(("Clearance_Pours".into(), "InPolygon".into(), usual));
            for (name, scope, g) in all {
                let most = g.max(base);
                for c in by_class.keys() {
                    let to = g.max(gap_of(c));
                    if (to - most).abs() > 1e-4 {
                        let to = Some(to);
                        add(
                            "Clearance",
                            Some(format!("{name}_{c}")),
                            Some(vec![scope.clone(), rules::scope_of("InNetClass", c)]),
                            &[("GAP", to), ("GENERICCLEARANCE", to)],
                        );
                    }
                }
                add(
                    "Clearance",
                    Some(name),
                    Some(vec![scope, "All".into()]),
                    &[("GAP", Some(most)), ("GENERICCLEARANCE", Some(most))],
                );
            }
        }
        if b.geometry.areas.iter().any(|a| a.layer.keepout().is_some()) {
            // KiCad fills and routes right up to a keepout's edge.
            add(
                "Clearance",
                Some("Clearance_Keepouts".into()),
                Some(vec!["IsKeepout".into(), "All".into()]),
                &[("GAP", Some(0.0)), ("GENERICCLEARANCE", Some(0.0))],
            );
        }
        // Limits a project leaves out are none, not Altium's usual ones.
        let or_none = |v: Option<f64>| v.or(floor.known.then_some(0.0));
        add(
            "HoleSize",
            None,
            None,
            &[("MINLIMIT", or_none(floor.drill)), ("MAXLIMIT", Some(25.4))],
        );
        for (kind, key, v) in [
            ("HoleToHoleClearance", "GAP", or_none(floor.holes)),
            ("MinimumAnnularRing", "MINIMUMRING", or_none(floor.ring)),
            ("BoardOutlineClearance", "GAP", or_none(floor.edge)),
            (
                "SilkToSolderMaskClearance",
                "MINSILKSCREENTOMASKGAP",
                or_none(floor.silk),
            ),
            (
                "SilkToSilkClearance",
                "SILKTOSILKCLEARANCE",
                or_none(floor.silk),
            ),
            (
                "MinimumSolderMaskSliver",
                "MINSOLDERMASKWIDTH",
                self.sliver.or(or_none(None)),
            ),
            ("SolderMaskExpansion", "EXPANSION", self.mask),
            ("PasteMaskExpansion", "EXPANSION", self.paste),
            // KiCad's parts may lie side by side, courtyard to courtyard.
            ("ComponentClearance", "GAP", Some(0.0)),
        ] {
            add(kind, None, None, &[(key, v)]);
        }
        // A part's pads may have a clearance of their own, which stands
        // before the class's and the pours'.
        let mut local: BTreeMap<i64, Vec<String>> = BTreeMap::new();
        for (part, gap) in &self.local {
            let of = local.entry((gap * 1e4).round() as i64).or_default();
            of.push(rules::scope_of("InComponent", part));
        }
        for (k, (gap, parts)) in local.iter().rev().enumerate() {
            let gap = over(Some(*gap as f64 / 1e4), floor.clearance);
            let s = format!("IsPad And ({})", parts.join(" Or "));
            add(
                "Clearance",
                Some(format!("Clearance_Pads_{}", k + 1)),
                Some(vec![s, "All".into()]),
                &[("GAP", gap), ("GENERICCLEARANCE", gap)],
            );
        }
        // Pours keep back from bare holes by the board's own gap.
        if let Some(hole) = floor.hole.map(|h| h / 0.0254) {
            for r in out
                .iter_mut()
                .filter(|r| r.name.starts_with("Clearance_Pour"))
            {
                let gap = r.params.get("GAP").and_then(|v| Length::parse(v));
                if gap.is_some_and(|g| g.mil() < hole) {
                    let v = format!("ClearanceObj_Poly-ClearanceObj_Hole:{:.0}", hole * 1e4);
                    rules::set_param(r, "OBJECTCLEARANCES", v);
                }
            }
        }
        order_rules(&mut out);
        // The project's custom rules go before them all.
        let world = World {
            classes: b.net_classes.iter().map(|c| c.name.clone()).collect(),
            layers: (0..self.ctx.copper)
                .map(|k| {
                    let name = match k {
                        0 => "F.Cu".to_string(),
                        k if k + 1 == self.ctx.copper => "B.Cu".to_string(),
                        k => format!("In{k}.Cu"),
                    };
                    let own = self.layer_names.get(k as usize).filter(|s| !s.is_empty());
                    let own = own.unwrap_or(&name).clone();
                    (name, own)
                })
                .collect(),
            areas: self.areas.iter().map(|a| a.0.clone()).collect(),
        };
        let custom = crate::custom::read(&self.custom, &world);
        for r in &mut out {
            r.priority += custom.iter().filter(|c| c.kind == r.kind).count() as i64;
        }
        // The areas they name are rooms.
        for (name, ring) in &self.areas {
            let term = |t: &str| rules::scope_of(t, name);
            let (a, b) = (term("TouchesRoom"), term("WithinRoom"));
            if !(custom.iter().flat_map(|r| &r.scope)).any(|s| s.contains(&a) || s.contains(&b)) {
                continue;
            }
            let mut r = rules::new_rule(&out, "RoomDefinition");
            r.name = name.clone();
            // It only names a place: parts may lie across its edge.
            r.enabled = false;
            for (i, p) in ring.iter().chain(ring.first()).enumerate() {
                rules::set_param(&mut r, &format!("VX{i}"), rules::fmt_mil(p.x.mil()));
                rules::set_param(&mut r, &format!("VY{i}"), rules::fmt_mil(p.y.mil()));
            }
            out.push(r);
        }
        out.splice(0..0, custom);
        // What the project does not check is off here too.
        let ignored = |kind: &str| {
            let k = match kind {
                "Clearance" => "clearance",
                "Width" => "track_width",
                "ComponentClearance" => "courtyards_overlap",
                "SilkToSolderMaskClearance" => "silk_over_copper",
                "SilkToSilkClearance" => "silk_overlap",
                "MinimumSolderMaskSliver" => "solder_mask_bridge",
                "MinimumAnnularRing" => "annular_width",
                "HoleToHoleClearance" => "hole_to_hole",
                "BoardOutlineClearance" => "copper_edge_clearance",
                "HoleSize" => "drill_out_of_range",
                "Length" => "length_out_of_range",
                "MaximumViaCount" => "too_many_vias",
                "UnRoutedNet" => "unconnected_items",
                _ => return false,
            };
            project.ignored.iter().any(|i| i == k)
        };
        b.rules = out;
        b.rules = rules::filled(b);
        for r in b.rules.iter_mut().filter(|r| ignored(&r.kind)) {
            r.enabled = false;
        }
    }
}

/// Of each kind the narrow scopes come before the rule for all.
fn order_rules(rules: &mut [Rule]) {
    let mut kinds: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, r) in rules.iter().enumerate() {
        kinds.entry(r.kind.clone()).or_default().push(i);
    }
    for v in kinds.values_mut() {
        v.sort_by_key(|&i| {
            let r = &rules[i];
            let s = r.scope[0].as_str();
            // Keepouts, pairs and single pours before pours and classes.
            (
                match s {
                    "All" => 4,
                    "InPolygon" => 2,
                    _ if s.starts_with("InNetClass") => 3,
                    "IsKeepout" => 0,
                    _ if s.starts_with("IsPad And") => 0,
                    _ => 1,
                },
                i,
            )
        });
        for (k, &i) in v.iter().enumerate() {
            rules[i].priority = k as i64 + 1;
        }
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// A model file beside the board: KiCad's own path with its folders'
/// variables, or the same name in the board's folder of models. `.wrl`
/// paths are looked for as STEP, which KiCad keeps beside them.
fn find_model(path: &str, dir: &Path) -> Option<(String, Vec<u8>)> {
    const LARGEST: u64 = 60_000_000;
    let path = path.replace('\\', "/");
    let mut tail = path.as_str();
    let mut bases = vec![dir.to_path_buf()];
    if let Some(rest) = path.strip_prefix("${") {
        let (var, rest) = rest.split_once('}')?;
        tail = rest.trim_start_matches('/');
        if var != "KIPRJMOD" {
            bases = std::env::var_os(var).map(Into::into).into_iter().collect();
            // KiCad's own library: KISYS3DMOD, KICAD8_3DMODEL_DIR, ...
            if var == "KISYS3DMOD" || (var.starts_with("KICAD") && var.ends_with("3DMODEL_DIR")) {
                bases.extend(installed().iter().cloned());
            }
        }
    }
    let stem = match tail.rfind('.') {
        Some(i) => &tail[..i],
        None => tail,
    };
    for base in bases {
        for ext in ["step", "stp", "STEP", "STP"] {
            let p = base.join(format!("{stem}.{ext}"));
            let Ok(meta) = std::fs::metadata(&p) else {
                continue;
            };
            if !meta.is_file() || meta.len() > LARGEST {
                continue;
            }
            if let Ok(data) = std::fs::read(&p) {
                let name = p.file_name()?.to_string_lossy().into_owned();
                return Some((name, data));
            }
        }
    }
    None
}

/// The model folders of the KiCad versions on this computer, newest first.
fn installed() -> &'static [std::path::PathBuf] {
    static FOUND: std::sync::OnceLock<Vec<std::path::PathBuf>> = std::sync::OnceLock::new();
    FOUND.get_or_init(|| {
        let mut v: Vec<std::path::PathBuf> = Vec::new();
        for root in ["C:/Program Files/KiCad", "C:/Program Files (x86)/KiCad"] {
            let mut all: Vec<(f64, std::path::PathBuf)> = (std::fs::read_dir(root).into_iter())
                .flatten()
                .flatten()
                .filter_map(|e| {
                    let n: f64 = e.file_name().to_string_lossy().parse().ok()?;
                    Some((n, e.path().join("share/kicad/3dmodels")))
                })
                .collect();
            all.sort_by(|a, b| b.0.total_cmp(&a.0));
            v.extend(all.into_iter().map(|a| a.1));
        }
        v.push("/usr/share/kicad/3dmodels".into());
        v.push("/usr/local/share/kicad/3dmodels".into());
        v.push("/Applications/KiCad/KiCad.app/Contents/SharedSupport/3dmodels".into());
        v.retain(|p| p.is_dir());
        v
    })
}

/// The classes the board file itself has (KiCad 5 and before).
impl Project {
    fn old_class(&mut self, n: &Node) {
        let name = n.text(1).unwrap_or_default().into_owned();
        for net in n.all("add_net") {
            if let Some(s) = net.text(1) {
                self.assigned
                    .entry(plain(&s))
                    .or_default()
                    .push(name.clone());
            }
        }
        self.classes.retain(|c| c.name != name);
        self.classes.push(Class {
            clearance: n.value("clearance"),
            track: n.value("trace_width"),
            via: n.value("via_dia"),
            drill: n.value("via_drill"),
            pair_gap: n.value("diff_pair_gap"),
            pair_track: n.value("diff_pair_width"),
            priority: if name == "Default" { i64::MAX } else { 0 },
            name,
        });
        self.classes.sort_by_key(|c| c.priority);
    }
}
