use crate::Length;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Board {
    pub stackup: Stackup,
    pub nets: Vec<Net>,
    pub net_classes: Vec<NetClass>,
    pub diff_pair_classes: Vec<NetClass>,
    pub diff_pairs: Vec<DiffPair>,
    pub components: Vec<Component>,
    /// Component classes: their names and the designators in each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub component_classes: Vec<NetClass>,
    pub rules: Vec<Rule>,
    pub stats: BoardStats,
    pub geometry: crate::Geometry,
    /// Set on a panel Trace made: copies of one board, numbered copy by
    /// copy, so rules written for the board apply to every copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<PanelOf>,
    /// Assembly variants: parts left off or changed in each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<crate::variant::Variant>,
    /// The variant outputs (BOM, pick and place, assembly drawing, STEP)
    /// are made for; `None` is the board as designed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<usize>,
    /// Parts marked as net ties (designators), besides those named as one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub net_ties: Vec<String>,
    /// Rigid-flex: areas with their own layers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<crate::flex::Zone>,
    /// Rigid-flex: where the flex folds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bends: Vec<crate::flex::Bend>,
    /// Plated board edges: copper over the edge from top to bottom copper.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edge_plating: Vec<EdgePlating>,
    /// Copper coins pressed into the board (heat sinks under parts).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coins: Vec<Coin>,
    /// The metal enclosure the board sits in, for the 3D field solvers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enclosure: Option<Enclosure>,
    /// Bond wires (chip and wire): bare dies joined to the board's pads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bonds: Vec<WireBond>,
    /// The 3D colours the source board was saved with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look3d: Option<Look3d>,
    /// Unions: parts that move as one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unions: Vec<crate::union::Union>,
    /// The board's Output Job (the default one when none is saved).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_job: Option<crate::outjob::OutputJob>,
    /// The Constraint Manager's groups, once changed from those the design
    /// rules give.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constraints: Option<crate::constraints::ConstraintSet>,
    /// The impedance window's stack-up and targets, as the app keeps them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impedance: Option<serde_json::Value>,
}

/// Board colours for the 3D view, as the design tool had them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Look3d {
    pub mask: [u8; 3],
    pub silk: [u8; 3],
}

/// A plated stretch of the board's edge, from `from` to `to` along the
/// outline (a straight run), its copper on `net` (ground, as a rule).
/// `band` is how far the plating's bare copper (no solder mask, gold
/// finished) runs in from the edge on the top and bottom faces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgePlating {
    pub from: crate::Point,
    pub to: crate::Point,
    pub net: Option<u32>,
    #[serde(default = "EdgePlating::default_band")]
    pub band: crate::Length,
}

impl EdgePlating {
    /// 1 mm of bare copper in from the edge on each face.
    pub fn default_band() -> crate::Length {
        crate::Length::from_mm(1.0)
    }

    /// The band of bare copper on a face as a closed quad: from the edge
    /// (`outline` is the board's) in by `band + extra`. `None` when the
    /// run is not on the outline, or has no length or no band.
    pub fn band_quad(
        &self,
        outline: &[crate::Point],
        extra: crate::Length,
    ) -> Option<[crate::Point; 4]> {
        let w = (self.band.0 + extra.0) as f64;
        let (a, b) = (self.from, self.to);
        let (dx, dy) = ((b.x.0 - a.x.0) as f64, (b.y.0 - a.y.0) as f64);
        let l = dx.hypot(dy);
        let n = outline.len();
        if w <= 0.0 || l < 1.0 || n < 3 {
            return None;
        }
        let on = |p: crate::Point, s: crate::Point, e: crate::Point| {
            let (ux, uy) = ((e.x.0 - s.x.0) as f64, (e.y.0 - s.y.0) as f64);
            let (px, py) = ((p.x.0 - s.x.0) as f64, (p.y.0 - s.y.0) as f64);
            let len = ux.hypot(uy).max(1.0);
            let t = (px * ux + py * uy) / (len * len);
            (px * uy - py * ux).abs() / len <= 1000.0 && (-1e-6..=1.0 + 1e-6).contains(&t)
        };
        let along = (0..n).find_map(|i| {
            let (s, e) = (outline[i], outline[(i + 1) % n]);
            (on(a, s, e) && on(b, s, e))
                .then(|| (((e.x.0 - s.x.0) as f64) * dx + ((e.y.0 - s.y.0) as f64) * dy).signum())
        })?;
        let area: f64 = (0..n)
            .map(|i| {
                let (p, q) = (outline[i], outline[(i + 1) % n]);
                p.x.0 as f64 * q.y.0 as f64 - q.x.0 as f64 * p.y.0 as f64
            })
            .sum();
        // Inward: to the left of an anticlockwise outline's runs.
        let k = area.signum() * along * w / l;
        let (ix, iy) = ((-dy * k).round() as i64, (dx * k).round() as i64);
        let shift = |p: crate::Point| crate::Point {
            x: crate::Length(p.x.0 + ix),
            y: crate::Length(p.y.0 + iy),
        };
        Some([a, b, shift(b), shift(a)])
    }
}

/// What a bond wire is made of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BondMetal {
    #[default]
    Gold,
    Aluminium,
    Copper,
}

impl BondMetal {
    pub const ALL: [BondMetal; 3] = [BondMetal::Gold, BondMetal::Aluminium, BondMetal::Copper];

    pub fn name(self) -> &'static str {
        match self {
            BondMetal::Gold => "Gold",
            BondMetal::Aluminium => "Aluminium",
            BondMetal::Copper => "Copper",
        }
    }

    /// Resistivity at 20 C, ohm metres.
    pub fn resistivity(self) -> f64 {
        match self {
            BondMetal::Gold => 2.44e-8,
            BondMetal::Aluminium => 2.82e-8,
            BondMetal::Copper => 1.68e-8,
        }
    }
}

/// A bond wire from `from` (a pad on a bare die, `die_mm` above the board's
/// top copper) to `to` (a pad on the board), `diameter` thick, rising
/// `loop_mm` above its higher end on the way. A ball bond at `from`, a
/// wedge (stitch) at `to`, as wire bonders make them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireBond {
    pub from: crate::Point,
    pub to: crate::Point,
    pub net: Option<u32>,
    pub diameter: crate::Length,
    #[serde(default)]
    pub metal: BondMetal,
    pub loop_mm: f64,
    pub die_mm: f64,
}

impl WireBond {
    /// A 25 um (1 mil) gold wire with a 0.15 mm loop from a 0.1 mm die,
    /// the usual RF chip-and-wire bond.
    pub fn new(from: crate::Point, to: crate::Point, net: Option<u32>) -> WireBond {
        WireBond {
            from,
            to,
            net,
            diameter: crate::Length::from_mm(0.025),
            metal: BondMetal::Gold,
            loop_mm: 0.15,
            die_mm: 0.1,
        }
    }

    /// The wire's centre line, mm, x and y on the board, z up from the
    /// board's top copper: up from the ball, over the loop and down to the
    /// wedge (a cubic Bezier through the loop's top), `n` + 1 points.
    pub fn path(&self, n: usize) -> Vec<[f64; 3]> {
        let n = n.max(2);
        let a = [self.from.x.mm(), self.from.y.mm(), self.die_mm.max(0.0)];
        let b = [self.to.x.mm(), self.to.y.mm(), 0.0];
        let top = a[2].max(b[2]) + self.loop_mm.max(0.0);
        // The ball end rises nearly straight, the wedge end comes in low:
        // the bonder's usual shape.
        let c1 = [
            a[0] + (b[0] - a[0]) * 0.1,
            a[1] + (b[1] - a[1]) * 0.1,
            top * 4.0 / 3.0,
        ];
        let c2 = [
            a[0] + (b[0] - a[0]) * 0.55,
            a[1] + (b[1] - a[1]) * 0.55,
            top * 4.0 / 3.0,
        ];
        (0..=n)
            .map(|i| {
                let t = i as f64 / n as f64;
                let u = 1.0 - t;
                let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                std::array::from_fn(|k| w[0] * a[k] + w[1] * c1[k] + w[2] * c2[k] + w[3] * b[k])
            })
            .collect()
    }

    /// The wire's length along its loop, mm.
    pub fn length_mm(&self) -> f64 {
        self.path(64)
            .windows(2)
            .map(|w| {
                let d: [f64; 3] = std::array::from_fn(|k| w[1][k] - w[0][k]);
                (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
            })
            .sum()
    }

    /// Self-inductance, nH: a straight round wire of the loop's length
    /// (Grover: 0.2 l (ln(2l/r) - 0.75), l and r in mm). Real loops read a
    /// few percent lower; about 1 nH per mm for a 25 um wire.
    pub fn inductance_nh(&self) -> f64 {
        let l = self.length_mm();
        let r = self.diameter.mm() / 2.0;
        if l <= 0.0 || r <= 0.0 {
            return 0.0;
        }
        (0.2 * l * ((2.0 * l / r).ln() - 0.75)).max(0.0)
    }

    /// DC resistance, milliohms.
    pub fn resistance_mohm(&self) -> f64 {
        let r = self.diameter.mm() / 2.0 * 1e-3;
        if r <= 0.0 {
            return 0.0;
        }
        self.metal.resistivity() * self.length_mm() * 1e-3 / (std::f64::consts::PI * r * r) * 1e3
    }
}

/// A copper coin: solid copper through the board under `outline`, from
/// copper layer `top` down to copper layer `bottom` (0 the top layer),
/// joined to the copper of `net` on the layers it passes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Coin {
    pub outline: Vec<crate::Point>,
    pub top: u8,
    pub bottom: u8,
    pub net: Option<u32>,
}

/// A metal box round the board: its lid `lid_mm` over the top copper, its
/// floor `floor_mm` under the bottom copper, its walls `gap_mm` clear of
/// the board's outline all round.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Enclosure {
    pub lid_mm: f64,
    pub floor_mm: f64,
    pub gap_mm: f64,
}

/// How a panel's nets and parts follow from its board: `nets` nets and
/// `parts` parts per copy, copies after the first named with `_2`, `_3`...
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelOf {
    pub copies: u32,
    pub nets: u32,
    pub parts: u32,
}

impl PanelOf {
    /// The board's own name for net or part `i` named `name` in the panel.
    pub fn base<'a>(&self, name: &'a str, i: usize, per_copy: u32) -> &'a str {
        let k = if per_copy == 0 {
            0
        } else {
            i / per_copy as usize
        };
        if k == 0 {
            return name;
        }
        name.strip_suffix(&format!("_{}", k + 1)).unwrap_or(name)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BoardStats {
    pub tracks: usize,
    pub vias: usize,
    pub pads: usize,
    pub polygons: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Stackup {
    /// Top to bottom.
    pub layers: Vec<StackLayer>,
}

impl Stackup {
    pub fn copper_layers(&self) -> impl Iterator<Item = &StackLayer> {
        self.layers
            .iter()
            .filter(|l| matches!(l.kind, LayerKind::Copper))
    }
    pub fn total_thickness(&self) -> Length {
        Length(self.layers.iter().map(|l| l.thickness.0).sum())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StackLayer {
    pub name: String,
    /// Layer number in the source file, kept so primitives can be matched up.
    #[serde(skip)]
    pub altium_id: Option<u8>,
    pub kind: LayerKind,
    pub thickness: Length,
    /// Relative permittivity, for dielectric and mask layers.
    pub dielectric_constant: Option<f64>,
    /// Loss tangent (Df), for dielectric and mask layers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loss_tangent: Option<f64>,
    /// Surface roughness of copper layers, RMS, micrometres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness_um: Option<f64>,
    pub material: Option<String>,
    /// Frequency (GHz) the permittivity and loss tangent are given at:
    /// with it, a dielectric follows the Djordjevic-Sarkar wideband model
    /// from there; without it, they hold at every frequency.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_ghz: Option<f64>,
    /// Etch factor of a copper layer (thickness over the undercut on each
    /// side): its tracks are trapezoids, narrower on the etched face.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etch_factor: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayerKind {
    Copper,
    Dielectric,
    SolderMask,
    Silkscreen,
    Paste,
    Other,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Net {
    pub name: String,
    /// Total length of copper tracks and arcs on this net.
    pub routed_length: Length,
    /// Vertical length through via barrels, between the layers actually used.
    pub via_length: Length,
    /// The way inside its parts (their pads' `delay_ps`), as so much track
    /// of this net; nothing while it has none.
    #[serde(default)]
    pub inside_length: Length,
    pub vias: usize,
    pub pads: usize,
    /// Separate copper islands joining this net's pads; 1 means fully routed.
    pub pieces: usize,
    /// A pour of this net had no copper when the board was read, so the
    /// net may be open only until it is poured.
    pub has_pour: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiffPair {
    pub name: String,
    pub positive: String,
    pub negative: String,
}

impl Board {
    pub fn net(&self, name: &str) -> Option<&Net> {
        self.nets.iter().find(|n| n.name == name)
    }
}

impl Net {
    /// Track, arc and via barrel length together, and the way inside its parts.
    pub fn total_length(&self) -> Length {
        Length(self.routed_length.0 + self.via_length.0 + self.inside_length.0)
    }
    /// True when some of the net's pads are still to be joined.
    pub fn is_open(&self) -> bool {
        !self.is_complete()
    }

    /// True when every pad of the net is joined by copper.
    pub fn is_complete(&self) -> bool {
        self.pads < 2 || self.pieces <= 1
    }
}

impl Stackup {
    /// Depth of the centre of each copper layer below the top surface, top first.
    pub fn copper_depths(&self) -> Vec<Length> {
        let mut depth = 0i64;
        let mut out = Vec::new();
        for l in &self.layers {
            if l.kind == LayerKind::Copper {
                out.push(Length(depth + l.thickness.0 / 2));
            }
            if matches!(l.kind, LayerKind::Copper | LayerKind::Dielectric) {
                depth += l.thickness.0;
            }
        }
        out
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetClass {
    pub name: String,
    pub members: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    Top,
    Bottom,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Component {
    pub designator: String,
    pub footprint: String,
    pub library_ref: Option<String>,
    pub x: Length,
    pub y: Length,
    pub rotation_deg: f64,
    pub side: Side,
    /// Schematic sheet the part came from.
    pub sheet: Option<String>,
    /// The part's parameters (value, part number, manufacturer,
    /// description...), as the source names them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
    /// Not to be moved, turned or deleted by hand.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

impl Component {
    /// The first parameter present of `names`, compared without case.
    pub fn param(&self, names: &[&str]) -> Option<&str> {
        names.iter().find_map(|n| {
            self.params
                .iter()
                .find(|(k, v)| k.eq_ignore_ascii_case(n) && !v.trim().is_empty())
                .map(|(_, v)| v.as_str())
        })
    }
}

/// A design rule, kept close to its source so nothing is lost on import.
/// The constraint manager maps known kinds onto typed constraints.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub kind: String,
    pub name: String,
    pub enabled: bool,
    pub priority: i64,
    pub scope: Vec<String>,
    pub params: BTreeMap<String, String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bond_wire_has_about_a_nanohenry_per_mm() {
        let b = WireBond::new(
            crate::Point::mil(0.0, 0.0),
            crate::Point {
                x: crate::Length::from_mm(1.0),
                y: crate::Length(0),
            },
            None,
        );
        let path = b.path(16);
        assert_eq!(path.len(), 17);
        // Starts on the die, ends on the board, rises over the loop.
        assert!((path[0][2] - 0.1).abs() < 1e-9 && path[16][2].abs() < 1e-9);
        assert!(path.iter().map(|p| p[2]).fold(0.0, f64::max) > 0.2);
        let l = b.length_mm();
        assert!((1.05..1.4).contains(&l), "{l}");
        let nh = b.inductance_nh();
        assert!((0.8..1.3).contains(&nh), "{nh}");
        // 25 um gold, about 50 milliohm per mm.
        let r = b.resistance_mohm();
        assert!((45.0..75.0).contains(&r), "{r}");
    }
}
