use crate::Length;
use serde::{Deserialize, Serialize};

/// A point in board coordinates (y grows upward, as in fabrication data).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Point {
    pub x: Length,
    pub y: Length,
}

impl Point {
    /// A point given in mil.
    pub fn mil(x: f64, y: f64) -> Point {
        Point {
            x: Length::from_mil(x),
            y: Length::from_mil(y),
        }
    }
}

/// Which layer a primitive sits on. Copper layers are numbered from the top
/// (0) down; everything else is named.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LayerRef {
    Copper(u8),
    TopSilk,
    BottomSilk,
    /// Through-hole items present on every copper layer.
    AllCopper,
    /// Keepouts that count on every copper layer.
    Keepout,
    /// A keepout on one copper layer.
    KeepoutOn(u8),
    /// A keepout on one copper layer or every one that bars only some
    /// things (`bars`); made by [`LayerRef::keep`].
    KeepoutFor(Option<u8>, u8),
    Mechanical(u8),
    Other(u8),
}

/// What a keepout bars, as bits (Altium's own numbers).
pub mod bars {
    pub const VIA: u8 = 1;
    pub const TRACK: u8 = 2;
    /// Pours and copper areas.
    pub const COPPER: u8 = 4;
    pub const SMD_PAD: u8 = 8;
    pub const TH_PAD: u8 = 16;
    pub const ALL: u8 = 31;
}

impl LayerRef {
    /// The layer of a keepout on copper layer `on` (every one for `None`)
    /// that bars `what` (bits of `bars`).
    pub fn keep(on: Option<u8>, what: u8) -> LayerRef {
        match (on, what & bars::ALL) {
            (None, bars::ALL) => LayerRef::Keepout,
            (Some(l), bars::ALL) => LayerRef::KeepoutOn(l),
            (on, what) => LayerRef::KeepoutFor(on, what),
        }
    }

    /// What this bars, if it holds keepouts; nothing otherwise.
    pub fn bars(&self) -> u8 {
        match self {
            LayerRef::Keepout | LayerRef::KeepoutOn(_) => bars::ALL,
            LayerRef::KeepoutFor(_, what) => *what,
            _ => 0,
        }
    }

    /// Whether this holds keepouts, and the one copper layer they count on
    /// (every layer for `Some(None)`).
    pub fn keepout(&self) -> Option<Option<u8>> {
        match self {
            LayerRef::Keepout => Some(None),
            LayerRef::KeepoutOn(l) => Some(Some(*l)),
            LayerRef::KeepoutFor(on, _) => Some(*on),
            _ => None,
        }
    }

    /// Whether this holds keepouts that keep pours off copper layer `l`.
    pub fn keeps_out(&self, l: u8) -> bool {
        self.bars() & bars::COPPER != 0 && self.keepout().is_some_and(|k| k.is_none_or(|k| k == l))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Track {
    pub layer: LayerRef,
    pub net: Option<u32>,
    pub start: Point,
    pub end: Point,
    pub width: Length,
    /// The part it belongs to (silk outline, part copper), which moves with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<u32>,
    /// A stroke of text (a designator, a label) rather than a drawn line.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub text: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Arc {
    pub layer: LayerRef,
    pub net: Option<u32>,
    pub center: Point,
    pub radius: Length,
    pub start_deg: f64,
    pub end_deg: f64,
    pub width: Length,
    /// The part it belongs to, as for tracks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Via {
    pub net: Option<u32>,
    /// First and last copper layer the via spans (0 = top).
    pub from_layer: u8,
    pub to_layer: u8,
    pub at: Point,
    pub diameter: Length,
    pub hole: Length,
    /// Pad diameter on each copper layer of the span when it differs from
    /// layer to layer; a diameter equal to the hole means no pad there.
    /// Empty when the via has `diameter` on every layer it spans.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rings: Vec<(u8, Length)>,
    /// Solder mask and tenting, where the via sets its own.
    #[serde(default, skip_serializing_if = "Fab::is_default")]
    pub fab: Fab,
}

/// What a pad or via says for manufacture where it does not leave it to
/// the board's rules: its own mask and paste expansion, tenting, a
/// non-plated hole, a slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Fab {
    /// Solder mask expansion of its own; `None` takes the board's rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<Length>,
    /// Paste expansion of its own (negative shrinks); `None` takes the rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paste: Option<Length>,
    /// Covered by solder mask on the top or bottom side: no opening there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tent_top: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tent_bottom: bool,
    /// How pours join this pad, over what they say themselves. A relief's
    /// gap or width of 0 is the pour's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<Join>,
    /// No paste at all.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_paste: bool,
    /// How long a signal takes inside the part, from its chip or contact to
    /// this pad, ps: it counts in the net's length and delay.
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub delay_ps: f64,
    /// The hole is not plated.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unplated: bool,
    /// Slot length, end to end, for a slotted hole; zero for a round hole.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub slot: Length,
    /// Direction of the slot, degrees counter-clockwise.
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub slot_deg: f64,
    /// Vias: the plated barrel drilled out from the top, to cut the stub
    /// above the first layer it joins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back_top: Option<Backdrill>,
    /// Vias: drilled out from the bottom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back_bottom: Option<Backdrill>,
    /// A test point: probed from the top or the bottom.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub test_top: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub test_bottom: bool,
}

/// A backdrill: a drill larger than the hole that removes the barrel from
/// one side of the board down to just short of copper layer `keep`, which
/// the via still joins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backdrill {
    pub keep: u8,
    pub diameter: Length,
}

fn is_zero(l: &Length) -> bool {
    l.0 == 0
}

fn is_zero_f(v: &f64) -> bool {
    *v == 0.0
}

impl Fab {
    pub fn is_default(&self) -> bool {
        *self == Fab::default()
    }
}

impl Via {
    /// The backdrill diameter where copper layer `layer` is drilled out.
    pub fn drilled(&self, layer: u8) -> Option<Length> {
        let (lo, hi) = (
            self.from_layer.min(self.to_layer),
            self.from_layer.max(self.to_layer),
        );
        if layer < lo || layer > hi {
            return None;
        }
        if let Some(b) = self.fab.back_top.filter(|b| layer < b.keep) {
            return Some(b.diameter);
        }
        self.fab
            .back_bottom
            .filter(|b| layer > b.keep)
            .map(|b| b.diameter)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PadShape {
    Round,
    Rect,
    Octagon,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pad {
    pub layer: LayerRef,
    pub net: Option<u32>,
    pub component: Option<u32>,
    pub name: String,
    pub at: Point,
    pub size_x: Length,
    pub size_y: Length,
    pub hole: Length,
    pub shape: PadShape,
    pub rotation_deg: f64,
    /// Exact copper outline (board coordinates) when the pad is not a plain
    /// circle, oval or rectangle, such as a solder-jumper half or a custom
    /// pad. Empty otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outline: Vec<Point>,
    /// Through-hole pads whose copper differs from layer to layer: the land
    /// on each copper layer that has one. A copper layer missing from the
    /// list has only the plated hole there. Empty when the pad has the same
    /// shape on every layer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stack: Vec<Land>,
    /// Mask, paste and hole details of its own.
    #[serde(default, skip_serializing_if = "Fab::is_default")]
    pub fab: Fab,
}

/// The copper of a through-hole pad on one layer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Land {
    pub layer: u8,
    pub shape: PadShape,
    pub size_x: Length,
    pub size_y: Length,
    pub rotation_deg: f64,
    /// Exact outline in board coordinates for irregular lands; empty otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outline: Vec<Point>,
}

/// A filled copper area (pour, plane or fill) with its cut-outs.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Polygon {
    pub layer: LayerRef,
    pub net: Option<u32>,
    pub outline: Vec<Point>,
    pub holes: Vec<Vec<Point>>,
    /// The pour (`Geometry::pours`) this area was poured from, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pour: Option<u32>,
    /// The part it belongs to, which it moves with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<u32>,
    /// A teardrop Trace added where a track meets a pad or via.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub teardrop: bool,
}

/// A copper pour as drawn: the area it may fill, its net and layer. Its
/// poured copper is in `Geometry::polygons`, tagged with the pour's index.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pour {
    pub layer: LayerRef,
    pub net: Option<u32>,
    pub outline: Vec<Point>,
    /// Islands not touching copper of the pour's net are left out.
    #[serde(default)]
    pub remove_dead: bool,
    /// Pours are filled in this order; a later pour keeps clear of earlier ones.
    #[serde(default)]
    pub order: i32,
    /// Islands smaller than this (square mil) are left out.
    #[serde(default, skip_serializing_if = "no_area")]
    pub min_island: f64,
    /// KiCad's way: copper that joins something of the net stays however
    /// small it is, where Altium drops it by its size alone, and the spokes
    /// of a relief stand at 45° round a circular pad.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kicad: bool,
    /// Copper thinner than this is taken away, mil.
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub min_width: f64,
    /// How the pour joins pads and vias of its net, set on the pour itself;
    /// `None` follows the board's polygon connect rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect: Option<PourConnect>,
    /// Hatched instead of solid (`None`): a grid of copper lines inside a
    /// border, as Altium's hatched polygons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hatch: Option<Hatch>,
    /// Kept but not poured (Altium's shelved polygons): no copper until
    /// restored.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shelved: bool,
}

/// A hatched pour's lines.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hatch {
    pub style: HatchStyle,
    /// Line width (mil); also the border's width.
    pub width: f64,
    /// Line pitch, centre to centre (mil).
    pub grid: f64,
}

/// The hatch pattern (Altium's polygon hatch styles less Solid).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HatchStyle {
    /// Lines along x and y.
    Grid90,
    /// Lines at 45 and 135 degrees.
    Grid45,
    Horizontal,
    Vertical,
    /// The border alone.
    Outline,
}

impl HatchStyle {
    pub const ALL: [HatchStyle; 5] = [
        HatchStyle::Grid90,
        HatchStyle::Grid45,
        HatchStyle::Horizontal,
        HatchStyle::Vertical,
        HatchStyle::Outline,
    ];

    pub fn label(self) -> &'static str {
        match self {
            HatchStyle::Grid90 => "90°",
            HatchStyle::Grid45 => "45°",
            HatchStyle::Horizontal => "Horizontal",
            HatchStyle::Vertical => "Vertical",
            HatchStyle::Outline => "Outline only",
        }
    }

    /// Line angles in degrees.
    pub fn angles(self) -> &'static [f64] {
        match self {
            HatchStyle::Grid90 => &[0.0, 90.0],
            HatchStyle::Grid45 => &[45.0, 135.0],
            HatchStyle::Horizontal => &[0.0],
            HatchStyle::Vertical => &[90.0],
            HatchStyle::Outline => &[],
        }
    }

    /// Altium's HATCHSTYLE value, read both ways.
    pub fn altium(self) -> &'static str {
        match self {
            HatchStyle::Grid90 => "90Degree",
            HatchStyle::Grid45 => "45Degree",
            HatchStyle::Horizontal => "Horizontal",
            HatchStyle::Vertical => "Vertical",
            HatchStyle::Outline => "None",
        }
    }

    pub fn from_altium(s: &str) -> Option<HatchStyle> {
        HatchStyle::ALL
            .into_iter()
            .find(|h| h.altium().eq_ignore_ascii_case(s.trim()))
    }
}

impl Hatch {
    pub const USUAL: Hatch = Hatch {
        style: HatchStyle::Grid90,
        width: 10.0,
        grid: 30.0,
    };
}

/// How a pour joins copper of its own net, by kind of object.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PourConnect {
    pub th_pads: Join,
    pub smd_pads: Join,
    pub vias: Join,
}

/// One way of joining a pour to a pad or via.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Join {
    /// Copper all round.
    Direct,
    /// An air gap round the land, crossed by spokes (thermal relief).
    Relief {
        /// Air gap (mil).
        gap: f64,
        /// Spoke width (mil).
        width: f64,
        /// Number of spokes: 2 or 4 (or 1 to 8).
        spokes: u32,
        /// Spokes at 45° instead of along the land's axes.
        diagonal: bool,
    },
    /// Not joined: the pour keeps the air gap all round.
    None {
        /// Air gap (mil).
        gap: f64,
    },
}

impl Join {
    pub const RELIEF: Join = Join::Relief {
        gap: 10.0,
        width: 10.0,
        spokes: 4,
        diagonal: false,
    };
}

impl PourConnect {
    /// Thermal reliefs on through-hole pads, direct to surface pads and
    /// vias: the usual choice for a ground pour.
    pub const USUAL: PourConnect = PourConnect {
        th_pads: Join::RELIEF,
        smd_pads: Join::Direct,
        vias: Join::Direct,
    };
}

fn no_area(v: &f64) -> bool {
    *v == 0.0
}

/// Physical content of a board.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Geometry {
    /// Board outline as a closed polygon.
    pub outline: Vec<Point>,
    pub tracks: Vec<Track>,
    pub arcs: Vec<Arc>,
    pub vias: Vec<Via>,
    pub pads: Vec<Pad>,
    #[serde(default)]
    pub polygons: Vec<Polygon>,
    /// Filled shapes on layers other than copper: solder mask and paste
    /// openings, silkscreen and mechanical areas.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub areas: Vec<Polygon>,
    /// Pour outlines, for pouring again after edits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pours: Vec<Pour>,
    /// Areas pours leave empty on their layer (Altium polygon cutouts);
    /// `AllCopper` keeps every layer empty there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cutouts: Vec<Polygon>,
    /// Openings milled through the board inside its outline (a panel's
    /// gaps between boards, a board's own slots), each a closed ring.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<Vec<Point>>,
    /// True when pads and vias carry their copper layer by layer (`stack`,
    /// `rings`), as boards rebuilt from fabrication data do: a pad or via
    /// without that list then has the same copper on every layer it spans.
    /// False when the source did not say, and unused inner pads may be gone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub per_layer_copper: bool,
    /// 3D models of parts as the source stores them (STEP text). A Trace
    /// board's file keeps them compressed, beside the board (`file.rs`).
    #[serde(skip)]
    pub models: Vec<Model3d>,
    /// Where each part's 3D model sits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bodies: Vec<Body3d>,
    /// What the strokes of placed text and dimensions say (see `note`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<crate::note::Note>,
    /// Altium's own dimensions were read into `notes`. A design kept from
    /// before Trace read them does not say, and saving it over its Altium
    /// file must not take them as deleted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dims_read: bool,
}

/// A part's 3D model file.
#[derive(Clone, Debug)]
pub struct Model3d {
    pub name: String,
    /// STEP file contents.
    pub step: std::sync::Arc<Vec<u8>>,
}

/// One placement of a 3D model on the board.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Body3d {
    pub component: Option<u32>,
    /// Index into `Geometry::models`.
    pub model: u32,
    /// Model origin on the board.
    pub at: Point,
    /// Rotation about the board normal, degrees counter-clockwise.
    pub rotation_deg: f64,
    /// The model's own rotation about its x, y and z axes, degrees, applied
    /// in that order before it is placed. The last holds the part's own turn:
    /// added on the top, taken off on the bottom (see `Move::model_turn`).
    pub model_rotation_deg: [f64; 3],
    /// Height of the model origin above the board surface.
    pub standoff: Length,
    /// On the bottom side, seen through the board.
    pub bottom: bool,
    pub opacity: f32,
    /// An extruded body (Altium's simple body) instead of a model: then
    /// `model` is `u32::MAX`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extruded: Option<Extrusion>,
}

/// A part body drawn as its outline raised from `lo` to `hi` above the
/// board surface (below it on the bottom).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Extrusion {
    /// Outline in mil, relative to `Body3d::at`, before `rotation_deg`.
    pub outline: Vec<[f64; 2]>,
    pub lo: Length,
    pub hi: Length,
    pub color: [u8; 3],
}

fn ring_area(v: &[[f64; 2]]) -> f64 {
    let n = v.len();
    (0..n)
        .map(|i| {
            let (a, b) = (v[i], v[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

/// Points in mm, closing point dropped, turned counter-clockwise.
fn ccw(pts: &[Point]) -> Vec<[f64; 2]> {
    let mut v: Vec<[f64; 2]> = pts.iter().map(|p| [p.x.mm(), p.y.mm()]).collect();
    if v.len() > 1 && v.first() == v.last() {
        v.pop();
    }
    if ring_area(&v) < 0.0 {
        v.reverse();
    }
    v
}

/// One outline with its holes joined in through zero-width cuts, the form
/// KiCad keeps zone fills in.
pub fn fracture(outline: &[Point], holes: &[Vec<Point>]) -> Vec<[f64; 2]> {
    let mut out = ccw(outline);
    let mut hs: Vec<Vec<[f64; 2]>> = holes
        .iter()
        .filter(|h| h.len() >= 3)
        .map(|h| {
            let mut v = ccw(h);
            v.reverse(); // holes run clockwise
            v
        })
        .collect();
    // Leftmost holes first, so a cut drawn to the left never crosses a hole
    // that has not been joined yet.
    let left = |h: &Vec<[f64; 2]>| h.iter().map(|p| p[0]).fold(f64::MAX, f64::min);
    hs.sort_by(|a, b| left(a).total_cmp(&left(b)));
    for h in hs {
        let (hi, p) = h
            .iter()
            .enumerate()
            .min_by(|a, b| a.1[0].total_cmp(&b.1[0]))
            .map(|(i, p)| (i, *p))
            .unwrap();
        // Nearest edge of the current outline straight to the left of p.
        let mut best: Option<(f64, usize, [f64; 2])> = None;
        for i in 0..out.len() {
            let (a, b) = (out[i], out[(i + 1) % out.len()]);
            if (a[1] > p[1]) == (b[1] > p[1]) {
                continue;
            }
            let t = (p[1] - a[1]) / (b[1] - a[1]);
            let x = a[0] + t * (b[0] - a[0]);
            if x <= p[0] && best.is_none_or(|bb| p[0] - x < bb.0) {
                best = Some((p[0] - x, i, [x, p[1]]));
            }
        }
        let Some((_, i, q)) = best else { continue };
        let mut joined = Vec::with_capacity(out.len() + h.len() + 3);
        joined.extend_from_slice(&out[..=i]);
        joined.push(q);
        for k in 0..=h.len() {
            joined.push(h[(hi + k) % h.len()]);
        }
        joined.push(q);
        joined.extend_from_slice(&out[i + 1..]);
        out = joined;
    }
    out
}

/// A rounded rectangle centred on `at`, as an outline in board coordinates
/// with each corner flattened to short chords (for pads Altium draws with
/// rounded corners).
pub fn round_rect(
    at: Point,
    sx: Length,
    sy: Length,
    rotation_deg: f64,
    radius: Length,
) -> Vec<Point> {
    let (hx, hy) = (sx.0 as f64 / 2.0, sy.0 as f64 / 2.0);
    let r = (radius.0 as f64).clamp(0.0, hx.min(hy));
    let (s, c) = rotation_deg.to_radians().sin_cos();
    let mut out = Vec::with_capacity(28);
    // Corner centres counter-clockwise from the top right.
    let corners = [
        (hx - r, hy - r, 0.0),
        (-(hx - r), hy - r, 90.0),
        (-(hx - r), -(hy - r), 180.0),
        (hx - r, -(hy - r), 270.0),
    ];
    for (cx, cy, a0) in corners {
        for k in 0..=6 {
            let a = (a0 + 15.0 * k as f64).to_radians();
            let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
            out.push(Point {
                x: Length(at.x.0 + (x * c - y * s).round() as i64),
                y: Length(at.y.0 + (x * s + y * c).round() as i64),
            });
        }
    }
    out.dedup();
    out
}

/// An area grown (positive `d`) or shrunk (negative) by `d`, with sharp
/// corners: what a mask or paste opening of an area is. May split into
/// several areas, or vanish.
pub fn offset_area(
    outline: &[Point],
    holes: &[Vec<Point>],
    d: Length,
) -> Vec<(Vec<Point>, Vec<Vec<Point>>)> {
    use i_overlay::mesh::outline::offset::OutlineOffset;
    use i_overlay::mesh::style::{LineJoin, OutlineStyle};
    let ring = |pts: &[Point], ccw: bool| -> Vec<[f64; 2]> {
        let mut v: Vec<[f64; 2]> = pts
            .iter()
            .map(|p| [p.x.0 as f64 / 1000.0, p.y.0 as f64 / 1000.0])
            .collect();
        if v.len() > 1 && v.first() == v.last() {
            v.pop();
        }
        if (ring_area(&v) > 0.0) != ccw {
            v.reverse();
        }
        v
    };
    let back = |v: Vec<[f64; 2]>| -> Vec<Point> {
        v.into_iter()
            .map(|p| Point {
                x: Length((p[0] * 1000.0).round() as i64),
                y: Length((p[1] * 1000.0).round() as i64),
            })
            .collect()
    };
    if outline.len() < 3 {
        return Vec::new();
    }
    if d.0 == 0 {
        return vec![(outline.to_vec(), holes.to_vec())];
    }
    let mut shape = vec![ring(outline, true)];
    shape.extend(
        holes
            .iter()
            .filter(|h| h.len() >= 3)
            .map(|h| ring(h, false)),
    );
    let style = OutlineStyle::new(d.0 as f64 / 1000.0).line_join(LineJoin::Miter(0.1));
    shape
        .outline(&style)
        .into_iter()
        .filter(|s| !s.is_empty() && s[0].len() >= 3)
        .map(|mut s| {
            let o = back(s.remove(0));
            (o, s.into_iter().map(back).collect())
        })
        .collect()
}

#[cfg(test)]
mod offset_tests {
    use super::*;

    #[test]
    fn grows_and_shrinks_a_square() {
        let p = |x: f64, y: f64| Point {
            x: Length::from_mm(x),
            y: Length::from_mm(y),
        };
        let sq = vec![p(0.0, 0.0), p(2.0, 0.0), p(2.0, 2.0), p(0.0, 2.0)];
        let area = |v: &[Point]| {
            let r: Vec<[f64; 2]> = v.iter().map(|q| [q.x.mm(), q.y.mm()]).collect();
            ring_area(&r).abs()
        };
        let g = offset_area(&sq, &[], Length::from_mm(0.5));
        assert_eq!(g.len(), 1);
        assert!((area(&g[0].0) - 9.0).abs() < 1e-3, "{}", area(&g[0].0));
        let s = offset_area(&sq, &[], Length::from_mm(-0.5));
        assert!((area(&s[0].0) - 1.0).abs() < 1e-3);
        assert!(offset_area(&sq, &[], Length::from_mm(-1.5)).is_empty());
    }
}
