//! A loaded board turned into drawable primitives (in mil, y up), with an
//! index per net and a grid for picking.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use trace_core::{Board, LayerRef, PadShape};

/// Where a primitive is drawn. Copper layers are 0 (top) to n-1 (bottom).
static STAMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Slot {
    Copper(u8),
    TopSilk,
    BottomSilk,
    Vias,
    /// Switch for copper pours and planes; they are drawn with their layer.
    Pours,
    /// Every mechanical layer: dimensions, assembly and fabrication notes.
    Mechanical,
    /// The Keep-Out layer: keepout regions and lines (no copper inside).
    Keepout,
    /// Solder mask openings drawn as shapes (Altium's Top/Bottom Solder).
    TopMask,
    BottomMask,
    Other,
}

/// A copper pour triangulated for drawing and picking.
pub struct Fill {
    /// The polygon it is, in `Geometry::polygons`.
    pub poly: usize,
    pub slot: Slot,
    pub net: Option<u32>,
    pub bbox: [f32; 4],
    /// Range in `Scene::fill_verts`.
    pub verts: std::ops::Range<usize>,
    /// Range in `Scene::fill_tris`; indices are relative to `verts.start`.
    pub tris: std::ops::Range<usize>,
}

#[derive(Clone, Copy, Debug)]
pub enum Geom {
    /// Segment with full width.
    Seg {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        w: f32,
    },
    Circle {
        x: f32,
        y: f32,
        r: f32,
    },
    /// Rectangle centred on (x, y), rotated by `rot` degrees.
    Rect {
        x: f32,
        y: f32,
        sx: f32,
        sy: f32,
        rot: f32,
    },
}

impl Geom {
    pub fn bbox(&self) -> [f32; 4] {
        match *self {
            Geom::Seg { x1, y1, x2, y2, w } => [
                x1.min(x2) - w / 2.0,
                y1.min(y2) - w / 2.0,
                x1.max(x2) + w / 2.0,
                y1.max(y2) + w / 2.0,
            ],
            Geom::Circle { x, y, r } => [x - r, y - r, x + r, y + r],
            Geom::Rect { x, y, sx, sy, .. } => {
                let r = sx.hypot(sy) / 2.0;
                [x - r, y - r, x + r, y + r]
            }
        }
    }

    /// Distance from a point to the shape's edge (negative inside).
    pub fn distance(&self, px: f32, py: f32) -> f32 {
        match *self {
            Geom::Seg { x1, y1, x2, y2, w } => {
                let (dx, dy) = (x2 - x1, y2 - y1);
                let l = dx * dx + dy * dy;
                let t = if l > 0.0 {
                    (((px - x1) * dx + (py - y1) * dy) / l).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (px - (x1 + t * dx)).hypot(py - (y1 + t * dy)) - w / 2.0
            }
            Geom::Circle { x, y, r } => (px - x).hypot(py - y) - r,
            Geom::Rect { x, y, sx, sy, rot } => {
                let (s, c) = (-rot.to_radians()).sin_cos();
                let (u, v) = ((px - x) * c - (py - y) * s, (px - x) * s + (py - y) * c);
                (u.abs() - sx / 2.0).max(v.abs() - sy / 2.0)
            }
        }
    }
}

/// The board item a primitive was drawn from.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Source {
    Track(usize),
    Arc(usize),
    Pad(usize),
    Via(usize),
}

#[derive(Clone, Copy)]
pub struct Prim {
    pub source: Source,
    pub slot: Slot,
    pub net: Option<u32>,
    pub geom: Geom,
    /// Through-hole pads appear on every copper layer.
    pub all_layers: bool,
    pub component: Option<u32>,
}

/// What a click may pick, as Allegro's Find panel sets it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Find {
    /// Parts (by their pads).
    pub comps: bool,
    /// Pads alone (their net), when parts are off.
    pub pins: bool,
    pub vias: bool,
    /// Tracks and arcs (Allegro's clines).
    pub clines: bool,
    /// Copper pours (Allegro's shapes).
    pub shapes: bool,
}

impl Default for Find {
    fn default() -> Self {
        Find {
            comps: true,
            pins: true,
            vias: true,
            clines: true,
            shapes: true,
        }
    }
}

impl Find {
    pub fn takes(&self, p: &Prim) -> bool {
        match p.source {
            Source::Track(_) | Source::Arc(_) => self.clines,
            Source::Via(_) => self.vias,
            Source::Pad(_) => self.pins || (self.comps && p.component.is_some()),
        }
    }
}

/// Allegro's Visibility subclasses per copper layer: etch (tracks, arcs
/// and pours) and pins (pads), each off for the layers listed.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Vis {
    pub etch_off: Vec<u8>,
    pub pins_off: Vec<u8>,
}

/// A layer's colour: Trace's own, or the Allegro look's solid colours on
/// black (`copper` is the number of copper layers).
/// A short name for a slot, to save its colour under.
pub fn slot_key(slot: Slot) -> String {
    match slot {
        Slot::Copper(i) => format!("cu{i}"),
        Slot::TopSilk => "tsilk".into(),
        Slot::BottomSilk => "bsilk".into(),
        Slot::Vias => "vias".into(),
        Slot::Pours => "pours".into(),
        Slot::Mechanical => "mech".into(),
        Slot::Keepout => "keepout".into(),
        Slot::TopMask => "tmask".into(),
        Slot::BottomMask => "bmask".into(),
        Slot::Other => "other".into(),
    }
}

pub fn layer_color(slot: Slot, copper: u8, allegro: bool) -> [u8; 3] {
    // Told apart at a glance and equally bright; top red and bottom blue,
    // as Altium users know them.
    const ALLEGRO: [[u8; 3]; 10] = [
        [230, 184, 74],
        [74, 196, 172],
        [176, 130, 232],
        [146, 200, 84],
        [238, 138, 72],
        [232, 122, 176],
        [104, 206, 224],
        [198, 172, 126],
        [136, 146, 240],
        [186, 206, 96],
    ];
    let last = copper.saturating_sub(1);
    match (slot, allegro) {
        (Slot::Copper(0), false) => [229, 72, 77],
        (Slot::Copper(i), false) if i == last => [62, 156, 240],
        (Slot::Copper(i), false) => PALETTE[(i as usize - 1) % PALETTE.len()],
        (Slot::Copper(0), true) => [236, 88, 84],
        (Slot::Copper(i), true) if i == last => [82, 146, 246],
        (Slot::Copper(i), true) => ALLEGRO[(i as usize - 1) % ALLEGRO.len()],
        (Slot::Vias, false) => [201, 180, 88],
        (Slot::Vias, true) => [206, 186, 128],
        (Slot::Pours, false) => [120, 130, 150],
        (Slot::Pours, true) => [96, 96, 96],
        (Slot::TopSilk, false) => [230, 230, 230],
        (Slot::TopSilk, true) => [232, 232, 224],
        (Slot::BottomSilk, false) => [180, 140, 255],
        (Slot::BottomSilk, true) => [176, 152, 220],
        (Slot::Mechanical, _) => [236, 170, 90],
        (Slot::Keepout, true) => [226, 92, 190],
        (Slot::Keepout, false) => [255, 0, 255],
        (Slot::TopMask, _) => [200, 120, 255],
        (Slot::BottomMask, _) => [255, 170, 90],
        (Slot::Other, _) => [128, 128, 128],
    }
}

pub struct Layer {
    pub slot: Slot,
    pub name: String,
    pub color: [u8; 3],
    pub visible: bool,
    pub count: usize,
}

pub struct Scene {
    pub path: PathBuf,
    /// Update PCB has carried schematic edits to this board since it was read.
    pub from_sheets: bool,
    /// Another number each time the scene is made from its board, for
    /// what is drawn or worked out from it to know it is old.
    pub stamp: u64,
    pub board: Board,
    pub prims: Vec<Prim>,
    pub layers: Vec<Layer>,
    pub copper_count: u8,
    pub outline: Vec<[f32; 2]>,
    /// Openings milled inside the outline (a panel's gaps).
    pub slots: Vec<Vec<[f32; 2]>>,
    /// Rooms: name and outline.
    pub rooms: Vec<(String, Vec<[f32; 2]>)>,
    pub bounds: [f32; 4],
    pub by_net: HashMap<u32, Vec<usize>>,
    grid: HashMap<(i32, i32), Vec<usize>>,
    pub net_by_name: HashMap<String, u32>,
    pub pair_of: HashMap<String, (String, String)>, // net -> (pair name, partner)
    pub fills: Vec<Fill>,
    pub fill_verts: Vec<[f32; 2]>,
    pub fill_tris: Vec<u32>,
    /// The board body (outline less milled slots), triangulated.
    pub body_verts: Vec<[f32; 2]>,
    pub body_tris: Vec<u32>,
    /// Everything off the board (round the outline, and its cutouts),
    /// triangulated: shaded as Altium shades what is not board.
    pub off_verts: Vec<[f32; 2]>,
    pub off_tris: Vec<u32>,
    /// How each file was read, for boards rebuilt from Gerber or ODB++.
    pub import: Option<ImportInfo>,
    /// What clicks pick (set from the app's Find panel each frame).
    pub find: Find,
    /// Etch and pins hidden per layer (the Visibility panel).
    pub vis: Vis,
}

pub struct ImportInfo {
    /// (file, what it was taken as, why)
    pub files: Vec<(String, String, String)>,
    pub nets_from: String,
    pub warnings: Vec<String>,
}

const CELL: f32 = 150.0;

const PALETTE: [[u8; 3]; 16] = [
    [70, 167, 88],
    [245, 165, 36],
    [168, 110, 233],
    [18, 165, 148],
    [233, 61, 130],
    [142, 140, 153],
    [255, 180, 84],
    [95, 184, 240],
    [127, 209, 127],
    [214, 64, 159],
    [158, 123, 240],
    [46, 189, 229],
    [247, 107, 21],
    [194, 166, 121],
    [110, 159, 255],
    [255, 139, 139],
];

fn mil(l: trace_core::Length) -> f32 {
    l.mil() as f32
}

impl Scene {
    /// The colour a layer is drawn in now (set from the look and the
    /// Color dialog each frame).
    pub fn color_of(&self, slot: Slot) -> [u8; 3] {
        self.layers
            .iter()
            .find(|l| l.slot == slot)
            .map(|l| l.color)
            .unwrap_or_else(|| layer_color(slot, self.copper_count, true))
    }

    /// Opens an Altium `.PcbDoc` or a Trace `.tracepcb` board.
    pub fn load(path: PathBuf) -> Result<Self, String> {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase());
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let board = match ext.as_deref() {
            Some("pcbdoc") => trace_altium::read_pcbdoc(&path).map_err(|e| e.to_string())?,
            Some("brd") => trace_allegro::read_brd(&path).map_err(|e| e.to_string())?,
            Some("kicad_pcb") => trace_kicad::read_pcb(&path).map_err(|e| e.to_string())?,
            Some(trace_core::file::EXTENSION) => trace_core::file::load(&path)?,
            _ if path.is_dir()
                || matches!(ext.as_deref(), Some("zip") | Some("tgz") | Some("gz"))
                || trace_gerber::is_fab_file(&name) =>
            {
                let imp = trace_gerber::read_path(&path).map_err(|e| e.to_string())?;
                return Ok(Self::from_import(path, imp));
            }
            _ => {
                return Err(
                    "expected an Altium .PcbDoc, a KiCad .kicad_pcb, an Allegro .brd, Gerber files (folder or .zip), ODB++ or a Trace .tracepcb board".into(),
                )
            }
        };
        Ok(Self::from_board(path, board))
    }

    /// Several Gerber and drill files read together as one board.
    pub fn load_files(paths: Vec<PathBuf>) -> Result<Self, String> {
        let mut files = Vec::new();
        for p in &paths {
            let data = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            files.push(trace_gerber::SourceFile { name, data });
        }
        let imp = trace_gerber::read_files(files).map_err(|e| e.to_string())?;
        let dir = paths
            .first()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
            .unwrap_or_default();
        Ok(Self::from_import(dir, imp))
    }

    fn from_import(path: PathBuf, imp: trace_gerber::Import) -> Self {
        let info = ImportInfo {
            files: imp
                .files
                .iter()
                .map(|f| {
                    let role = match f.copper_index {
                        Some(i) => format!("{} (L{})", f.role, i + 1),
                        None => f.role.clone(),
                    };
                    (f.file.clone(), role, f.reason.clone())
                })
                .collect(),
            nets_from: imp.nets_from.to_string(),
            warnings: imp.warnings.clone(),
        };
        let mut scene = Self::from_board(path, imp.board);
        scene.import = Some(info);
        scene
    }

    /// Rebuilds the drawing after the board changed, keeping layer settings.
    pub fn rebuild(&mut self) {
        let board = std::mem::take(&mut self.board);
        let mut next = Self::from_board(std::mem::take(&mut self.path), board);
        for l in &mut next.layers {
            if let Some(old) = self.layers.iter().find(|o| o.slot == l.slot) {
                l.visible = old.visible;
            }
        }
        *self = next;
    }

    pub fn from_board(path: PathBuf, board: Board) -> Self {
        let copper: Vec<String> = board
            .stackup
            .copper_layers()
            .map(|l| l.name.clone())
            .collect();
        let n = copper.len() as u8;
        let slot = |l: &LayerRef| match l {
            LayerRef::Copper(i) => Slot::Copper(*i),
            LayerRef::AllCopper => Slot::Copper(0),
            LayerRef::TopSilk => Slot::TopSilk,
            LayerRef::BottomSilk => Slot::BottomSilk,
            LayerRef::Mechanical(_) => Slot::Mechanical,
            LayerRef::Keepout | LayerRef::KeepoutOn(_) | LayerRef::KeepoutFor(..) => Slot::Keepout,
            LayerRef::Other(37) => Slot::TopMask,
            LayerRef::Other(38) => Slot::BottomMask,
            _ => Slot::Other,
        };
        let g = &board.geometry;
        let mut prims =
            Vec::with_capacity(g.tracks.len() + g.arcs.len() * 4 + g.vias.len() + g.pads.len());
        for (i, t) in g.tracks.iter().enumerate() {
            prims.push(Prim {
                source: Source::Track(i),
                slot: slot(&t.layer),
                net: t.net,
                geom: Geom::Seg {
                    x1: mil(t.start.x),
                    y1: mil(t.start.y),
                    x2: mil(t.end.x),
                    y2: mil(t.end.y),
                    w: mil(t.width),
                },
                all_layers: false,
                component: t.component,
            });
        }
        for (ai, a) in g.arcs.iter().enumerate() {
            let (cx, cy, r) = (a.center.x.mil(), a.center.y.mil(), a.radius.mil());
            let mut sweep = (a.end_deg - a.start_deg).rem_euclid(360.0);
            if sweep == 0.0 {
                sweep = 360.0;
            }
            // Chords no more than a quarter mil off the arc.
            let chord = 2.0 * (1.0 - 0.25 / r.max(0.25)).acos().to_degrees();
            let steps = (sweep / chord.clamp(0.5, 10.0)).ceil().max(1.0) as usize;
            let p = |i: usize| {
                let t = (a.start_deg + sweep * i as f64 / steps as f64).to_radians();
                ((cx + r * t.cos()) as f32, (cy + r * t.sin()) as f32)
            };
            for i in 0..steps {
                let ((x1, y1), (x2, y2)) = (p(i), p(i + 1));
                prims.push(Prim {
                    source: Source::Arc(ai),
                    slot: slot(&a.layer),
                    net: a.net,
                    geom: Geom::Seg {
                        x1,
                        y1,
                        x2,
                        y2,
                        w: mil(a.width),
                    },
                    all_layers: false,
                    component: a.component,
                });
            }
        }
        for (pi, p) in g.pads.iter().enumerate() {
            let (x, y, sx, sy) = (mil(p.at.x), mil(p.at.y), mil(p.size_x), mil(p.size_y));
            let geom = if p.shape == PadShape::Round && (sx - sy).abs() < 1e-3 {
                Geom::Circle { x, y, r: sx / 2.0 }
            } else if p.shape == PadShape::Round {
                // Oval: a segment with round ends along the long axis.
                let (long, short) = (sx.max(sy), sx.min(sy));
                let ang = (p.rotation_deg as f32 + if sx >= sy { 0.0 } else { 90.0 }).to_radians();
                let h = (long - short) / 2.0;
                Geom::Seg {
                    x1: x - h * ang.cos(),
                    y1: y - h * ang.sin(),
                    x2: x + h * ang.cos(),
                    y2: y + h * ang.sin(),
                    w: short,
                }
            } else {
                Geom::Rect {
                    x,
                    y,
                    sx,
                    sy,
                    rot: p.rotation_deg as f32,
                }
            };
            prims.push(Prim {
                source: Source::Pad(pi),
                slot: slot(&p.layer),
                net: p.net,
                geom,
                all_layers: p.layer == LayerRef::AllCopper,
                component: p.component,
            });
        }
        for (vi, v) in g.vias.iter().enumerate() {
            prims.push(Prim {
                source: Source::Via(vi),
                slot: Slot::Vias,
                net: v.net,
                geom: Geom::Circle {
                    x: mil(v.at.x),
                    y: mil(v.at.y),
                    r: mil(v.diameter) / 2.0,
                },
                all_layers: true,
                component: None,
            });
        }

        let mut layers: Vec<Layer> = copper
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let color = layer_color(Slot::Copper(i as u8), n, false);
                Layer {
                    slot: Slot::Copper(i as u8),
                    name: name.clone(),
                    color,
                    visible: true,
                    count: 0,
                }
            })
            .collect();
        layers.push(Layer {
            slot: Slot::Vias,
            name: "Vias".into(),
            color: [201, 180, 88],
            visible: true,
            count: 0,
        });
        if !g.polygons.is_empty() {
            layers.push(Layer {
                slot: Slot::Pours,
                name: "Copper pours".into(),
                color: [120, 130, 150],
                visible: true,
                count: g.polygons.len(),
            });
        }
        layers.push(Layer {
            slot: Slot::TopSilk,
            name: "Top Overlay".into(),
            color: [230, 230, 230],
            visible: true,
            count: 0,
        });
        layers.push(Layer {
            slot: Slot::BottomSilk,
            name: "Bottom Overlay".into(),
            color: [180, 140, 255],
            visible: false,
            count: 0,
        });
        // Always there, as in Altium: keepout regions and lines go on it.
        layers.push(Layer {
            slot: Slot::Keepout,
            name: "Keep-Out Layer".into(),
            color: [255, 0, 255],
            visible: true,
            count: g
                .polygons
                .iter()
                .filter(|p| p.layer.keepout().is_some())
                .count()
                + g.tracks
                    .iter()
                    .filter(|t| t.layer.keepout().is_some())
                    .count()
                + g.arcs
                    .iter()
                    .filter(|a| a.layer.keepout().is_some())
                    .count(),
        });
        for (slot, id, name, visible) in [
            (Slot::TopMask, 37, "Top Solder", true),
            (Slot::BottomMask, 38, "Bottom Solder", false),
        ] {
            let count = g
                .polygons
                .iter()
                .filter(|p| p.layer == LayerRef::Other(id))
                .count();
            let count = count.max(prims.iter().filter(|p| p.slot == slot).count());
            if count > 0 {
                layers.push(Layer {
                    slot,
                    name: name.into(),
                    color: layer_color(slot, 1, false),
                    visible,
                    count,
                });
            }
        }
        if prims.iter().any(|p| p.slot == Slot::Mechanical) {
            use trace_core::note::What;
            let dims = (g.notes.iter()).any(|n| {
                slot(&n.layer) == Slot::Mechanical && !matches!(n.what, What::Text { .. })
            });
            // Shown from the start when there is a dimension on it.
            layers.push(Layer {
                slot: Slot::Mechanical,
                name: "Mechanical 1".into(),
                color: [236, 170, 90],
                visible: dims,
                count: 0,
            });
        }
        for p in &prims {
            if let Some(l) = layers.iter_mut().find(|l| l.slot == p.slot) {
                l.count += 1;
            }
        }

        let outline: Vec<[f32; 2]> = g.outline.iter().map(|p| [mil(p.x), mil(p.y)]).collect();
        let slots: Vec<Vec<[f32; 2]>> = g
            .slots
            .iter()
            .map(|r| r.iter().map(|p| [mil(p.x), mil(p.y)]).collect())
            .collect();
        let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let pts: Vec<[f32; 2]> = if outline.len() >= 3 {
            outline.clone()
        } else {
            prims
                .iter()
                .flat_map(|p| {
                    let b = p.geom.bbox();
                    [[b[0], b[1]], [b[2], b[3]]]
                })
                .collect()
        };
        for [x, y] in pts {
            bounds = [
                bounds[0].min(x),
                bounds[1].min(y),
                bounds[2].max(x),
                bounds[3].max(y),
            ];
        }

        let mut by_net: HashMap<u32, Vec<usize>> = HashMap::new();
        let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (i, p) in prims.iter().enumerate() {
            if let Some(n) = p.net {
                by_net.entry(n).or_default().push(i);
            }
            let b = p.geom.bbox();
            for gx in (b[0] / CELL).floor() as i32..=(b[2] / CELL).floor() as i32 {
                for gy in (b[1] / CELL).floor() as i32..=(b[3] / CELL).floor() as i32 {
                    grid.entry((gx, gy)).or_default().push(i);
                }
            }
        }
        let net_by_name = board
            .nets
            .iter()
            .enumerate()
            .map(|(i, n)| (n.name.clone(), i as u32))
            .collect();
        let mut pair_of = HashMap::new();
        for p in &board.diff_pairs {
            pair_of.insert(p.positive.clone(), (p.name.clone(), p.negative.clone()));
            pair_of.insert(p.negative.clone(), (p.name.clone(), p.positive.clone()));
        }

        let (fills, fill_verts, fill_tris) = triangulate(&board, &slot);
        let (body_verts, body_tris) = tessellate(std::iter::once(&outline).chain(slots.iter()));
        let (off_verts, off_tris) = if outline.len() >= 3 {
            let far = 1.0e6_f32;
            let round = vec![[-far, -far], [far, -far], [far, far], [-far, far]];
            tessellate(
                std::iter::once(&round)
                    .chain(std::iter::once(&outline))
                    .chain(slots.iter()),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        let rooms = trace_core::drc::rooms(&board)
            .into_iter()
            .map(|(n, r)| (n, r.iter().map(|p| [p[0] as f32, p[1] as f32]).collect()))
            .collect();

        Scene {
            from_sheets: false,
            stamp: STAMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            path,
            fills,
            fill_verts,
            fill_tris,
            body_verts,
            body_tris,
            off_verts,
            off_tris,
            import: None,
            find: Find::default(),
            vis: Vis::default(),
            board,
            prims,
            layers,
            copper_count: n,
            outline,
            slots,
            rooms,
            bounds,
            by_net,
            grid,
            net_by_name,
            pair_of,
        }
    }

    pub fn layer_visible(&self, slot: Slot) -> bool {
        self.layers
            .iter()
            .find(|l| l.slot == slot)
            .is_none_or(|l| l.visible)
    }

    /// Whether a primitive shows with the current layer settings.
    pub fn shows(&self, p: &Prim) -> bool {
        if p.slot == Slot::Other {
            return false;
        }
        if p.all_layers && p.slot != Slot::Vias {
            return self.layers.iter().any(|l| {
                matches!(l.slot, Slot::Copper(i) if !self.vis.pins_off.contains(&i)) && l.visible
            });
        }
        if let Slot::Copper(i) = p.slot {
            let off = match p.source {
                Source::Pad(_) => &self.vis.pins_off,
                _ => &self.vis.etch_off,
            };
            if off.contains(&i) {
                return false;
            }
        }
        self.layer_visible(p.slot)
    }

    /// Whether a pour shows with the current layer settings.
    pub fn fill_shows(&self, f: &Fill) -> bool {
        self.layer_visible(Slot::Pours)
            && self.layer_visible(f.slot)
            && !matches!(f.slot, Slot::Copper(i) if self.vis.etch_off.contains(&i))
    }

    /// A visible pour containing a point: on the active layer only, or on
    /// any other layer.
    pub fn pick_fill(&self, x: f32, y: f32, active: Slot, on_active: bool) -> Option<usize> {
        if !self.find.shapes {
            return None;
        }
        self.fills.iter().position(|f| {
            let b = f.bbox;
            if x < b[0]
                || x > b[2]
                || y < b[1]
                || y > b[3]
                || (f.slot == active) != on_active
                || !self.fill_shows(f)
            {
                return false;
            }
            let v = &self.fill_verts[f.verts.clone()];
            self.fill_tris[f.tris.clone()].chunks_exact(3).any(|t| {
                inside_triangle([x, y], v[t[0] as usize], v[t[1] as usize], v[t[2] as usize])
            })
        })
    }

    /// Whether a primitive has copper on a layer.
    pub fn on_copper(&self, p: &Prim, layer: u8) -> bool {
        match p.source {
            Source::Via(i) => {
                let v = &self.board.geometry.vias[i];
                let (a, b) = (v.from_layer.min(v.to_layer), v.from_layer.max(v.to_layer));
                (a..=b).contains(&layer)
            }
            _ => p.all_layers || p.slot == Slot::Copper(layer),
        }
    }

    /// The net of the pour that holds a point on a layer, shown or not.
    pub fn pour_at(&self, x: f32, y: f32, slot: Slot) -> Option<Option<u32>> {
        let f = self.fills.iter().find(|f| {
            let b = f.bbox;
            let v = &self.fill_verts[f.verts.clone()];
            f.slot == slot
                && (b[0]..=b[2]).contains(&x)
                && (b[1]..=b[3]).contains(&y)
                && self.fill_tris[f.tris.clone()].chunks_exact(3).any(|t| {
                    inside_triangle([x, y], v[t[0] as usize], v[t[1] as usize], v[t[2] as usize])
                })
        })?;
        Some(f.net)
    }

    /// Whether a primitive is drawn with the active layer: on it, or a via
    /// or through-hole pad, which show on every layer.
    fn on_active(&self, p: &Prim, active: Slot) -> bool {
        p.slot == active || p.slot == Slot::Vias || p.all_layers
    }

    /// Primitives whose grid cells meet the box `b` (each once).
    pub fn near(&self, b: [f32; 4]) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        for gx in (b[0] / CELL).floor() as i32..=(b[2] / CELL).floor() as i32 {
            for gy in (b[1] / CELL).floor() as i32..=(b[3] / CELL).floor() as i32 {
                if let Some(list) = self.grid.get(&(gx, gy)) {
                    out.extend(list);
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The primitive under a board point, on the active layer only or on
    /// any other visible layer. Copper the point is inside of beats copper
    /// merely near it; part pads win ties so a click can select the part,
    /// and vias over the tracks that end on them.
    pub fn pick(
        &self,
        x: f32,
        y: f32,
        tolerance: f32,
        active: Slot,
        on_active: bool,
    ) -> Option<usize> {
        let cell = ((x / CELL).floor() as i32, (y / CELL).floor() as i32);
        let mut best: Option<(f32, usize)> = None;
        for &i in self.grid.get(&cell)? {
            let p = &self.prims[i];
            if self.on_active(p, active) != on_active || !self.shows(p) || !self.find.takes(p) {
                continue;
            }
            let d = p.geom.distance(x, y);
            if d > tolerance {
                continue;
            }
            // Inside counts the same however deep, so a narrow track is
            // not lost to a wide one or a pad it runs into.
            let score = d.max(0.0)
                - match (p.component, p.source) {
                    (Some(_), _) if d <= 0.0 => 0.02,
                    (_, Source::Via(_)) if d <= 0.0 => 0.01,
                    _ => 0.0,
                };
            if best.is_none_or(|(s, _)| score < s) {
                best = Some((score, i));
            }
        }
        best.map(|(_, i)| i)
    }

    /// What a click or drag in the Select tool takes: the usual pick, but
    /// a part's body wins (as in Altium) over anything not right under
    /// the pointer, so a part can be grabbed anywhere inside its outline,
    /// between its pads or over a pour, not only on a pad. Text is taken
    /// anywhere in its box, and before the part under it once it is `held`
    /// (the selected tracks).
    pub fn pick_for_edit(
        &self,
        x: f32,
        y: f32,
        tolerance: f32,
        active: Slot,
        held: &BTreeSet<usize>,
    ) -> Option<usize> {
        let text = self.text_at(x, y);
        if let Some(i) = text {
            if matches!(self.prims[i].source, Source::Track(k) if held.contains(&k)) {
                return Some(i);
            }
        }
        let hit = self
            .pick(x, y, tolerance, active, true)
            .or_else(|| self.pick(x, y, tolerance, active, false));
        match hit {
            Some(i) if self.prims[i].component.is_some() => Some(i),
            Some(i) if self.prims[i].geom.distance(x, y) <= 0.0 => Some(i),
            _ => self.part_at(x, y, active).or(text).or(hit),
        }
    }

    /// The text (a part's label or the board's own) whose box holds a board
    /// point, as one of its strokes: the smallest, when several do.
    fn text_at(&self, x: f32, y: f32) -> Option<usize> {
        // No further from a letter's stroke than this, inside any text.
        const REACH: f32 = 150.0;
        let g = &self.board.geometry;
        let near: Vec<(usize, usize)> = self
            .near([x - REACH, y - REACH, x + REACH, y + REACH])
            .into_iter()
            .filter(|&i| self.shows(&self.prims[i]) && self.find.takes(&self.prims[i]))
            .filter_map(|i| match self.prims[i].source {
                Source::Track(k) => Some((i, k)),
                _ => None,
            })
            .collect();
        let mut best: Option<(f32, usize)> = None;
        let mut look = |strokes: &[usize], i: usize| {
            let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for t in strokes.iter().filter_map(|&k| g.tracks.get(k)) {
                let w = t.width.mil() as f32 / 2.0;
                for p in [t.start, t.end] {
                    let (px, py) = (p.x.mil() as f32, p.y.mil() as f32);
                    b = [
                        b[0].min(px - w),
                        b[1].min(py - w),
                        b[2].max(px + w),
                        b[3].max(py + w),
                    ];
                }
            }
            let area = (b[2] - b[0]) * (b[3] - b[1]);
            if x >= b[0]
                && x <= b[2]
                && y >= b[1]
                && y <= b[3]
                && best.is_none_or(|(a, _)| area < a)
            {
                best = Some((area, i));
            }
        };
        let mut seen: BTreeSet<usize> = BTreeSet::new();
        for &(i, k) in &near {
            if g.tracks[k].text && g.tracks[k].component.is_some() && !seen.contains(&k) {
                let label = trace_core::part_text::label_at(&self.board, k).unwrap_or_default();
                look(&label, i);
                seen.extend(label);
            }
        }
        if !g.notes.is_empty() {
            for (n, m) in g.notes.iter().zip(trace_core::note::of(&self.board)) {
                let (trace_core::note::What::Text { .. }, Some(m)) = (&n.what, m) else {
                    continue;
                };
                if let Some(&(i, _)) = near.iter().find(|(_, k)| m.contains(k)) {
                    look(&m, i);
                }
            }
        }
        best.map(|(_, i)| i)
    }

    /// The box round a part's pads; None when it has none.
    pub fn part_bounds(&self, part: u32) -> Option<[f32; 4]> {
        (self.prims.iter())
            .filter(|p| p.component == Some(part) && matches!(p.source, Source::Pad(_)))
            .map(|p| p.geom.bbox())
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
    }

    /// The part whose outline (the box round its pads and silk) holds a
    /// board point, as one of its pads' primitives: parts on the active
    /// layer's side first, then the smallest. None when Find leaves parts
    /// out.
    pub fn part_at(&self, x: f32, y: f32, active: Slot) -> Option<usize> {
        if !self.find.comps {
            return None;
        }
        let bottom = matches!(active, Slot::Copper(k) if k > 0 && k + 1 == self.copper_count);
        // Per part: box, a pad's primitive, whether it is on the active side.
        let mut parts: HashMap<u32, ([f32; 4], Option<usize>, bool)> = HashMap::new();
        for (i, p) in self.prims.iter().enumerate() {
            let Some(c) = p.component else { continue };
            // Its label is not its body.
            let text = matches!(p.source, Source::Track(k)
                if self.board.geometry.tracks.get(k).is_some_and(|t| t.text));
            if text || !self.shows(p) {
                continue;
            }
            let b = p.geom.bbox();
            let e =
                parts
                    .entry(c)
                    .or_insert(([f32::MAX, f32::MAX, f32::MIN, f32::MIN], None, false));
            e.0 = [
                e.0[0].min(b[0]),
                e.0[1].min(b[1]),
                e.0[2].max(b[2]),
                e.0[3].max(b[3]),
            ];
            if matches!(p.source, Source::Pad(_)) && e.1.is_none() {
                e.1 = Some(i);
            }
            let side = match p.slot {
                Slot::TopSilk => !bottom,
                Slot::BottomSilk => bottom,
                s => s == active,
            };
            e.2 |= side;
        }
        parts
            .into_values()
            .filter(|(b, pad, _)| pad.is_some() && x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3])
            .min_by(|a, b| {
                let area = |q: &[f32; 4]| (q[2] - q[0]) * (q[3] - q[1]);
                b.2.cmp(&a.2).then(area(&a.0).total_cmp(&area(&b.0)))
            })
            .and_then(|(_, pad, _)| pad)
    }

    /// What a click at a board point lands on, as the person sees it: the
    /// active layer's copper, then its pours, then other layers' copper,
    /// then their pours. Returns the net and the part (for pads).
    pub fn net_at(
        &self,
        x: f32,
        y: f32,
        tolerance: f32,
        active: Slot,
    ) -> (Option<u32>, Option<u32>) {
        for on_active in [true, false] {
            if let Some(i) = self.pick(x, y, tolerance, active, on_active) {
                return (self.prims[i].net, self.prims[i].component);
            }
            if let Some(f) = self.pick_fill(x, y, active, on_active) {
                return (self.fills[f].net, None);
            }
        }
        (None, None)
    }

    /// A point to start or end a route at: the centre of a pad or via, or
    /// the nearer end of a track, on the given copper layer. Also returns
    /// the net found there.
    pub fn snap(
        &self,
        x: f32,
        y: f32,
        tolerance: f32,
        layer: Option<Slot>,
    ) -> Option<([f32; 2], Option<u32>)> {
        let cell = ((x / CELL).floor() as i32, (y / CELL).floor() as i32);
        let mut best: Option<(f32, [f32; 2], Option<u32>)> = None;
        for &i in self.grid.get(&cell)? {
            let p = &self.prims[i];
            let on_layer = match layer {
                Some(l) => p.slot == l || p.all_layers || p.slot == Slot::Vias,
                None => self.shows(p),
            };
            if !on_layer || p.geom.distance(x, y) > tolerance {
                continue;
            }
            let target = match p.geom {
                Geom::Circle { x, y, .. } | Geom::Rect { x, y, .. } => [x, y],
                Geom::Seg { x1, y1, x2, y2, .. } => match p.source {
                    // Oval pads snap to their centre.
                    Source::Pad(_) => [(x1 + x2) / 2.0, (y1 + y2) / 2.0],
                    _ if (x - x1).hypot(y - y1) <= (x - x2).hypot(y - y2) => [x1, y1],
                    _ => [x2, y2],
                },
            };
            let d = (target[0] - x).hypot(target[1] - y);
            if best.is_none_or(|(b, _, _)| d < b) {
                best = Some((d, target, p.net));
            }
        }
        best.map(|(_, t, n)| (t, n))
    }

    /// Primitives belonging to a part (its pads).
    #[allow(dead_code)]
    pub fn component_prims(&self, component: usize) -> impl Iterator<Item = usize> + '_ {
        self.prims
            .iter()
            .enumerate()
            .filter(move |(_, p)| p.component == Some(component as u32))
            .map(|(i, _)| i)
    }

    /// Bounding box of a net's copper.
    /// What Fit shows: the board, and the parts that wait beside it (not
    /// those far off).
    pub fn fit_box(&self) -> [f32; 4] {
        let [x0, y0, x1, y1] = self.bounds;
        let room = ((x1 - x0).max(y1 - y0) / 2.0).max(1500.0);
        let mut b = self.bounds;
        for p in &self.board.geometry.pads {
            let q = [p.at.x.mil() as f32, p.at.y.mil() as f32];
            let near = q[0] > x0 - room && q[0] < x1 + room && q[1] > y0 - room && q[1] < y1 + room;
            if p.component.is_some() && near {
                b = [
                    b[0].min(q[0] - 50.0),
                    b[1].min(q[1] - 50.0),
                    b[2].max(q[0] + 50.0),
                    b[3].max(q[1] + 50.0),
                ];
            }
        }
        b
    }

    pub fn net_bounds(&self, net: u32) -> Option<[f32; 4]> {
        let list = self.by_net.get(&net)?;
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for &i in list {
            let g = self.prims[i].geom.bbox();
            b = [
                b[0].min(g[0]),
                b[1].min(g[1]),
                b[2].max(g[2]),
                b[3].max(g[3]),
            ];
        }
        Some(b)
    }
}

fn inside_triangle(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
    let side =
        |u: [f32; 2], v: [f32; 2]| (v[0] - u[0]) * (p[1] - u[1]) - (v[1] - u[1]) * (p[0] - u[0]);
    let (d1, d2, d3) = (side(a, b), side(b, c), side(c, a));
    let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(neg && pos)
}

/// Splits every copper pour into triangles once, so drawing is cheap.
/// Planes can have thousands of cut-outs, so this uses a sweep-line
/// tessellator with the even-odd rule rather than ear clipping.
/// Triangles filling the rings (even-odd), for drawing.
fn tessellate<'a>(rings: impl Iterator<Item = &'a Vec<[f32; 2]>>) -> (Vec<[f32; 2]>, Vec<u32>) {
    use lyon_tessellation::geometry_builder::{BuffersBuilder, VertexBuffers};
    use lyon_tessellation::math::point;
    use lyon_tessellation::path::Path;
    use lyon_tessellation::{FillOptions, FillRule, FillTessellator, FillVertex};

    let mut path = Path::builder();
    for ring in rings.filter(|r| r.len() >= 3) {
        path.begin(point(ring[0][0], ring[0][1]));
        for p in &ring[1..] {
            path.line_to(point(p[0], p[1]));
        }
        path.end(true);
    }
    let mut out: VertexBuffers<lyon_tessellation::math::Point, u32> = VertexBuffers::new();
    let options = FillOptions::tolerance(0.05).with_fill_rule(FillRule::EvenOdd);
    if FillTessellator::new()
        .tessellate_path(
            &path.build(),
            &options,
            &mut BuffersBuilder::new(&mut out, |v: FillVertex| v.position()),
        )
        .is_err()
    {
        return (Vec::new(), Vec::new());
    }
    (
        out.vertices.iter().map(|p| [p.x, p.y]).collect(),
        out.indices,
    )
}

fn triangulate(
    board: &Board,
    slot: &dyn Fn(&LayerRef) -> Slot,
) -> (Vec<Fill>, Vec<[f32; 2]>, Vec<u32>) {
    use lyon_tessellation::geometry_builder::{BuffersBuilder, VertexBuffers};
    use lyon_tessellation::math::point;
    use lyon_tessellation::path::Path;
    use lyon_tessellation::{FillOptions, FillRule, FillTessellator, FillVertex};

    let mut fills = Vec::new();
    let mut verts: Vec<[f32; 2]> = Vec::new();
    let mut tris: Vec<u32> = Vec::new();
    let mut tess = FillTessellator::new();
    let options = FillOptions::tolerance(0.05).with_fill_rule(FillRule::EvenOdd);
    for (k, poly) in board.geometry.polygons.iter().enumerate() {
        let mut path = Path::builder();
        for ring in std::iter::once(&poly.outline).chain(poly.holes.iter()) {
            if ring.len() < 3 {
                continue;
            }
            let mut pts = ring
                .iter()
                .map(|p| point(p.x.mil() as f32, p.y.mil() as f32));
            path.begin(pts.next().unwrap_or(point(0.0, 0.0)));
            for p in pts {
                path.line_to(p);
            }
            path.end(true);
        }
        let path = path.build();
        let mut out: VertexBuffers<lyon_tessellation::math::Point, u32> = VertexBuffers::new();
        if tess
            .tessellate_path(
                &path,
                &options,
                &mut BuffersBuilder::new(&mut out, |v: FillVertex| v.position()),
            )
            .is_err()
            || out.indices.is_empty()
        {
            continue;
        }
        let v0 = verts.len();
        let t0 = tris.len();
        let mut bbox = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for p in &out.vertices {
            bbox = [
                bbox[0].min(p.x),
                bbox[1].min(p.y),
                bbox[2].max(p.x),
                bbox[3].max(p.y),
            ];
            verts.push([p.x, p.y]);
        }
        tris.extend_from_slice(&out.indices);
        fills.push(Fill {
            poly: k,
            slot: slot(&poly.layer),
            net: poly.net,
            bbox,
            verts: v0..verts.len(),
            tris: t0..tris.len(),
        });
    }
    (fills, verts, tris)
}

#[cfg(test)]
mod pick_tests {
    use super::*;

    /// Clicks the middle of every track on the boards in TRACE_PICK_BOARDS
    /// (separated by ';') and reports tracks whose own net is not picked.
    #[test]
    fn every_track_is_pickable() {
        let Ok(list) = std::env::var("TRACE_PICK_BOARDS") else {
            return;
        };
        for path in list.split(';').filter(|s| !s.is_empty()) {
            let scene = Scene::load(PathBuf::from(path)).expect(path);
            let (mut total, mut bad) = (0, Vec::new());
            for (i, p) in scene.prims.iter().enumerate() {
                let (Source::Track(_), Geom::Seg { x1, y1, x2, y2, .. }, Some(net)) =
                    (p.source, p.geom, p.net)
                else {
                    continue;
                };
                total += 1;
                let (x, y) = ((x1 + x2) / 2.0, (y1 + y2) / 2.0);
                let tol = 3.0 / 0.24;
                let got = scene.net_at(x, y, tol, p.slot).0;
                if got != Some(net) {
                    bad.push((i, got, net));
                }
            }
            eprintln!("{path}: {} of {total} tracks not pickable", bad.len());
            for (i, got, net) in bad.iter().take(8) {
                let p = &scene.prims[*i];
                eprintln!(
                    "  {:?} {:?} net {} got {:?} shows={}",
                    p.slot,
                    p.geom,
                    scene.board.nets[*net as usize].name,
                    got.map(|g| scene.board.nets[g as usize].name.clone()),
                    scene.shows(p)
                );
            }
        }
    }
}
