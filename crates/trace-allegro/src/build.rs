//! Turns the raw `.brd` database into a Trace board: layers, nets, tracks,
//! arcs, vias, copper fills, parts with their pads, silkscreen and outline.

use crate::blocks::{class, Block, Data, Db, LayerInfo, LayerName, PadComp, Padstack, StackRecord};
use crate::Result;
use std::collections::HashMap;
use trace_core::geometry::Backdrill;
use trace_core::*;

pub fn read_brd_bytes(data: &[u8]) -> Result<Board> {
    let db = Db::parse(data)?;
    Ok(Builder::new(&db).build())
}

struct Builder<'a> {
    db: &'a Db,
    /// Nanometres per file unit.
    scale: f64,
    copper: usize,
    nets: HashMap<u32, u32>,
    /// Nets with a real copper pour, which the routing check skips.
    poured: std::collections::HashSet<u32>,
    /// Device type of each component instance (0x07), by its key.
    devices: HashMap<u32, String>,
    board: Board,
}

/// Silkscreen subclasses for the classes that carry visible legend.
fn silk_side(l: LayerInfo) -> Option<LayerRef> {
    match (l.class, l.sub) {
        (class::PACKAGE_GEOMETRY, 0xF7)
        | (class::BOARD_GEOMETRY, 0xF1)
        | (class::REF_DES, 0xFB) => Some(LayerRef::TopSilk),
        (class::PACKAGE_GEOMETRY, 0xF6)
        | (class::BOARD_GEOMETRY, 0xF0)
        | (class::REF_DES, 0xFA) => Some(LayerRef::BottomSilk),
        _ => None,
    }
}

fn deg(millideg: u32) -> f64 {
    millideg as f64 / 1000.0
}

impl<'a> Builder<'a> {
    fn new(db: &'a Db) -> Self {
        let base = match db.header.units {
            1 => 25_400.0,     // mils
            2 => 25_400_000.0, // inches
            3 => 1_000_000.0,  // millimetres
            4 => 10_000_000.0, // centimetres
            _ => 1_000.0,      // micrometres
        };
        Builder {
            db,
            scale: base / db.header.divisor as f64,
            copper: 0,
            nets: HashMap::new(),
            poured: Default::default(),
            devices: HashMap::new(),
            board: Board::default(),
        }
    }

    fn len(&self, v: f64) -> Length {
        Length((v * self.scale).round() as i64)
    }

    fn pt(&self, x: f64, y: f64) -> Point {
        Point {
            x: self.len(x),
            y: self.len(y),
        }
    }

    fn net_of_assignment(&self, key: u32) -> Option<u32> {
        match self.db.get(key)?.data {
            Data::NetAssign { net, .. } => self.nets.get(&net).copied(),
            _ => None,
        }
    }

    fn copper_layer(&self, l: LayerInfo) -> Option<u8> {
        (l.class == class::ETCH && (l.sub as usize) < self.copper).then_some(l.sub)
    }

    fn build(mut self) -> Board {
        self.layers();
        self.net_list();
        self.pairs();
        self.routing();
        self.parts();
        self.outline();
        self.board_silk();
        self.keepouts();
        self.mask_openings();
        let g = &self.board.geometry;
        self.board.stats = BoardStats {
            tracks: g.tracks.len(),
            vias: g.vias.len(),
            pads: g.pads.len(),
            polygons: g.polygons.len(),
        };
        connectivity::analyse(&mut self.board);
        for &n in &self.poured {
            if let Some(net) = self.board.nets.get_mut(n as usize) {
                net.has_pour = true;
            }
        }
        self.board
    }

    /// Copper layer names come from the ETCH class's layer list.
    fn layers(&mut self) {
        let key = self.db.header.layer_lists[class::ETCH as usize];
        let Some(Data::LayerList(list)) = self.db.get(key).map(|b| &b.data) else {
            return;
        };
        self.copper = list.len();
        let names: Vec<String> = list
            .iter()
            .enumerate()
            .map(|(i, (name, _))| {
                let name = match name {
                    LayerName::Text(s) => s.clone(),
                    LayerName::Id(id) => self.db.string(*id).to_string(),
                };
                if name.is_empty() {
                    format!("ETCH {}", i + 1)
                } else {
                    name
                }
            })
            .collect();
        // The cross-section, where the file has one: every layer from the
        // top surface down, with thickness, Er and loss tangent.
        let mut recs: Vec<StackRecord> = self
            .db
            .blocks
            .iter()
            .filter_map(|b| match &b.data {
                Data::Stack(r) => Some(r.clone()),
                _ => None,
            })
            .collect();
        recs.sort_by_key(|r| r.position);
        recs.dedup_by_key(|r| r.position);
        if recs.iter().filter(|r| r.copper.is_some()).count() != names.len() {
            if let Some(r) = self.cross_section(&names) {
                recs = r;
            }
        }
        let coppers: Vec<u8> = recs.iter().filter_map(|r| r.copper).collect();
        let whole = coppers.len() == names.len()
            && coppers.iter().enumerate().all(|(i, &c)| c as usize == i);
        if whole {
            for r in &recs {
                if r.kind == "SURFACE" {
                    continue;
                }
                let t = allegro_length(&r.thickness).unwrap_or(Length(0));
                let num = |v: &str| {
                    v.split_whitespace()
                        .next()
                        .and_then(|x| x.parse::<f64>().ok())
                };
                let material = (!r.material.is_empty()).then(|| r.material.clone());
                match r.copper {
                    Some(c) => self.board.stackup.layers.push(StackLayer {
                        name: names[c as usize].clone(),
                        altium_id: None,
                        kind: LayerKind::Copper,
                        thickness: t,
                        dielectric_constant: None,
                        loss_tangent: None,
                        roughness_um: None,
                        material,
                        spec_ghz: None,
                        etch_factor: None,
                    }),
                    None => self.board.stackup.layers.push(StackLayer {
                        name: format!(
                            "{} {}",
                            material.as_deref().unwrap_or("Dielectric"),
                            r.position
                        ),
                        altium_id: None,
                        kind: if r.material.to_ascii_uppercase().contains("SOLDERMASK") {
                            LayerKind::SolderMask
                        } else {
                            LayerKind::Dielectric
                        },
                        thickness: t,
                        dielectric_constant: num(&r.er).filter(|e| *e >= 1.0),
                        loss_tangent: num(&r.loss_tangent).filter(|d| *d > 0.0 && *d < 1.0),
                        roughness_um: None,
                        material,
                        spec_ghz: r.at_10ghz.then_some(10.0),
                        etch_factor: None,
                    }),
                }
            }
            return;
        }
        for name in names {
            self.board.stackup.layers.push(StackLayer {
                name,
                altium_id: None,
                kind: LayerKind::Copper,
                thickness: Length(0),
                dielectric_constant: None,
                loss_tangent: None,
                roughness_um: None,
                material: None,
                spec_ghz: None,
                etch_factor: None,
            });
        }
    }

    /// The cross-section where the file has no records of it: as most of the
    /// constraints' topologies have it, else as the chart beside the board.
    fn cross_section(&self, names: &[String]) -> Option<Vec<StackRecord>> {
        let mut found: Vec<(usize, Vec<StackRecord>)> = Vec::new();
        for b in &self.db.blocks {
            let Data::Topology(t) = &b.data else { continue };
            let Some(r) = crate::stack::from_topology(t, names) else {
                continue;
            };
            match found.iter_mut().find(|f| f.1 == r) {
                Some(f) => f.0 += 1,
                None => found.push((1, r)),
            }
        }
        if let Some((_, r)) = found.into_iter().max_by_key(|f| f.0) {
            return Some(r);
        }
        let texts: Vec<((i32, i32), &str)> = (self.db.blocks.iter())
            .filter_map(|b| match &b.data {
                Data::Str(t, at) => Some((*at, t.as_str())),
                _ => None,
            })
            .collect();
        crate::stack::from_chart(&texts, names.len())
    }

    /// The differential pairs: of each, the nets on both sides of its series
    /// parts.
    fn pairs(&mut self) {
        let db = self.db;
        let mut groups: Vec<(u32, Vec<u32>)> = Vec::new();
        for b in db.walk(db.header.ll_nets.head, db.header.ll_nets.tail) {
            let Data::Net { group: mut at, .. } = b.data else {
                continue;
            };
            let mut pair = None;
            for _ in 0..6 {
                match db.get(at).map(|g| (&g.data, g.next)) {
                    Some((Data::Member { group }, _)) => at = *group,
                    Some((Data::Group { sub: 0x0103, .. }, _)) => {
                        pair = Some(at);
                        break;
                    }
                    Some((Data::Group { sub: 0x0005, .. }, next)) => at = next,
                    _ => break,
                }
            }
            let (Some(pair), Some(&net)) = (pair, self.nets.get(&b.key)) else {
                continue;
            };
            match groups.iter_mut().find(|g| g.0 == pair) {
                Some(g) => g.1.push(net),
                None => groups.push((pair, vec![net])),
            }
        }
        for (key, nets) in groups {
            let Some(Data::Group { name, .. }) = db.get(key).map(|g| &g.data) else {
                continue;
            };
            let name = db.string(*name).trim_matches('\\');
            let name = name.rsplit('\\').next().unwrap_or(name);
            let names = nets
                .iter()
                .map(|&i| self.board.nets[i as usize].name.clone());
            for (i, (positive, negative)) in partners(names.collect()).into_iter().enumerate() {
                self.board.diff_pairs.push(DiffPair {
                    name: if i == 0 {
                        name.to_string()
                    } else {
                        format!("{name} ({})", i + 1)
                    },
                    positive,
                    negative,
                });
            }
        }
    }

    fn net_list(&mut self) {
        let ll = self.db.header.ll_nets;
        for b in self.db.walk(ll.head, ll.tail) {
            if let Data::Net { name, .. } = b.data {
                let n = self.board.nets.len();
                let name = self.db.string(name);
                self.nets.insert(b.key, n as u32);
                self.board.nets.push(Net {
                    name: if name.is_empty() {
                        format!("Net_{}", n + 1)
                    } else {
                        name.to_string()
                    },
                    ..Default::default()
                });
            }
        }
    }

    /// Tracks, vias and copper fills hang off each net's assignments.
    fn routing(&mut self) {
        let ll = self.db.header.ll_nets;
        let nets: Vec<&Block> = self.db.walk(ll.head, ll.tail);
        for net in nets {
            let Data::Net { assignment, .. } = net.data else {
                continue;
            };
            let id = self.nets.get(&net.key).copied();
            for a in self.db.walk(assignment, net.key) {
                let Data::NetAssign { conn, .. } = a.data else {
                    continue;
                };
                for item in self.db.walk(conn, a.key) {
                    match &item.data {
                        Data::Track { layer, first_seg } => {
                            if let Some(l) = self.copper_layer(*layer) {
                                self.track(*first_seg, item.key, LayerRef::Copper(l), id);
                            }
                        }
                        Data::Via { x, y, padstack, .. } => self.via(*x, *y, *padstack, id),
                        Data::Shape {
                            layer,
                            first_seg,
                            first_keepout,
                            flags,
                        } => {
                            if let Some(l) = self.copper_layer(*layer) {
                                // Bit 12 marks copper Allegro generated itself
                                // (teardrops, fillets) rather than a real pour.
                                let pour = flags & 0x1000 == 0;
                                self.fill(*first_seg, *first_keepout, LayerRef::Copper(l), id);
                                if pour {
                                    if let Some(n) = id {
                                        self.poured.insert(n);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// Adds the segments and arcs of one track or graphic.
    fn track(&mut self, first: u32, owner: u32, layer: LayerRef, net: Option<u32>) {
        for b in self.db.walk(first, owner) {
            match &b.data {
                Data::Seg { width, start, end } => self.board.geometry.tracks.push(Track {
                    component: None,
                    layer: layer.clone(),
                    net,
                    start: self.pt(start.0 as f64, start.1 as f64),
                    end: self.pt(end.0 as f64, end.1 as f64),
                    width: self.len(*width as f64),
                    text: false,
                }),
                Data::Arc { .. } => {
                    if let Some(a) = self.arc(b, layer.clone(), net) {
                        self.board.geometry.arcs.push(a);
                    }
                }
                _ => break,
            }
        }
    }

    fn arc(&self, b: &Block, layer: LayerRef, net: Option<u32>) -> Option<Arc> {
        let Data::Arc {
            cw,
            width,
            start,
            end,
            center,
            radius,
            ..
        } = b.data
        else {
            return None;
        };
        if !radius.is_finite() || !center.0.is_finite() || !center.1.is_finite() {
            return None;
        }
        let ang = |p: (i32, i32)| {
            (p.1 as f64 - center.1)
                .atan2(p.0 as f64 - center.0)
                .to_degrees()
        };
        let (a, e) = (ang(start), ang(end));
        // Trace arcs run counter-clockwise from start_deg to end_deg.
        let (start_deg, end_deg) = if start == end {
            (0.0, 360.0)
        } else if cw {
            (e, a)
        } else {
            (a, e)
        };
        Some(Arc {
            component: None,
            layer,
            net,
            center: self.pt(center.0, center.1),
            radius: self.len(radius),
            start_deg,
            end_deg,
            width: self.len(width as f64),
        })
    }

    /// A closed outline from a chain of segments and arcs, in file units.
    fn chain(&self, first: u32) -> Vec<(f64, f64)> {
        let mut pts: Vec<(f64, f64)> = Vec::new();
        let mut key = first;
        let mut steps = 0;
        while let Some(b) = self.db.get(key) {
            steps += 1;
            if steps > 200_000 {
                break;
            }
            match b.data {
                Data::Seg { start, end, .. } => {
                    let s = (start.0 as f64, start.1 as f64);
                    if pts.last() != Some(&s) {
                        pts.push(s);
                    }
                    pts.push((end.0 as f64, end.1 as f64));
                }
                Data::Arc {
                    cw,
                    start,
                    end,
                    center,
                    radius,
                    ..
                } if radius.is_finite() => {
                    let a0 = (start.1 as f64 - center.1).atan2(start.0 as f64 - center.0);
                    let a1 = (end.1 as f64 - center.1).atan2(end.0 as f64 - center.0);
                    let tau = std::f64::consts::TAU;
                    let mut sweep = if cw { a0 - a1 } else { a1 - a0 };
                    sweep = sweep.rem_euclid(tau);
                    if start == end {
                        sweep = tau;
                    }
                    let n = ((sweep.to_degrees() / 10.0).ceil() as usize).max(2);
                    let s = (start.0 as f64, start.1 as f64);
                    if pts.last() != Some(&s) {
                        pts.push(s);
                    }
                    for i in 1..=n {
                        let t = sweep * i as f64 / n as f64;
                        let a = if cw { a0 - t } else { a0 + t };
                        pts.push((center.0 + radius * a.cos(), center.1 + radius * a.sin()));
                    }
                }
                _ => break,
            }
            key = b.next;
        }
        if pts.len() > 1 && pts.first() == pts.last() {
            pts.pop();
        }
        pts
    }

    fn points(&self, raw: &[(f64, f64)]) -> Vec<Point> {
        raw.iter().map(|&(x, y)| self.pt(x, y)).collect()
    }

    fn fill(&mut self, first_seg: u32, first_keepout: u32, layer: LayerRef, net: Option<u32>) {
        let outline = self.chain(first_seg);
        if outline.len() < 3 {
            return;
        }
        let mut holes = Vec::new();
        let mut key = first_keepout;
        let mut seen = std::collections::HashSet::new();
        while let Some(b) = self.db.get(key) {
            let Data::Keepout { first_seg } = b.data else {
                break;
            };
            if !seen.insert(key) {
                break;
            }
            let h = self.chain(first_seg);
            if h.len() >= 3 {
                holes.push(self.points(&h));
            }
            key = b.next;
        }
        self.board.geometry.polygons.push(Polygon {
            teardrop: false,
            layer,
            net,
            outline: self.points(&outline),
            holes,
            pour: None,
            component: None,
        });
    }

    /// Copper span and pad size of a padstack.
    fn via(&mut self, x: i32, y: i32, padstack: u32, net: Option<u32>) {
        let (mut at, mut cut) = (padstack, (0, 0));
        if let Some(Data::Drilled {
            padstack,
            top,
            bottom,
        }) = self.db.get(at).map(|b| &b.data)
        {
            (at, cut) = (*padstack, (*top, *bottom));
        }
        let Some(Data::Padstack(ps)) = self.db.get(at).map(|b| &b.data) else {
            return;
        };
        let top = self.copper.saturating_sub(1);
        // (The file has no size for the drill: the usual 8 mil over the hole.)
        let wide = Length(self.len(ps.drill as f64).0 + Length::from_mil(8.0).0);
        let [back_top, back_bottom] = drills(cut, top as u8, wide);
        let fab = Fab {
            back_top,
            back_bottom,
            ..Default::default()
        };
        let count = ps.layer_count as usize;
        let (from, to) = if count > 1 && count < self.copper {
            let from = (ps.start_layer as usize).min(top);
            (from, (from + count - 1).min(top))
        } else {
            (0, top)
        };
        let diameter = (0..count)
            .find_map(|i| ps.pad(i))
            .map(|c| c.w.abs() as f64)
            .unwrap_or(ps.drill as f64 * 2.0);
        // The pad on each layer of the span, where it differs: inner
        // layers often have a smaller pad or none (only the barrel).
        let mut rings = Vec::new();
        if count > 1 {
            for l in from..=to {
                let d = ps
                    .pad(l - from)
                    .map(|c| c.w.abs().max(c.h.abs()) as f64)
                    .filter(|&d| d > 0.0)
                    .unwrap_or(ps.drill as f64);
                rings.push((l as u8, self.len(d)));
            }
            if rings.iter().all(|r| r.1 == self.len(diameter)) {
                rings.clear();
            }
        }
        self.board.geometry.vias.push(Via {
            net,
            from_layer: from as u8,
            to_layer: to as u8,
            at: self.pt(x as f64, y as f64),
            diameter: self.len(diameter),
            hole: self.len(ps.drill as f64),
            rings,
            fab,
        });
    }

    fn parts(&mut self) {
        for b in &self.db.blocks {
            let Data::Comp { device, first_inst } = b.data else {
                continue;
            };
            let name = self.db.string(device).trim().to_string();
            if name.is_empty() {
                continue;
            }
            let mut key = first_inst;
            for _ in 0..100_000 {
                match self.db.get(key) {
                    Some(i) if matches!(i.data, Data::CompInst { .. }) => {
                        self.devices.insert(i.key, name.clone());
                        key = i.next;
                    }
                    _ => break,
                }
            }
        }
        let ll = self.db.header.ll_fp_defs;
        for def in self.db.walk(ll.head, ll.tail) {
            let Data::FpDef { name, first_inst } = def.data else {
                continue;
            };
            let footprint = self.db.string(name).to_string();
            for inst in self.db.walk(first_inst, def.key) {
                if let Data::FpInst { .. } = inst.data {
                    self.part(inst, &footprint);
                }
            }
        }
    }

    fn part(&mut self, inst: &Block, footprint: &str) {
        let Data::FpInst {
            bottom,
            rotation,
            x,
            y,
            inst_ref,
            graphics,
            first_pad,
            texts,
        } = inst.data
        else {
            return;
        };
        // The part's value and device type, from its texts, else the
        // device type of its component.
        let mut params = std::collections::BTreeMap::new();
        if let Some(d) = self.devices.get(&inst_ref) {
            params.insert("Device Type".to_string(), d.clone());
        }
        for t in self.db.walk(texts, inst.key) {
            let Data::Text { layer, string } = t.data else {
                continue;
            };
            let name = match layer.class {
                class::COMPONENT_VALUE => "Value",
                class::DEVICE_TYPE => "Device Type",
                _ => continue,
            };
            if let Some(Data::Str(v, _)) = self.db.get(string).map(|b| &b.data) {
                if !v.trim().is_empty() {
                    params.insert(name.to_string(), v.trim().to_string());
                }
            }
        }
        let designator = match self.db.get(inst_ref).map(|b| &b.data) {
            Some(Data::CompInst { refdes }) => self.db.string(*refdes).to_string(),
            _ => String::new(),
        };
        let index = self.board.components.len() as u32;
        let rot = deg(rotation);
        self.board.components.push(Component {
            designator,
            footprint: footprint.to_string(),
            library_ref: None,
            x: self.len(x as f64),
            y: self.len(y as f64),
            // Allegro mirrors bottom parts left to right; Trace, like
            // Altium and KiCad, top to bottom: the same with a half turn.
            rotation_deg: if bottom {
                (rot + 180.0).rem_euclid(360.0)
            } else {
                rot
            },
            side: if bottom { Side::Bottom } else { Side::Top },
            sheet: None,
            params,
            locked: false,
        });

        let (s, c) = rot.to_radians().sin_cos();
        // Pad positions are in the part's own frame: mirror for the bottom,
        // then rotate and move to the placement.
        let place = |lx: f64, ly: f64| {
            let lx = if bottom { -lx } else { lx };
            (x as f64 + lx * c - ly * s, y as f64 + lx * s + ly * c)
        };
        let pads = self.db.walk_with(first_pad, inst.key, |b| match b.data {
            Data::PlacedPad { next_in_fp, .. } => next_in_fp,
            _ => 0,
        });
        for pp in pads {
            let Data::PlacedPad { net, pad, bbox, .. } = pp.data else {
                continue;
            };
            let Some(Data::Pad {
                name,
                x: px,
                y: py,
                padstack,
                rotation: prot,
            }) = self.db.get(pad).map(|b| &b.data)
            else {
                continue;
            };
            let Some(Data::Padstack(ps)) = self.db.get(*padstack).map(|b| &b.data) else {
                continue;
            };
            let net = self.net_of_assignment(net);
            let pad_rot = if bottom {
                rot - deg(*prot)
            } else {
                rot + deg(*prot)
            };
            let pad = self.pad(ps, place(*px as f64, *py as f64), pad_rot, bottom, bbox);
            if let Some(mut p) = pad {
                p.net = net;
                p.component = Some(index);
                p.name = self.db.string(*name).to_string();
                self.board.geometry.pads.push(p);
            }
        }

        // Part graphics are stored in board coordinates already.
        for g in self.db.walk(graphics, inst.key) {
            if let Data::Graphic { layer, first_seg } = g.data {
                if let Some(side) = silk_side(layer) {
                    self.track(first_seg, g.key, side, None);
                }
            }
        }
    }

    fn pad(
        &self,
        ps: &Padstack,
        at: (f64, f64),
        rotation_deg: f64,
        bottom: bool,
        bbox: [i32; 4],
    ) -> Option<Pad> {
        let count = ps.layer_count as usize;
        let through = count > 1 && ps.drill > 0;
        let comp: Option<&PadComp> = (0..count.max(1)).find_map(|i| ps.pad(i));
        let layer = if through || count == 0 {
            LayerRef::AllCopper
        } else {
            let start = ps.start_layer as usize;
            let top = self.copper.saturating_sub(1);
            let l = if bottom {
                top.saturating_sub(start)
            } else {
                start.min(top)
            };
            LayerRef::Copper(l as u8)
        };
        let (mut w, mut h, shape, off) = match comp {
            Some(c) => {
                let shape = match c.kind {
                    0x02 | 0x0B | 0x0C => PadShape::Round,
                    0x03 => PadShape::Octagon,
                    _ => PadShape::Rect,
                };
                let h = if c.kind == 0x05 { c.w } else { c.h };
                (
                    c.w.abs() as f64,
                    h.abs() as f64,
                    shape,
                    (c.off_x as f64, c.off_y as f64),
                )
            }
            None if through => (
                ps.drill as f64,
                ps.drill as f64,
                PadShape::Round,
                (0.0, 0.0),
            ),
            None => return None,
        };
        if w <= 0.0 || h <= 0.0 {
            // Custom shapes: fall back to the placed pad's extent.
            w = (bbox[2] - bbox[0]).abs() as f64;
            h = (bbox[3] - bbox[1]).abs() as f64;
        }
        let (s, c) = rotation_deg.to_radians().sin_cos();
        let ox = if bottom { -off.0 } else { off.0 };
        let center = (at.0 + ox * c - off.1 * s, at.1 + ox * s + off.1 * c);
        // A pad-local point on the board.
        let place = |(lx, ly): (f64, f64)| {
            let lx = if bottom { -lx } else { lx };
            (at.0 + lx * c - ly * s, at.1 + lx * s + ly * c)
        };
        // Shape symbol pads: their own outline, its size the outline's.
        let custom = |k: &PadComp| -> Option<(Vec<Point>, f64, f64)> {
            let local = self.custom_outline(k)?;
            let (mut lo, mut hi) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
            for &(x, y) in &local {
                lo = (lo.0.min(x), lo.1.min(y));
                hi = (hi.0.max(x), hi.1.max(y));
            }
            let pts: Vec<(f64, f64)> = local.into_iter().map(place).collect();
            Some((self.points(&pts), hi.0 - lo.0, hi.1 - lo.1))
        };
        let mut outline = Vec::new();
        if let Some((o, cw, ch)) = comp.and_then(custom) {
            outline = o;
            w = cw;
            h = ch;
        }
        // A through-hole pad's copper layer by layer, where it differs
        // from the first: inner layers often have a smaller pad or none,
        // and a plane of another net clears it by the layer's own pad.
        let mut stack = Vec::new();
        if through {
            let top = self.copper.saturating_sub(1);
            let mut differs = false;
            for i in 0..count.min(self.copper) {
                // A part on the bottom has its padstack's first layer there.
                let l = if bottom { top - i } else { i };
                match ps.pad(i) {
                    Some(k) if custom(k).is_some() => {
                        let (o, kw, kh) = custom(k).unwrap_or_default();
                        differs |= o != outline;
                        stack.push(Land {
                            layer: l as u8,
                            shape: PadShape::Rect,
                            size_x: self.len(kw),
                            size_y: self.len(kh),
                            rotation_deg,
                            outline: o,
                        });
                    }
                    Some(k) if k.w != 0 => {
                        let (kw, kh) = (
                            k.w.abs() as f64,
                            if k.kind == 0x05 { k.w } else { k.h }.abs() as f64,
                        );
                        let kshape = match k.kind {
                            0x02 | 0x0B | 0x0C => PadShape::Round,
                            0x03 => PadShape::Octagon,
                            _ => PadShape::Rect,
                        };
                        differs |= kw != w || kh != h || kshape != shape;
                        stack.push(Land {
                            layer: l as u8,
                            shape: kshape,
                            size_x: self.len(kw),
                            size_y: self.len(if kh > 0.0 { kh } else { kw }),
                            rotation_deg,
                            outline: Vec::new(),
                        });
                    }
                    // A custom shape: as the first layer's extent.
                    Some(_) => stack.push(Land {
                        layer: l as u8,
                        shape,
                        size_x: self.len(w),
                        size_y: self.len(h),
                        rotation_deg,
                        outline: Vec::new(),
                    }),
                    None => differs = true,
                }
            }
            if !differs {
                stack.clear();
            }
        }
        Some(Pad {
            layer,
            net: None,
            component: None,
            name: String::new(),
            at: self.pt(center.0, center.1),
            size_x: self.len(w),
            size_y: self.len(h),
            hole: if through {
                self.len(ps.drill as f64)
            } else {
                Length(0)
            },
            shape,
            rotation_deg,
            outline,
            stack,
            fab: Default::default(),
        })
    }

    /// The outline of a shape symbol pad, in file units about the pad's
    /// origin (its offset already in it).
    fn custom_outline(&self, k: &PadComp) -> Option<Vec<(f64, f64)>> {
        if k.kind != 0x16 || k.shape == 0 {
            return None;
        }
        let Some(Data::Shape { first_seg, .. }) = self.db.get(k.shape).map(|b| &b.data) else {
            return None;
        };
        let mut pts = self.chain(*first_seg);
        if pts.len() < 3 {
            return None;
        }
        for p in &mut pts {
            p.0 += k.off_x as f64;
            p.1 += k.off_y as f64;
        }
        Some(pts)
    }

    /// The board outline: the largest closed shape on an outline layer.
    fn outline(&mut self) {
        let h = &self.db.header;
        let is_outline = |l: LayerInfo| {
            matches!(
                (l.class, l.sub),
                (class::BOARD_GEOMETRY, 0xEA) | (class::BOARD_GEOMETRY, 0xFD)
            )
        };
        let mut best: Vec<(f64, f64)> = Vec::new();
        let area = |p: &[(f64, f64)]| {
            let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for &(x, y) in p {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
            (x1 - x0) * (y1 - y0)
        };
        for ll in [h.ll_rects_shapes, h.ll_shapes, h.ll_graphics] {
            for b in self.db.walk(ll.head, ll.tail) {
                let pts = match b.data {
                    Data::Shape {
                        layer, first_seg, ..
                    }
                    | Data::Graphic { layer, first_seg } => {
                        if !is_outline(layer) {
                            continue;
                        }
                        self.chain(first_seg)
                    }
                    Data::Rect { layer, coords, .. } => {
                        if !is_outline(layer) {
                            continue;
                        }
                        let [x0, y0, x1, y1] = coords.map(|v| v as f64);
                        vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
                    }
                    _ => continue,
                };
                if pts.len() >= 3 && (best.is_empty() || area(&pts) > area(&best)) {
                    best = pts;
                }
            }
        }
        self.board.geometry.outline = self.points(&best);
    }

    /// Route keepouts (class ROUTE KEEPOUT) as Trace's: on the copper layer
    /// their subclass names, or on every one (ALL, or drawn on each).
    fn keepouts(&mut self) {
        const ROUTE_KEEPOUT: u8 = 0x0F;
        let ll = self.db.header.ll_shapes;
        type Ring = Vec<(f64, f64)>;
        type Corners = Vec<(i64, i64)>;
        let mut seen: HashMap<Corners, (Ring, Vec<u8>)> = HashMap::new();
        for b in self.db.walk(ll.head, ll.tail) {
            let Data::Shape {
                layer, first_seg, ..
            } = b.data
            else {
                continue;
            };
            if layer.class != ROUTE_KEEPOUT {
                continue;
            }
            let pts = self.chain(first_seg);
            if pts.len() < 3 {
                continue;
            }
            let key: Vec<(i64, i64)> = pts
                .iter()
                .map(|&(x, y)| (x.round() as i64, y.round() as i64))
                .collect();
            let on = &mut seen.entry(key).or_insert((pts, Vec::new())).1;
            if !on.contains(&layer.sub) {
                on.push(layer.sub);
            }
        }
        let mut rings: Vec<(Ring, Vec<u8>)> = seen.into_values().collect();
        rings.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        for (pts, mut on) in rings {
            on.sort_unstable();
            let every = on.len() >= self.copper || on.iter().any(|&l| l as usize >= self.copper);
            let layers: Vec<LayerRef> = if every {
                vec![LayerRef::Keepout]
            } else {
                on.into_iter().map(LayerRef::KeepoutOn).collect()
            };
            for layer in layers {
                self.board.geometry.polygons.push(Polygon {
                    teardrop: false,
                    layer,
                    net: None,
                    outline: self.points(&pts),
                    holes: Vec::new(),
                    pour: None,
                    component: None,
                });
            }
        }
    }

    /// The name of user subclass `sub` of `class`, if it has one.
    fn sub_name(&self, class: u8, sub: u8) -> Option<String> {
        let id = *self.db.header.layer_lists.get(class as usize)?;
        let Some(Data::LayerList(list)) = self.db.get(id).map(|b| &b.data) else {
            return None;
        };
        Some(match &list.get(sub as usize)?.0 {
            LayerName::Text(s) => s.clone(),
            LayerName::Id(id) => self.db.string(*id).to_string(),
        })
    }

    /// Board-level mask and paste openings: shapes on a BOARD_GEOMETRY or
    /// PACKAGE_GEOMETRY subclass named *SOLDERMASK_TOP, *GOLDMASK_TOP or
    /// *PASTEMASK_TOP (and _BOTTOM). A paste opening is a mask opening
    /// too (paste only goes on bare copper).
    fn mask_openings(&mut self) {
        // (mask, paste) for each subclass, looked up once.
        let mut kinds: HashMap<(u8, u8), Option<(bool, bool)>> = HashMap::new();
        let mut found: Vec<(u8, Vec<(f64, f64)>)> = Vec::new();
        let h = &self.db.header;
        for ll in [h.ll_shapes, h.ll_rects_shapes] {
            for b in self.db.walk(ll.head, ll.tail) {
                let (layer, pts) = match b.data {
                    Data::Shape {
                        layer, first_seg, ..
                    } => (layer, Err(first_seg)),
                    Data::Rect { layer, coords, .. } => {
                        let [x0, y0, x1, y1] = coords.map(|v| v as f64);
                        (layer, Ok(vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]))
                    }
                    _ => continue,
                };
                if layer.class != class::BOARD_GEOMETRY && layer.class != class::PACKAGE_GEOMETRY {
                    continue;
                }
                // Allegro's own subclasses (codes as KiCad's importer reads
                // them): BOARD_GEOMETRY SOLDERMASK_BOTTOM/TOP 0xED/0xEE;
                // PACKAGE_GEOMETRY PASTEMASK 0xEC/0xED, SOLDERMASK 0xF3/0xF4.
                let fixed = match (layer.class, layer.sub) {
                    (class::BOARD_GEOMETRY, 0xEE) => Some(Some((true, false))),
                    (class::BOARD_GEOMETRY, 0xED) => Some(Some((false, false))),
                    (class::PACKAGE_GEOMETRY, 0xF4) => Some(Some((true, false))),
                    (class::PACKAGE_GEOMETRY, 0xF3) => Some(Some((false, false))),
                    (class::PACKAGE_GEOMETRY, 0xED) => Some(Some((true, true))),
                    (class::PACKAGE_GEOMETRY, 0xEC) => Some(Some((false, true))),
                    (_, s) if s >= 0xE0 => Some(None),
                    _ => None,
                };
                let kind = *kinds.entry((layer.class, layer.sub)).or_insert_with(|| {
                    if let Some(k) = fixed {
                        return k;
                    }
                    let n = self.sub_name(layer.class, layer.sub)?.to_ascii_uppercase();
                    let top = n.ends_with("MASK_TOP");
                    if !top && !n.ends_with("MASK_BOTTOM") {
                        return None;
                    }
                    let mask = ["SOLDERMASK_", "GOLDMASK_", "PASTEMASK_"]
                        .iter()
                        .any(|k| n.contains(k));
                    mask.then_some((top, n.contains("PASTEMASK_")))
                });
                let Some((top, paste)) = kind else {
                    continue;
                };
                let pts = match pts {
                    Ok(p) => p,
                    Err(first) => self.chain(first),
                };

                if pts.len() < 3 {
                    continue;
                }
                found.push((if top { 37 } else { 38 }, pts.clone()));
                if paste {
                    found.push((if top { 35 } else { 36 }, pts));
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        for (id, pts) in found {
            let key: Vec<(i64, i64)> = pts
                .iter()
                .map(|&(x, y)| (x.round() as i64, y.round() as i64))
                .collect();
            if !seen.insert((id, key)) {
                continue;
            }
            self.board.geometry.polygons.push(Polygon {
                teardrop: false,
                layer: LayerRef::Other(id),
                net: None,
                outline: self.points(&pts),
                holes: Vec::new(),
                pour: None,
                component: None,
            });
        }
    }

    /// Board-level silkscreen drawn outside parts.
    fn board_silk(&mut self) {
        let ll = self.db.header.ll_graphics;
        let items: Vec<(LayerRef, u32, u32)> = self
            .db
            .walk(ll.head, ll.tail)
            .into_iter()
            .filter_map(|b| match b.data {
                Data::Graphic { layer, first_seg } => {
                    silk_side(layer).map(|s| (s, first_seg, b.key))
                }
                _ => None,
            })
            .collect();
        for (side, first, key) in items {
            self.track(first, key, side, None);
        }
    }
}

/// The nets of one pair two by two, the positive first: those whose names
/// differ only in P and N (T and C, + and -), and the two that are left.
fn partners(mut nets: Vec<String>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < nets.len() {
        let of = (0..nets.len()).find(|&j| polar(&nets[i], &nets[j]));
        if let Some(j) = of {
            out.push((nets[i].clone(), nets[j].clone()));
            nets.remove(i.max(j));
            nets.remove(i.min(j));
            i = 0;
        } else {
            i += 1;
        }
    }
    if let [a, b] = nets.as_slice() {
        out.push((a.clone(), b.clone()));
    }
    out
}

/// Whether `n` is the negative of `p` by its name.
fn polar(p: &str, n: &str) -> bool {
    let (p, n) = (p.to_ascii_uppercase(), n.to_ascii_uppercase());
    let mut differ = p.chars().zip(n.chars()).filter(|(a, b)| a != b);
    p.chars().count() == n.chars().count()
        && matches!(
            (differ.next(), differ.next()),
            (Some(('P', 'N' | 'M') | ('T', 'C') | ('+', '-')), None)
        )
}

/// A length as Allegro writes it in the cross-section: a number and a
/// unit (MIL, MM, UM, IN, OZ of copper), or a bare number in metres.
fn allegro_length(v: &str) -> Option<Length> {
    let v = v.trim();
    let split = v
        .find(|c: char| c.is_ascii_alphabetic() && c != 'e' && c != 'E')
        .unwrap_or(v.len());
    let x: f64 = v[..split].trim().parse().ok()?;
    let unit = v[split..].trim().to_ascii_uppercase();
    let mil = match unit.as_str() {
        "" => {
            if x < 0.01 {
                x / 25.4e-6
            } else {
                x
            }
        }
        "MIL" | "MILS" => x,
        "MM" => x / 0.0254,
        "UM" | "MICRON" | "MICRONS" => x / 25.4,
        "IN" | "INCH" | "INCHES" => x * 1000.0,
        "OZ" => x * 1.37,
        _ => return None,
    };
    (mil.is_finite() && mil >= 0.0).then(|| Length::from_mil(mil))
}

/// The back-drills that take `cut` copper layers off a via from the top and
/// from the bottom (the last layer is `last`).
fn drills(cut: (u8, u8), last: u8, diameter: Length) -> [Option<Backdrill>; 2] {
    let one = |n: u8, keep: u8| (n > 0).then_some(Backdrill { keep, diameter });
    [
        one(cut.0, cut.0.min(last)),
        one(cut.1, last.saturating_sub(cut.1)),
    ]
}

#[cfg(test)]
mod length_tests {
    use super::allegro_length;

    #[test]
    fn a_back_drill_leaves_the_layer_after_the_last_it_cuts() {
        let d = trace_core::Length::from_mil(18.0);
        // (Of 22 layers the lowest 11 cut: layer 11 is left. Of 26 the top 2.)
        let of = |c, last| super::drills(c, last, d).map(|b| b.map(|b| b.keep));
        assert_eq!(of((0, 11), 21), [None, Some(10)]);
        assert_eq!(of((2, 0), 25), [Some(2), None]);
    }

    #[test]
    fn the_nets_of_a_pair_go_two_by_two() {
        let v = |n: &[&str]| super::partners(n.iter().map(|s| s.to_string()).collect());
        let two = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            v(&["TX1N_C", "TX1_N", "TX1P_C", "TX1_P"]),
            [two("TX1P_C", "TX1N_C"), two("TX1_P", "TX1_N")]
        );
        assert_eq!(v(&["A", "B"]), [two("A", "B")]);
        assert!(v(&["A"]).is_empty());
    }

    #[test]
    fn cross_section_lengths() {
        let mil = |s: &str| allegro_length(s).map(|l| (l.mil() * 1000.0).round() / 1000.0);
        assert_eq!(mil("1.2 MIL"), Some(1.2));
        assert_eq!(mil("3.048e-005"), Some(1.2));
        assert_eq!(mil("0.0002032"), Some(8.0));
        assert_eq!(mil("0.1 MM"), Some(3.937));
        assert_eq!(mil("1 OZ"), Some(1.37));
        assert_eq!(mil("0 MIL"), Some(0.0));
        assert_eq!(mil("abc"), None);
    }
}
