//! Design rule check: clearance between copper of different nets, shorts,
//! track widths and nets left unrouted, against the board's own rules; and
//! the manufacturing rules (hole size and spacing, annular ring, solder
//! mask slivers, silkscreen over mask openings, copper near the board
//! edge), in `fab`.
//!
//! Rule scopes are read as Altium query expressions: nets, classes and
//! pairs (`InNet`, `InNetClass`, `InDifferentialPair`, ...), kinds of
//! object (`IsTrack`, `IsVia`, `IsPad`, `InPolygon`, ...), parts
//! (`InComponent`, `HasFootprint`, `InComponentClass`), `OnLayer`,
//! `HoleSize`, and rooms (`WithinRoom`, `TouchesRoom`, from the board's
//! room definitions). Each rule is first judged by net and kind of object;
//! where that cannot decide, on the two objects themselves. A term Trace
//! cannot judge leaves the rule as a maybe, and the smaller gap wins.

use crate::route::{inside, land, pt, seg_seg, Shape, P};
use crate::{Board, LayerRef, Length, Rule};
use std::collections::{HashMap, HashSet};

#[path = "drc_fab.rs"]
mod fab;
pub(crate) use fab::{part_outlines, silk_strokes};
#[path = "drc_more.rs"]
mod more;
#[path = "drc_si.rs"]
pub(crate) mod si;
pub use fab::{
    height_rules, mask_rule, outline_gap, part_room, part_rooms, HeightRule, MaskRule, PartRoom,
};
pub use si::{GAP_RUN, PARALLEL_LIMIT};

/// The kinds of copper object rules tell apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Obj {
    Track,
    Arc,
    Via,
    SmdPad,
    ThPad,
    Pour,
    Region,
    Hole,
    /// A whole part, as placement rules see it.
    Part,
    /// A keepout, for rules that name them (`IsKeepout`).
    Keepout,
}

impl Obj {
    pub fn label(self) -> &'static str {
        match self {
            Obj::Track => "track",
            Obj::Arc => "arc",
            Obj::Via => "via",
            Obj::SmdPad => "SMD pad",
            Obj::ThPad => "through-hole pad",
            Obj::Pour => "pour",
            Obj::Region => "copper region",
            Obj::Keepout => "keepout",
            Obj::Hole => "hole",
            Obj::Part => "part",
        }
    }
    /// Name in Altium's per-object clearance table.
    fn altium(self) -> &'static str {
        match self {
            Obj::Track => "Track",
            Obj::Arc => "Arc",
            Obj::Via => "Via",
            Obj::SmdPad => "SMDPad",
            Obj::ThPad => "THPad",
            Obj::Pour => "Poly",
            Obj::Region => "Region",
            Obj::Keepout => "Keepout",
            Obj::Hole => "Hole",
            Obj::Part => "Component",
        }
    }
    const ALL: [Obj; 9] = [
        Obj::Track,
        Obj::Arc,
        Obj::Via,
        Obj::SmdPad,
        Obj::ThPad,
        Obj::Pour,
        Obj::Region,
        Obj::Hole,
        Obj::Keepout,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Clearance,
    Short,
    Width,
    /// Copper closer to the board edge than its rule allows.
    BoardEdge,
    /// Copper in a keepout, or nearer to it than the clearance.
    Keepout,
    HoleToHole,
    AnnularRing,
    HoleSize,
    /// A strip of solder mask between two openings too thin to stay on.
    MaskSliver,
    /// Silkscreen on or too near a solder mask opening.
    SilkToMask,
    /// Silkscreen of one part on or too near another's.
    SilkToSilk,
    /// Two parts on the same side closer than their rule allows.
    PartClearance,
    /// A track over a void or a split in the planes next to it.
    ReturnPath,
    /// Two nets running side by side too close for too long.
    Crosstalk,
    /// A via stub longer than its rule allows.
    ViaStub,
    /// A backdrill that cuts its via's own connection, or comes too close
    /// to other copper on the layers it drills through.
    Backdrill,
    /// A bond wire off its pad, on the wrong net, too long, or too near
    /// another wire.
    WireBond,
    /// A part taller or lower than its Height rule.
    Height,
    /// A track end joined to nothing.
    NetAntennae,
    /// A bend too close to the surface pad the track leaves.
    SmdToCorner,
    /// A track too wide for the surface pad it leaves.
    SmdNeckDown,
    /// A via inside a surface pad.
    ViasUnderSmd,
    /// More vias than the Maximum Via Count rule allows.
    ViaCount,
    /// A via outside the Routing Via Style sizes.
    ViaStyle,
    /// Two tracks meeting at too sharp an angle.
    AcuteAngle,
    /// A net routed shorter or longer than its Length rule.
    Length,
    /// A pour with no copper (changed, never poured).
    Unpoured,
    /// Copper of another net on a plated edge's band, or a plated edge
    /// off the outline.
    EdgePlating,
    /// Copper on a layer that its place on the board does not have (a step
    /// or a rigid-flex zone).
    MissingLayer,
    Unrouted,
}

impl Kind {
    pub const ALL: [Kind; 30] = [
        Kind::Short,
        Kind::Clearance,
        Kind::Width,
        Kind::BoardEdge,
        Kind::Keepout,
        Kind::HoleToHole,
        Kind::AnnularRing,
        Kind::HoleSize,
        Kind::MaskSliver,
        Kind::SilkToMask,
        Kind::SilkToSilk,
        Kind::PartClearance,
        Kind::ReturnPath,
        Kind::Crosstalk,
        Kind::ViaStub,
        Kind::Backdrill,
        Kind::WireBond,
        Kind::Height,
        Kind::NetAntennae,
        Kind::SmdToCorner,
        Kind::SmdNeckDown,
        Kind::ViasUnderSmd,
        Kind::ViaCount,
        Kind::ViaStyle,
        Kind::AcuteAngle,
        Kind::Length,
        Kind::Unpoured,
        Kind::EdgePlating,
        Kind::MissingLayer,
        Kind::Unrouted,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Kind::Clearance => "Clearance",
            Kind::Short => "Short circuit",
            Kind::Width => "Width",
            Kind::BoardEdge => "Board edge",
            Kind::Keepout => "Keepout",
            Kind::HoleToHole => "Hole to hole",
            Kind::AnnularRing => "Annular ring",
            Kind::HoleSize => "Hole size",
            Kind::MaskSliver => "Mask sliver",
            Kind::SilkToMask => "Silk to mask",
            Kind::SilkToSilk => "Silk to silk",
            Kind::PartClearance => "Part clearance",
            Kind::ReturnPath => "Return path",
            Kind::Crosstalk => "Crosstalk",
            Kind::ViaStub => "Via stub",
            Kind::Backdrill => "Backdrill",
            Kind::WireBond => "Wire bond",
            Kind::Height => "Height",
            Kind::NetAntennae => "Net antennae",
            Kind::SmdToCorner => "SMD to corner",
            Kind::SmdNeckDown => "SMD neck-down",
            Kind::ViasUnderSmd => "Vias under SMD",
            Kind::ViaCount => "Via count",
            Kind::ViaStyle => "Via style",
            Kind::AcuteAngle => "Acute angle",
            Kind::Length => "Length",
            Kind::Unpoured => "Modified polygon",
            Kind::EdgePlating => "Plated edge",
            Kind::MissingLayer => "Missing layer",
            Kind::Unrouted => "Unrouted net",
        }
    }
    /// A manufacturing rule rather than an electrical one.
    pub fn is_fab(self) -> bool {
        matches!(
            self,
            Kind::BoardEdge
                | Kind::HoleToHole
                | Kind::AnnularRing
                | Kind::HoleSize
                | Kind::MaskSliver
                | Kind::SilkToMask
                | Kind::SilkToSilk
                | Kind::PartClearance
                | Kind::Backdrill
                | Kind::WireBond
                | Kind::Height
                | Kind::NetAntennae
                | Kind::SmdToCorner
                | Kind::SmdNeckDown
                | Kind::ViasUnderSmd
                | Kind::AcuteAngle
                | Kind::EdgePlating
                | Kind::MissingLayer
        )
    }
}

/// The board item a violation is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Item {
    Track(usize),
    Arc(usize),
    Via(usize),
    Pad(usize),
    Polygon(usize),
    /// A filled shape off copper (`Geometry::areas`), such as a solder
    /// mask opening drawn by hand.
    Area(usize),
    /// A whole part (`Board::components`).
    Part(usize),
    /// A bond wire (`Board::bonds`).
    Bond(usize),
}

#[derive(Clone, Debug)]
pub struct Violation {
    pub kind: Kind,
    /// Copper layer, `None` when it is not on one layer.
    pub layer: Option<u8>,
    /// Where to look, in mil.
    pub at: P,
    pub nets: [Option<u32>; 2],
    pub items: [Option<Item>; 2],
    pub objects: [Option<Obj>; 2],
    /// What was found and what the rule asks for, in mil.
    pub found: f64,
    pub need: f64,
    pub rule: String,
}

// ---------------------------------------------------------------- scopes

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Word(String),
    Str(String),
    Open,
    Close,
    Other(char),
}

fn tokens(s: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            ' ' | '\t' | '\r' | '\n' => i += 1,
            '(' => {
                out.push(Tok::Open);
                i += 1;
            }
            ')' => {
                out.push(Tok::Close);
                i += 1;
            }
            '\'' | '"' => {
                let q = c[i];
                let start = i + 1;
                i += 1;
                while i < c.len() && c[i] != q {
                    i += 1;
                }
                out.push(Tok::Str(c[start..i.min(c.len())].iter().collect()));
                i += 1;
            }
            ch if ch.is_alphanumeric() || ch == '_' => {
                let start = i;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                    i += 1;
                }
                out.push(Tok::Word(c[start..i].iter().collect()));
            }
            ch => {
                out.push(Tok::Other(ch));
                i += 1;
            }
        }
    }
    out
}

/// The part an object belongs to, as far as a scope can ask.
#[derive(Clone, Copy)]
enum Part<'a> {
    /// Not known here: terms about parts are left undecided.
    Unknown,
    /// Belongs to no part.
    Free,
    In {
        designator: &'a str,
        footprint: &'a str,
        classes: &'a [String],
        /// Whether any of its pads has a hole.
        thru: bool,
        /// Whether it sits on the bottom side.
        bottom: bool,
    },
}

/// What a scope term is judged on.
struct Subject<'a> {
    net: &'a str,
    obj: Obj,
    classes: &'a [String],
    pair: Option<&'a str>,
    pair_classes: &'a [String],
    part: Part<'a>,
    /// The object's hole (mil), for `HoleSize` comparisons.
    hole: Option<f64>,
    /// The copper layer's name, for `OnLayer`.
    layer: Option<&'a str>,
    /// The object's extent (mil), for `WithinRoom` and `TouchesRoom`.
    bbox: Option<[f64; 4]>,
    rooms: &'a [Room],
}

/// The board's rooms (Altium room definitions): each name and outline in
/// mil, for drawing.
pub fn rooms(board: &Board) -> Vec<(String, Vec<[f64; 2]>)> {
    Room::all(board)
        .into_iter()
        .map(|r| (r.name, r.ring))
        .collect()
}

/// Clearance rules the routers keep between two particular groups of nets
/// (net classes, nets) or inside a room, beyond one gap per net.
#[derive(Clone, Debug, Default)]
pub struct RouteGaps {
    /// (nets on one side, nets on the other, gap mil).
    pub pairs: Vec<(Vec<bool>, Vec<bool>, f64)>,
    /// (room outline and its box, nets on one side, nets on the other,
    /// gap mil): applies to copper that touches the room.
    pub rooms: Vec<RoomGap>,
}

/// A room's outline and box, the nets on each side, the gap (mil).
pub type RoomGap = (Vec<P>, [f64; 4], Vec<bool>, Vec<bool>, f64);

impl RouteGaps {
    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty() && self.rooms.is_empty()
    }

    /// The largest gap any of these rules asks.
    pub fn max_gap(&self) -> f64 {
        self.pairs
            .iter()
            .map(|p| p.2)
            .chain(self.rooms.iter().map(|r| r.4))
            .fold(0.0, f64::max)
    }

    /// The gap the rules ask between copper of `a` (being placed, its
    /// extent `bb`, mil) and copper of `b`: the largest that applies.
    pub fn between(&self, a: Option<u32>, b: Option<u32>, bb: [f64; 4]) -> f64 {
        let (Some(a), Some(b)) = (a, b) else {
            return 0.0;
        };
        let (a, b) = (a as usize, b as usize);
        let hit = |s: &[bool], t: &[bool]| {
            (s.get(a) == Some(&true) && t.get(b) == Some(&true))
                || (s.get(b) == Some(&true) && t.get(a) == Some(&true))
        };
        let mut g: f64 = 0.0;
        for (s, t, gap) in &self.pairs {
            if *gap > g && hit(s, t) {
                g = *gap;
            }
        }
        for (ring, rb, s, t, gap) in &self.rooms {
            if *gap > g
                && bb[0] <= rb[2]
                && bb[2] >= rb[0]
                && bb[1] <= rb[3]
                && bb[3] >= rb[1]
                && hit(s, t)
                && touches_ring(ring, bb)
            {
                g = *gap;
            }
        }
        g
    }
}

/// Whether a box touches a ring: a corner of either inside the other, or
/// the box's centre inside the ring.
fn touches_ring(ring: &[P], b: [f64; 4]) -> bool {
    let c = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
    crate::route::inside(c, ring)
        || [[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]]]
            .iter()
            .any(|&p| crate::route::inside(p, ring))
        || ring
            .iter()
            .any(|p| p[0] >= b[0] && p[0] <= b[2] && p[1] >= b[1] && p[1] <= b[3])
}

/// The Clearance rules that name two groups of nets (neither side `All`)
/// or a room, for the routers. Rules for one net against everything are
/// left to [`net_rules`].
pub fn route_gaps(board: &Board) -> RouteGaps {
    let mut out = RouteGaps::default();
    let gaps: Vec<&Rule> = board
        .rules
        .iter()
        .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case("Clearance"))
        .collect();
    let scope = |r: &Rule, k: usize| {
        r.scope
            .get(k)
            .map(String::as_str)
            .unwrap_or("All")
            .trim()
            .to_string()
    };
    // Most boards: one gap for everything, or per net against everything.
    if !gaps.iter().any(|r| {
        let (a, b) = (scope(r, 0), scope(r, 1));
        let all = |s: &str| s.eq_ignore_ascii_case("All");
        (!all(&a) && !all(&b))
            || a.to_ascii_lowercase().contains("room")
            || b.to_ascii_lowercase().contains("room")
    }) {
        return out;
    }
    let roomy = |s: &str| s.to_ascii_lowercase().contains("room");
    let gap_of = |r: &Rule| {
        param(r, "GAP")
            .and_then(Length::parse)
            .map(Length::mil)
            .filter(|&v| v > 0.0)
    };
    let scopes = Scopes::new(board);
    let n = board.nets.len();
    let side = |s: &str, bbox: Option<[f64; 4]>| -> Vec<bool> {
        (0..n)
            .map(|i| {
                s.eq_ignore_ascii_case("All")
                    || scopes.judge(
                        s,
                        &Thing {
                            net: Some(i as u32),
                            obj: Obj::Track,
                            component: None,
                            hole: None,
                            layer: None,
                            bbox,
                        },
                    ) == Some(true)
            })
            .collect()
    };
    let rooms = Room::all(board);
    for r in gaps {
        let Some(gap) = gap_of(r) else { continue };
        let (s0, s1) = (scope(r, 0), scope(r, 1));
        if roomy(&s0) || roomy(&s1) {
            for room in &rooms {
                // A small box well inside the room stands for copper in it.
                let c = room
                    .ring
                    .iter()
                    .fold([0.0, 0.0], |a, p| [a[0] + p[0], a[1] + p[1]])
                    .map(|v| v / room.ring.len() as f64);
                if !crate::route::inside(c, &room.ring) {
                    continue;
                }
                let bb = Some([c[0] - 0.01, c[1] - 0.01, c[0] + 0.01, c[1] + 0.01]);
                let (a, b) = (side(&s0, bb), side(&s1, bb));
                if a.iter().any(|&x| x) && b.iter().any(|&x| x) {
                    out.rooms.push((room.ring.clone(), room.bb, a, b, gap));
                }
            }
        } else if !s0.eq_ignore_ascii_case("All") && !s1.eq_ignore_ascii_case("All") {
            let (a, b) = (side(&s0, None), side(&s1, None));
            if a.iter().any(|&x| x) && b.iter().any(|&x| x) {
                out.pairs.push((a, b, gap));
            }
        }
    }
    out
}

/// An Altium room: a named area that rule scopes can ask about.
pub(crate) struct Room {
    name: String,
    ring: Vec<P>,
    bb: [f64; 4],
}

impl Room {
    /// Rooms are `RoomDefinition` rules with an outline as `VX0`/`VY0`...
    /// (arc vertices taken as corners). Disabled ones still name an area.
    fn all(board: &Board) -> Vec<Room> {
        board
            .rules
            .iter()
            .filter(|r| r.kind.eq_ignore_ascii_case("RoomDefinition"))
            .filter_map(|r| {
                let mut ring = Vec::new();
                for i in 0.. {
                    let at = |k: &str| param(r, &format!("{k}{i}")).and_then(Length::parse);
                    let (Some(x), Some(y)) = (at("VX"), at("VY")) else {
                        break;
                    };
                    ring.push([x.mil(), y.mil()]);
                }
                if ring.len() > 1 && ring.first() == ring.last() {
                    ring.pop();
                }
                (ring.len() >= 3).then(|| Room {
                    name: r.name.clone(),
                    bb: ring
                        .iter()
                        .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
                            [
                                b[0].min(p[0]),
                                b[1].min(p[1]),
                                b[2].max(p[0]),
                                b[3].max(p[1]),
                            ]
                        }),
                    ring,
                })
            })
            .collect()
    }

    fn corners(b: [f64; 4]) -> [P; 4] {
        [[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]]]
    }

    /// Whether the extent lies wholly inside the room.
    fn holds(&self, b: [f64; 4]) -> bool {
        Self::corners(b).iter().all(|&c| inside(c, &self.ring))
    }

    /// Whether the extent and the room overlap.
    fn touches(&self, b: [f64; 4]) -> bool {
        let r = self.bb;
        if b[2] < r[0] || b[0] > r[2] || b[3] < r[1] || b[1] > r[3] {
            return false;
        }
        let edges = |v: &[P]| {
            (0..v.len())
                .map(|i| (v[i], v[(i + 1) % v.len()]))
                .collect::<Vec<_>>()
        };
        let mine = Self::corners(b);
        Self::corners(b).iter().any(|&c| inside(c, &self.ring))
            || self
                .ring
                .iter()
                .any(|p| p[0] >= b[0] && p[0] <= b[2] && p[1] >= b[1] && p[1] <= b[3])
            || edges(&mine).iter().any(|e| {
                edges(&self.ring)
                    .iter()
                    .any(|f| seg_seg(e.0, e.1, f.0, f.1) <= 0.0)
            })
    }
}

/// Altium footprint patterns: `*` for any run of characters, `?` for one,
/// without case.
fn glob(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < n.len() {
        if i < p.len() && (p[i] == '?' || p[i] == n[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(st) = star {
            i = st + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    while i < p.len() && p[i] == '*' {
        i += 1;
    }
    i == p.len()
}

struct Parser<'a> {
    t: Vec<Tok>,
    i: usize,
    s: &'a Subject<'a>,
}

// Three-valued (Kleene): `None` where a term asks about something Trace
// cannot judge here, such as a room without the object's place; `false
// and unknown` is still false. A
// scope that does not parse is unknown as a whole.
type Tri = Option<bool>;

impl Parser<'_> {
    fn peek_word(&self, w: &str) -> bool {
        matches!(self.t.get(self.i), Some(Tok::Word(x)) if x.eq_ignore_ascii_case(w))
    }
    fn expr(&mut self) -> Result<Tri, ()> {
        let mut v = self.and()?;
        while self.peek_word("or") {
            self.i += 1;
            let r = self.and()?;
            v = match (v, r) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (Some(false), Some(false)) => Some(false),
                _ => None,
            };
        }
        Ok(v)
    }
    fn and(&mut self) -> Result<Tri, ()> {
        let mut v = self.unary()?;
        while self.peek_word("and") {
            self.i += 1;
            let r = self.unary()?;
            v = match (v, r) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            };
        }
        Ok(v)
    }
    fn unary(&mut self) -> Result<Tri, ()> {
        if self.peek_word("not") {
            self.i += 1;
            return self.unary().map(|v| v.map(|v| !v));
        }
        match self.t.get(self.i).cloned() {
            Some(Tok::Open) => {
                self.i += 1;
                let v = self.expr()?;
                if self.t.get(self.i) == Some(&Tok::Close) {
                    self.i += 1;
                }
                Ok(v)
            }
            Some(Tok::Word(w)) => {
                self.i += 1;
                let mut args = Vec::new();
                if self.t.get(self.i) == Some(&Tok::Open) {
                    self.i += 1;
                    while let Some(t) = self.t.get(self.i).cloned() {
                        self.i += 1;
                        match t {
                            Tok::Close => break,
                            Tok::Str(s) => args.push(s),
                            Tok::Word(s) => args.push(s),
                            _ => {}
                        }
                    }
                }
                // Comparisons: a whole part's kind and name are known
                // (`ObjectKind = 'Component'`, `Name Like 'WASHER*'`); the
                // rest (`HoleSize = 45`) are beyond these terms: skip the
                // operator and value, unknown.
                if args.is_empty() && matches!(self.t.get(self.i), Some(Tok::Other(_)))
                    || self.peek_word("like")
                {
                    let mut op = String::new();
                    let mut value = None;
                    while matches!(
                        self.t.get(self.i),
                        Some(Tok::Other(_)) | Some(Tok::Word(_)) | Some(Tok::Str(_))
                    ) && !self.peek_word("and")
                        && !self.peek_word("or")
                    {
                        match &self.t[self.i] {
                            Tok::Other(c) => op.push(*c),
                            Tok::Word(x) if value.is_none() && x.eq_ignore_ascii_case("like") => {
                                op = "like".into()
                            }
                            Tok::Str(v) | Tok::Word(v) if value.is_none() => {
                                value = Some(v.clone())
                            }
                            _ => {}
                        }
                        self.i += 1;
                    }
                    return Ok(value.and_then(|v| self.compare(&w, &op, &v)));
                }
                Ok(self.term(&w, &args))
            }
            _ => Err(()),
        }
    }
    /// A comparison a whole part can answer: its kind or its designator.
    fn compare(&self, w: &str, op: &str, v: &str) -> Tri {
        let s = self.s;
        if w.eq_ignore_ascii_case("holesize") {
            let (h, v) = (s.hole?, Length::parse(v).map(Length::mil)?);
            let e = 1e-3;
            return match op {
                "=" => Some((h - v).abs() < e),
                "<>" => Some((h - v).abs() >= e),
                "<" => Some(h < v - e),
                "<=" => Some(h <= v + e),
                ">" => Some(h > v + e),
                ">=" => Some(h >= v - e),
                _ => None,
            };
        }
        // `Net Like '*USB*'`, `Net = 'GND'`.
        if w.eq_ignore_ascii_case("net") {
            return match op {
                "like" => Some(glob(v, s.net)),
                "=" => Some(v.eq_ignore_ascii_case(s.net)),
                "<>" => Some(!v.eq_ignore_ascii_case(s.net)),
                _ => None,
            };
        }
        if s.obj != Obj::Part {
            return None;
        }
        let Part::In { designator, .. } = s.part else {
            return None;
        };
        let w = w.to_ascii_lowercase();
        let found = match w.as_str() {
            "objectkind" => v.eq_ignore_ascii_case("component"),
            // A 3D body's name: never a part's.
            "identifier" => false,
            "name" => match op {
                "like" => glob(v, designator),
                _ => v.eq_ignore_ascii_case(designator),
            },
            _ => return None,
        };
        match op {
            "=" | "like" => Some(found),
            "<>" => Some(!found),
            _ => None,
        }
    }

    fn term(&self, w: &str, args: &[String]) -> Tri {
        let s = self.s;
        let arg = args.first().map(String::as_str).unwrap_or("");
        let eq = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        let w = w.to_ascii_lowercase();
        let part = |f: &dyn Fn(&str, &str, &[String]) -> bool| match s.part {
            Part::Unknown => None,
            Part::Free => Some(false),
            Part::In {
                designator,
                footprint,
                classes,
                ..
            } => Some(f(designator, footprint, classes)),
        };
        // Whether a whole part is through-hole: only asked of parts.
        let thru = match (s.obj, s.part) {
            (Obj::Part, Part::In { thru, .. }) => Some(thru),
            _ => None,
        };
        match w.as_str() {
            "hasfootprint" => return part(&|_, f, _| glob(arg, f)),
            "incomponent" => return part(&|d, _, _| eq(d, arg)),
            "incomponentclass" => return part(&|_, _, c| c.iter().any(|c| eq(c, arg))),
            "inanycomponent" => return part(&|_, _, _| true),
            "isfree" => return part(&|_, _, _| true).map(|v| !v),
            "hasfootprintpad" if matches!(s.part, Part::Free) => return Some(false),
            "isthrucomponent" => return thru,
            "withinroom" | "touchesroom" => {
                // A room the board does not have holds nothing.
                let Some(room) = s.rooms.iter().find(|r| eq(&r.name, arg)) else {
                    return Some(false);
                };
                let b = s.bbox?;
                return Some(if w == "withinroom" {
                    room.holds(b)
                } else {
                    room.touches(b)
                });
            }
            "issmtcomponent" => return thru.map(|t| !t),
            // A whole part's side; other objects' layers are not known here.
            "ontoplayer" | "onbottomlayer" => {
                return match (s.obj, s.part) {
                    (Obj::Part, Part::In { bottom, .. }) => Some(bottom == (w == "onbottomlayer")),
                    _ => None,
                }
            }
            _ => {}
        }
        Some(match w.as_str() {
            "all" | "oncopper" | "onsignal" => true,
            "innet" => eq(arg, s.net),
            "onlayer" => eq(arg, s.layer?),
            "innetclass" => s.classes.iter().any(|c| eq(c, arg)),
            "indifferentialpair" => s.pair.is_some_and(|p| eq(p, arg)),
            "inanydifferentialpair" => s.pair.is_some(),
            "indifferentialpairclass" => s.pair_classes.iter().any(|c| eq(c, arg)),
            "inpolygon" | "ispolygon" | "inpoly" | "ispoly" | "inanypolygon" => s.obj == Obj::Pour,
            "istrack" => s.obj == Obj::Track,
            "isarc" => s.obj == Obj::Arc,
            "isvia" => s.obj == Obj::Via,
            "ispad" => matches!(s.obj, Obj::SmdPad | Obj::ThPad),
            "issmdpad" => s.obj == Obj::SmdPad,
            "isthpad" => s.obj == Obj::ThPad,
            "isregion" => s.obj == Obj::Region,
            "isfill" => false,
            "iskeepout" => s.obj == Obj::Keepout,
            _ => return None,
        })
    }
}

/// One object as a rule scope sees it, for judging scopes outside DRC.
pub(crate) struct Thing {
    pub net: Option<u32>,
    pub obj: Obj,
    pub component: Option<u32>,
    /// Hole size in mil, for pads and vias.
    pub hole: Option<f64>,
    /// Copper layer index.
    pub layer: Option<u8>,
    /// Extent in mil, for rooms.
    pub bbox: Option<[f64; 4]>,
}

/// Judges rule scopes against single objects of one board.
pub(crate) struct Scopes {
    info: NetInfo,
}

impl Scopes {
    pub(crate) fn new(board: &Board) -> Scopes {
        Scopes {
            info: NetInfo::new(board),
        }
    }

    /// Whether `scope` takes the object: yes, no, or `None` when it asks
    /// what Trace cannot tell (a room).
    pub(crate) fn judge(&self, scope: &str, t: &Thing) -> Option<bool> {
        let mut s = if t.obj == Obj::Pour {
            self.info.subject(t.net, t.obj)
        } else {
            self.info.subject_in(t.net, t.obj, t.component)
        };
        s.hole = t.hole;
        s.layer = t
            .layer
            .and_then(|l| self.info.layers.get(l as usize))
            .map(String::as_str);
        s.bbox = t.bbox;
        judge(scope, &s)
    }
}

/// What the rules ask of each net's tracks (mil): the preferred width of
/// the first Width rule by priority that takes them, and the largest gap of
/// the Clearance rules that name them against everything (the other scope
/// `All`) or apply to everything.
pub fn net_rules(board: &Board) -> Vec<(Option<f64>, Option<f64>)> {
    let scopes = Scopes::new(board);
    let of = |kind: &str| {
        let mut v: Vec<&Rule> = board
            .rules
            .iter()
            .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case(kind))
            .collect();
        v.sort_by_key(|r| r.priority);
        v
    };
    let (widths, gaps) = (of("Width"), of("Clearance"));
    let mil = |r: &Rule, keys: &[&str]| {
        keys.iter()
            .find_map(|k| param(r, k))
            .and_then(Length::parse)
            .map(Length::mil)
            .filter(|&v| v > 0.0)
    };
    fn scope(r: &Rule, k: usize) -> &str {
        r.scope.get(k).map(String::as_str).unwrap_or("All").trim()
    }
    (0..board.nets.len())
        .map(|n| {
            let t = Thing {
                net: Some(n as u32),
                obj: Obj::Track,
                component: None,
                hole: None,
                layer: None,
                bbox: None,
            };
            let takes = |r: &Rule, k: usize| scopes.judge(scope(r, k), &t) == Some(true);
            let w = widths
                .iter()
                .find(|r| takes(r, 0))
                .and_then(|r| mil(r, &["PREFEREDWIDTH", "PREFERREDWIDTH", "MINLIMIT"]));
            let g = gaps
                .iter()
                .filter(|r| {
                    let all = |k| scope(r, k).eq_ignore_ascii_case("All");
                    // Rules between two groups of nets or in a room are
                    // the routers' `route_gaps`.
                    (all(0) && all(1))
                        || (all(1) && !all(0) && takes(r, 0))
                        || (all(0) && !all(1) && takes(r, 1))
                })
                .filter_map(|r| mil(r, &["GAP"]))
                .fold(None, |a: Option<f64>, v| Some(a.map_or(v, |a| a.max(v))));
            (w, g)
        })
        .collect()
}

fn judge(scope: &str, s: &Subject) -> Option<bool> {
    let mut p = Parser {
        t: tokens(scope),
        i: 0,
        s,
    };
    match p.expr() {
        Ok(v) if p.i >= p.t.len() => v,
        _ => None,
    }
}

/// Each net's classes and pair, for judging scopes.
struct NetInfo {
    names: Vec<String>,
    classes: Vec<Vec<String>>,
    pairs: Vec<Option<String>>,
    pair_classes: Vec<Vec<String>>,
    /// Each component's designator, footprint and classes.
    parts: Vec<(String, String, Vec<String>)>,
    /// Whether each component has a pad with a hole.
    thru: Vec<bool>,
    /// Whether each component sits on the bottom side.
    bottom: Vec<bool>,
    rooms: Vec<Room>,
    /// Copper layer names, top first.
    layers: Vec<String>,
}

impl NetInfo {
    fn new(board: &Board) -> Self {
        let n = board.nets.len();
        let index: HashMap<&str, usize> = board
            .nets
            .iter()
            .enumerate()
            .map(|(i, x)| (x.name.as_str(), i))
            .collect();
        let mut classes = vec![Vec::new(); n];
        for c in &board.net_classes {
            for m in &c.members {
                if let Some(&i) = index.get(m.as_str()) {
                    classes[i].push(c.name.clone());
                }
            }
        }
        let mut pairs = vec![None; n];
        let mut pair_classes = vec![Vec::new(); n];
        for p in &board.diff_pairs {
            let cls: Vec<String> = board
                .diff_pair_classes
                .iter()
                .filter(|c| c.members.contains(&p.name))
                .map(|c| c.name.clone())
                .collect();
            for m in [&p.positive, &p.negative] {
                if let Some(&i) = index.get(m.as_str()) {
                    pairs[i] = Some(p.name.clone());
                    pair_classes[i] = cls.clone();
                }
            }
        }
        let parts: Vec<(String, String, Vec<String>)> = board
            .components
            .iter()
            .map(|c| {
                let cls = board
                    .component_classes
                    .iter()
                    .filter(|k| {
                        k.members
                            .iter()
                            .any(|m| m.eq_ignore_ascii_case(&c.designator))
                    })
                    .map(|k| k.name.clone())
                    .collect();
                (c.designator.clone(), c.footprint.clone(), cls)
            })
            .collect();
        let mut thru = vec![false; board.components.len()];
        for p in &board.geometry.pads {
            if let Some(t) = p
                .component
                .and_then(|c| thru.get_mut(c as usize))
                .filter(|_| p.hole.mil() > 0.0)
            {
                *t = true;
            }
        }
        let mut names: Vec<String> = board.nets.iter().map(|x| x.name.clone()).collect();
        let mut parts: Vec<(String, String, Vec<String>)> = parts;
        // A panel's copies answer to the board's own names, so its rules
        // reach every copy.
        if let Some(p) = &board.panel {
            for (i, n) in names.iter_mut().enumerate() {
                *n = p.base(n, i, p.nets).to_string();
            }
            for (i, pair) in pairs.iter_mut().enumerate() {
                if let Some(x) = pair {
                    *x = p.base(x, i, p.nets).to_string();
                }
            }
            for (i, part) in parts.iter_mut().enumerate() {
                part.0 = p.base(&part.0, i, p.parts).to_string();
            }
        }
        NetInfo {
            names,
            classes,
            pairs,
            pair_classes,
            parts,
            thru,
            bottom: board
                .components
                .iter()
                .map(|c| c.side == crate::Side::Bottom)
                .collect(),
            rooms: Room::all(board),
            layers: board
                .stackup
                .copper_layers()
                .map(|l| l.name.clone())
                .collect(),
        }
    }

    /// As `subject`, for one object whose part is known: `None` for a
    /// free object.
    fn subject_in(&self, net: Option<u32>, obj: Obj, component: Option<u32>) -> Subject<'_> {
        let mut s = self.subject(net, obj);
        s.part = match component.and_then(|c| self.parts.get(c as usize)) {
            Some((d, f, c)) => Part::In {
                designator: d,
                footprint: f,
                classes: c,
                thru: component.is_some_and(|i| self.thru[i as usize]),
                bottom: component.is_some_and(|i| self.bottom[i as usize]),
            },
            None => Part::Free,
        };
        s
    }

    fn subject(&self, net: Option<u32>, obj: Obj) -> Subject<'_> {
        static NONE: Vec<String> = Vec::new();
        // Pours never belong to a part.
        let part = if obj == Obj::Pour {
            Part::Free
        } else {
            Part::Unknown
        };
        match net.map(|n| n as usize).filter(|&n| n < self.names.len()) {
            Some(n) => Subject {
                net: &self.names[n],
                obj,
                classes: &self.classes[n],
                pair: self.pairs[n].as_deref(),
                pair_classes: &self.pair_classes[n],
                part,
                hole: None,
                layer: None,
                bbox: None,
                rooms: &self.rooms,
            },
            None => Subject {
                net: "No Net",
                obj,
                classes: &NONE,
                pair: None,
                pair_classes: &NONE,
                part,
                hole: None,
                layer: None,
                bbox: None,
                rooms: &self.rooms,
            },
        }
    }
}

// ---------------------------------------------------------------- rules

/// A clearance rule ready to apply: its gap for each pair of objects, and
/// which (net, object) each of its two scopes covers.
struct ClearanceRule {
    name: String,
    gaps: HashMap<(Obj, Obj), f64>,
    gap: f64,
    /// `[scope][net + 1][object]`; net 0 is no net. `None` where the scope
    /// asks about something Trace cannot judge (a room, a footprint).
    covers: [Vec<[Option<bool>; 9]>; 2],
    pad_pad_in_part: bool,
    scopes: [String; 2],
    /// Which scopes ask where an object lies.
    placed: [bool; 2],
}

fn param<'a>(r: &'a Rule, k: &str) -> Option<&'a str> {
    r.params
        .iter()
        .find(|(pk, _)| pk.eq_ignore_ascii_case(k))
        .map(|(_, v)| v.as_str())
}

fn obj_of(name: &str) -> Option<Obj> {
    let n = name.trim().trim_start_matches("ClearanceObj_");
    // Fills have their own column in Altium's table; Trace reads them as
    // regions but leaves their column alone rather than guess.
    Obj::ALL
        .into_iter()
        .find(|o| o.altium().eq_ignore_ascii_case(n))
}

impl ClearanceRule {
    fn new(r: &Rule, info: &NetInfo) -> Option<Self> {
        let gap = param(r, "GAP").and_then(Length::parse)?.mil();
        let mut gaps = HashMap::new();
        for item in param(r, "OBJECTCLEARANCES").unwrap_or("").split(';') {
            let Some((pair, v)) = item.split_once(':') else {
                continue;
            };
            let Some((a, b)) = pair.split_once('-') else {
                continue;
            };
            if let (Some(a), Some(b), Ok(v)) = (obj_of(a), obj_of(b), v.trim().parse::<f64>()) {
                gaps.insert((a, b), v / 10_000.0);
                gaps.insert((b, a), v / 10_000.0);
            }
        }
        let scopes = [
            r.scope.first().map(String::as_str).unwrap_or("All"),
            r.scope.get(1).map(String::as_str).unwrap_or("All"),
        ];
        let mut covers: [Vec<[Option<bool>; 9]>; 2] = [Vec::new(), Vec::new()];
        for (k, scope) in scopes.iter().enumerate() {
            if scope.trim().eq_ignore_ascii_case("all") {
                covers[k] = vec![[Some(true); 9]; info.names.len() + 1];
                continue;
            }
            for n in 0..=info.names.len() {
                let net = n.checked_sub(1).map(|n| n as u32);
                let mut row = [None; 9];
                for (j, o) in Obj::ALL.into_iter().enumerate() {
                    row[j] = judge(scope, &info.subject(net, o));
                }
                covers[k].push(row);
            }
        }
        Some(ClearanceRule {
            name: r.name.clone(),
            gaps,
            gap,
            covers,
            pad_pad_in_part: !param(r, "IGNOREPADTOPADCLEARANCEINFOOTPRINT")
                .is_some_and(|v| v.eq_ignore_ascii_case("TRUE")),
            scopes: scopes.map(String::from),
            placed: scopes.map(|s| s.to_ascii_lowercase().contains("room")),
        })
    }

    fn covers(&self, scope: usize, net: Option<u32>, obj: Obj) -> Option<bool> {
        let n = net.map(|n| n as usize + 1).unwrap_or(0);
        let j = Obj::ALL.iter().position(|&o| o == obj).unwrap_or(0);
        self.covers[scope].get(n).map_or(Some(false), |row| row[j])
    }

    /// Whether the rule takes this pair: yes, no, or `None` for maybe.
    fn applies(&self, a: (Option<u32>, Obj), b: (Option<u32>, Obj)) -> Option<bool> {
        let and = |x: Option<bool>, y: Option<bool>| match (x, y) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        };
        let or = |x: Option<bool>, y: Option<bool>| match (x, y) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (Some(false), Some(false)) => Some(false),
            _ => None,
        };
        or(
            and(self.covers(0, a.0, a.1), self.covers(1, b.0, b.1)),
            and(self.covers(0, b.0, b.1), self.covers(1, a.0, a.1)),
        )
    }

    /// As `applies`, judged on the two objects themselves: their parts,
    /// layer and extent (for rooms). Answers are kept in `seen` by rule
    /// `k`, scope and object.
    fn applies_to(
        &self,
        k: usize,
        info: &NetInfo,
        a: &Copper,
        b: &Copper,
        seen: &Seen,
    ) -> Option<bool> {
        let one = |scope: usize, c: &Copper| -> Option<bool> {
            let place = if self.placed[scope] {
                c.shape.bbox().map(|v| v.round() as i32)
            } else {
                [0; 4]
            };
            let key = (k, scope, c.item, c.layer, place);
            if let Some(v) = seen.borrow().get(&key) {
                return *v;
            }
            let mut s = if c.obj == Obj::Pour {
                info.subject(c.net, c.obj)
            } else {
                info.subject_in(c.net, c.obj, c.component)
            };
            s.layer = c
                .layer
                .and_then(|l| info.layers.get(l as usize))
                .map(String::as_str);
            s.bbox = Some(c.shape.bbox());
            let v = judge(&self.scopes[scope], &s);
            seen.borrow_mut().insert(key, v);
            v
        };
        let and = |x: Option<bool>, y: Option<bool>| match (x, y) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        };
        let either = |x: Option<bool>, y: Option<bool>| match (x, y) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (Some(false), Some(false)) => Some(false),
            _ => None,
        };
        let first = and(self.covers(0, a.net, a.obj), self.covers(1, b.net, b.obj));
        let first = if first.is_none() {
            and(one(0, a), one(1, b))
        } else {
            first
        };
        if first == Some(true) {
            return first;
        }
        let second = and(self.covers(0, b.net, b.obj), self.covers(1, a.net, a.obj));
        let second = if second.is_none() {
            and(one(0, b), one(1, a))
        } else {
            second
        };
        either(first, second)
    }

    fn gap(&self, a: Obj, b: Obj) -> f64 {
        self.gaps.get(&(a, b)).copied().unwrap_or(self.gap)
    }
}

// ---------------------------------------------------------------- copper

/// Scope answers per clearance rule, scope, object and layer, and by place
/// (whole mils) for a scope that names a room.
type Seen = std::cell::RefCell<HashMap<SeenKey, Option<bool>>>;
type SeenKey = (usize, usize, Item, Option<u8>, [i32; 4]);

/// The clearance rules, to ask what two pieces of copper must keep.
struct Needs<'a> {
    info: &'a NetInfo,
    rules: &'a [ClearanceRule],
}

impl Needs<'_> {
    /// The gap and the rule's number. The first rule by priority that takes
    /// the pair; one that may take it (its scope names a footprint Trace
    /// does not judge) is given the benefit of the doubt: the smaller gap
    /// wins.
    fn of(&self, a: &Copper, b: &Copper, seen: &Seen) -> Option<(f64, usize)> {
        let mut maybe: Option<(f64, usize)> = None;
        for (k, r) in self.rules.iter().enumerate() {
            let fits = match r.applies((a.net, a.obj), (b.net, b.obj)) {
                None => r.applies_to(k, self.info, a, b, seen),
                known => known,
            };
            match fits {
                Some(false) => {}
                None => {
                    let g = r.gap(a.obj, b.obj);
                    if maybe.is_none_or(|m| g < m.0) {
                        maybe = Some((g, k));
                    }
                }
                Some(true) => {
                    if !r.pad_pad_in_part && a.component.is_some() && a.component == b.component {
                        return None;
                    }
                    let g = r.gap(a.obj, b.obj);
                    return Some(match maybe {
                        Some(m) if m.0 < g => m,
                        _ => (g, k),
                    });
                }
            }
        }
        // Without clearance rules (Gerber, ODB++, Allegro) only copper that
        // overlaps is reported: a guessed gap would flag the whole board.
        maybe.or(self.rules.is_empty().then_some((0.02, usize::MAX)))
    }

    fn name(&self, k: usize) -> &str {
        self.rules.get(k).map_or("short", |r| r.name.as_str())
    }
}

/// The clearance rules made ready once, for pours to ask object by object.
pub(crate) struct Book {
    info: NetInfo,
    rules: Vec<ClearanceRule>,
}

impl Book {
    pub(crate) fn new(board: &Board) -> Book {
        let info = NetInfo::new(board);
        let mut rules: Vec<&Rule> = (board.rules.iter())
            .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case("Clearance"))
            .collect();
        rules.sort_by_key(|r| r.priority);
        let rules = rules.iter().filter_map(|r| ClearanceRule::new(r, &info));
        let rules = rules.collect();
        Book { info, rules }
    }

    pub(crate) fn pour(&self, net: Option<u32>, layer: u8) -> PourNeeds<'_> {
        PourNeeds {
            book: self,
            net,
            layer,
            seen: Default::default(),
        }
    }
}

/// What one pour keeps from each object.
pub(crate) struct PourNeeds<'a> {
    book: &'a Book,
    net: Option<u32>,
    layer: u8,
    seen: Seen,
}

impl PourNeeds<'_> {
    /// The gap the first rule that takes the pour and the object asks, in
    /// mil; `None` where no rule does. `a`, `b`: the object's ends.
    pub(crate) fn of(
        &self,
        item: Item,
        obj: Obj,
        net: Option<u32>,
        component: Option<u32>,
        [a, b]: [P; 2],
    ) -> Option<f64> {
        if self.book.rules.is_empty() {
            return None;
        }
        let at = |net, obj, item, component| Copper {
            layer: Some(self.layer),
            net,
            obj,
            shape: Shape::Capsule { a, b, r: 0.0 },
            item,
            component,
        };
        let needs = Needs {
            info: &self.book.info,
            rules: &self.book.rules,
        };
        let pour = at(self.net, Obj::Pour, Item::Area(usize::MAX), None);
        let other = at(net, obj, item, component);
        needs.of(&pour, &other, &self.seen).map(|(g, _)| g)
    }
}

/// Outlines cut into level strips, so that asking whether a point lies in
/// a pour of many thousand corners looks at the few edges beside it.
pub(crate) struct Strips {
    y0: f64,
    /// Per strip, the edges that cross it: ring and ends, in ring order.
    lists: Vec<Vec<(u32, P, P)>>,
}

impl Strips {
    const HIGH: f64 = 20.0;

    /// The rings of a pour or a filled shape.
    pub(crate) fn of(p: &crate::Polygon) -> Strips {
        let ring = |v: &Vec<crate::Point>| v.iter().map(|&q| pt(q)).collect::<Vec<P>>();
        let rings: Vec<Vec<P>> = std::iter::once(&p.outline)
            .chain(&p.holes)
            .map(ring)
            .collect();
        let y = || rings.iter().flatten().map(|p| p[1]);
        let (y0, y1) = (y().fold(f64::MAX, f64::min), y().fold(f64::MIN, f64::max));
        if y0 > y1 {
            return Strips {
                y0: 0.0,
                lists: Vec::new(),
            };
        }
        Strips::new(&rings, [0.0, y0, 0.0, y1])
    }

    fn new(rings: &[Vec<P>], bb: [f64; 4]) -> Strips {
        let y0 = bb[1];
        let n = ((bb[3] - y0) / Self::HIGH).floor() as usize + 1;
        let mut lists = vec![Vec::new(); n];
        let strip = |y: f64| (((y - y0) / Self::HIGH).floor().max(0.0) as usize).min(n - 1);
        for (k, v) in rings.iter().enumerate() {
            for i in 0..v.len() {
                let (a, b) = (v[i], v[(i + v.len() - 1) % v.len()]);
                let (lo, hi) = (strip(a[1].min(b[1])), strip(a[1].max(b[1])));
                for l in &mut lists[lo..=hi] {
                    l.push((k as u32, a, b));
                }
            }
        }
        Strips { y0, lists }
    }

    /// How far `c` is from the nearest edge, where that is within `reach`
    /// (else some greater number).
    pub(crate) fn gap(&self, c: P, reach: f64) -> f64 {
        let n = self.lists.len() as f64;
        let strip = |y: f64| ((y - self.y0) / Self::HIGH).floor();
        let (lo, hi) = (strip(c[1] - reach), strip(c[1] + reach));
        if hi < 0.0 || lo >= n {
            return f64::MAX;
        }
        self.lists[lo.max(0.0) as usize..=hi.min(n - 1.0) as usize]
            .iter()
            .flatten()
            .map(|&(_, a, b)| crate::route::point_seg(c, a, b))
            .fold(f64::MAX, f64::min)
    }

    /// Whether a disc at `c` meets the copper: it reaches the outline, or
    /// lies inside it and in no hole, or in a hole whose edge it reaches.
    pub(crate) fn meets(&self, c: P, reach: f64) -> bool {
        let n = self.lists.len() as f64;
        let strip = |y: f64| ((y - self.y0) / Self::HIGH).floor();
        let (lo, hi) = (strip(c[1] - reach), strip(c[1] + reach));
        if hi < 0.0 || lo >= n {
            return false;
        }
        let near = |ring: u32| {
            self.lists[lo.max(0.0) as usize..=hi.min(n - 1.0) as usize]
                .iter()
                .flatten()
                .any(|&(k, a, b)| {
                    k == ring
                        && a[0].min(b[0]) <= c[0] + reach
                        && a[0].max(b[0]) >= c[0] - reach
                        && crate::route::point_seg(c, a, b) <= reach
                })
        };
        if near(0) {
            return true;
        }
        let mid = strip(c[1]);
        if mid < 0.0 || mid >= n {
            return false;
        }
        // The rings that hold the middle, in order.
        let mut within = Vec::new();
        let (mut ring, mut odd) = (0, false);
        for &(k, a, b) in &self.lists[mid as usize] {
            if k != ring {
                if odd {
                    within.push(ring);
                }
                (ring, odd) = (k, false);
            }
            odd ^= crosses(c, a, b);
        }
        if odd {
            within.push(ring);
        }
        match within[..] {
            [0] => true,
            [0, hole, ..] => near(hole),
            _ => false,
        }
    }

    /// Inside the first ring and none of the others.
    pub(crate) fn holds(&self, p: P) -> bool {
        let k = (p[1] - self.y0) / Self::HIGH;
        if k < 0.0 {
            return false;
        }
        let Some(list) = self.lists.get(k as usize) else {
            return false;
        };
        let (mut ring, mut odd) = (0, false);
        for &(k, a, b) in list {
            if k != ring {
                // The outline is done, or a hole that did not hold it.
                if odd != (ring == 0) {
                    return false;
                }
                (ring, odd) = (k, false);
            }
            odd ^= crosses(p, a, b);
        }
        odd == (ring == 0)
    }
}

/// Whether the level line right of `p` crosses the edge.
fn crosses(p: P, a: P, b: P) -> bool {
    (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
}

struct Copper {
    layer: Option<u8>,
    net: Option<u32>,
    obj: Obj,
    shape: Shape,
    item: Item,
    component: Option<u32>,
}

const CELL: f64 = 100.0;

/// A part's pad with no net: an unused pin, which nothing may touch.
fn free_pin(c: &Copper) -> bool {
    c.net.is_none() && c.component.is_some() && matches!(c.item, Item::Pad(_))
}

/// Whether two pieces of copper must keep apart: they are on different
/// nets, or one is another part's unused pin. Other copper without a net
/// (a free fill, a logo) joins whatever it touches, as Altium has it.
fn strangers(a: &Copper, c: &Copper) -> bool {
    match (a.net, c.net) {
        (Some(x), Some(y)) => x != y,
        // Two unused pins, as of parts put one on the other.
        (None, None) => free_pin(a) && free_pin(c) && a.component != c.component,
        _ => {
            let pin = if a.net.is_none() { a } else { c };
            free_pin(pin) && a.component != c.component
        }
    }
}

/// Pairs of parts placed on top of one another as alternatives, as boards
/// do for a choice of footprints (a balun of one maker or another): two or
/// more pads of one overlap pads of the other on the same net.
fn alternate_parts(
    items: &[Copper],
    grid: &HashMap<(u8, i32, i32), Vec<usize>>,
) -> HashSet<(u32, u32)> {
    // The pad pairs found for each pair of parts, once whatever the layer.
    let mut count: HashMap<(u32, u32), HashSet<(Item, Item)>> = HashMap::new();
    for list in grid.values() {
        for (n, &i) in list.iter().enumerate() {
            let a = &items[i];
            let (Item::Pad(_), Some(ca), Some(_)) = (a.item, a.component, a.net) else {
                continue;
            };
            for &j in &list[n + 1..] {
                let c = &items[j];
                let (Item::Pad(_), Some(cc)) = (c.item, c.component) else {
                    continue;
                };
                if ca == cc || c.net != a.net || a.layer != c.layer {
                    continue;
                }
                if shape_gap(&a.shape, &c.shape) <= 0.0 {
                    count
                        .entry((ca.min(cc), ca.max(cc)))
                        .or_default()
                        .insert((a.item.min(c.item), a.item.max(c.item)));
                }
            }
        }
    }
    count
        .into_iter()
        .filter(|(_, pairs)| pairs.len() >= 2)
        .map(|(k, _)| k)
        .collect()
}

fn shape_gap(x: &Shape, y: &Shape) -> f64 {
    match (x, y) {
        (Shape::Capsule { a, b, r }, other) | (other, Shape::Capsule { a, b, r }) => {
            other.gap(*a, *b, *r)
        }
        (Shape::Poly(u), Shape::Poly(v)) => {
            if u.len() < 3 || v.len() < 3 {
                return f64::MAX;
            }
            if inside(u[0], v) || inside(v[0], u) {
                return -1.0;
            }
            let mut best = f64::MAX;
            for i in 0..u.len() {
                let (p, q) = (u[i], u[(i + 1) % u.len()]);
                for j in 0..v.len() {
                    best = best.min(seg_seg(p, q, v[j], v[(j + 1) % v.len()]));
                }
            }
            if best == 0.0 {
                -1.0
            } else {
                best
            }
        }
    }
}

fn center(s: &Shape) -> P {
    match s {
        Shape::Capsule { a, b, .. } => [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0],
        Shape::Poly(v) => {
            let n = v.len().max(1) as f64;
            v.iter()
                .fold([0.0, 0.0], |s, p| [s[0] + p[0] / n, s[1] + p[1] / n])
        }
    }
}

/// A copper area: layer, polygon index, outline then holes, bounding box.
type Area = (u8, usize, Vec<Vec<P>>, [f64; 4]);

fn copper(board: &Board) -> (Vec<Copper>, Vec<Area>) {
    let n = board.stackup.copper_layers().count().max(1) as u8;
    let g = &board.geometry;
    let mut out = Vec::new();
    let layer_of = |l: &LayerRef| match l {
        LayerRef::Copper(i) => Some(Some(*i)),
        LayerRef::AllCopper => Some(None),
        _ => None,
    };
    for (i, t) in g.tracks.iter().enumerate() {
        if let Some(Some(layer)) = layer_of(&t.layer) {
            out.push(Copper {
                layer: Some(layer),
                net: t.net,
                obj: Obj::Track,
                shape: Shape::Capsule {
                    a: pt(t.start),
                    b: pt(t.end),
                    r: t.width.mil() / 2.0,
                },
                item: Item::Track(i),
                component: None,
            });
        }
    }
    for (i, a) in g.arcs.iter().enumerate() {
        let Some(Some(layer)) = layer_of(&a.layer) else {
            continue;
        };
        let (c, r) = (pt(a.center), a.radius.mil());
        let mut sweep = (a.end_deg - a.start_deg).rem_euclid(360.0);
        if sweep == 0.0 {
            sweep = 360.0;
        }
        // Chords no more than 0.02 mil inside the arc.
        let step = 2.0 * (1.0 - 0.02 / r.max(0.05)).acos().to_degrees();
        let k = (sweep / step.min(5.0)).ceil().max(1.0) as usize;
        let at = |j: usize| {
            let t = (a.start_deg + sweep * j as f64 / k as f64).to_radians();
            [c[0] + r * t.cos(), c[1] + r * t.sin()]
        };
        for j in 0..k {
            out.push(Copper {
                layer: Some(layer),
                net: a.net,
                obj: Obj::Arc,
                shape: Shape::Capsule {
                    a: at(j),
                    b: at(j + 1),
                    r: a.width.mil() / 2.0,
                },
                item: Item::Arc(i),
                component: None,
            });
        }
    }
    for (i, v) in g.vias.iter().enumerate() {
        let c = pt(v.at);
        let (lo, hi) = (
            v.from_layer.min(v.to_layer),
            v.from_layer.max(v.to_layer).min(n - 1),
        );
        for l in lo..=hi {
            let d = v
                .rings
                .iter()
                .find(|(rl, _)| *rl == l)
                .map(|(_, d)| d.mil())
                .unwrap_or(v.diameter.mil());
            out.push(Copper {
                layer: Some(l),
                net: v.net,
                obj: if d <= v.hole.mil() {
                    Obj::Hole
                } else {
                    Obj::Via
                },
                shape: Shape::Capsule {
                    a: c,
                    b: c,
                    r: d.max(v.hole.mil()) / 2.0,
                },
                item: Item::Via(i),
                component: None,
            });
        }
    }
    for (i, p) in g.pads.iter().enumerate() {
        // An unplated hole with no land round it has no copper.
        if p.fab.unplated && p.size_x.0 <= p.hole.0 && p.size_y.0 <= p.hole.0 && p.stack.is_empty()
        {
            continue;
        }
        let c = pt(p.at);
        let obj = if p.hole.0 > 0 {
            Obj::ThPad
        } else {
            Obj::SmdPad
        };
        let layers: Vec<u8> = match layer_of(&p.layer) {
            Some(Some(l)) => vec![l],
            Some(None) => (0..n).collect(),
            None => continue,
        };
        for l in layers {
            let shape = if p.stack.is_empty() {
                Some(land(
                    c,
                    p.shape,
                    p.size_x.mil(),
                    p.size_y.mil(),
                    p.rotation_deg,
                    &p.outline,
                ))
            } else {
                p.stack.iter().find(|s| s.layer == l).map(|s| {
                    land(
                        c,
                        s.shape,
                        s.size_x.mil(),
                        s.size_y.mil(),
                        s.rotation_deg,
                        &s.outline,
                    )
                })
            };
            // No land on this layer (removed as unused): just the hole.
            let (obj, shape) = match shape {
                Some(s) => (obj, s),
                None if p.hole.0 > 0 => (
                    Obj::Hole,
                    Shape::Capsule {
                        a: c,
                        b: c,
                        r: p.hole.mil() / 2.0,
                    },
                ),
                None => continue,
            };
            out.push(Copper {
                layer: Some(l),
                net: p.net,
                obj,
                shape,
                item: Item::Pad(i),
                component: p.component,
            });
        }
    }
    // Copper areas: their edges, each as a thin capsule, for gaps; their
    // rings separately, for what sits inside them.
    let mut areas = Vec::new();
    for (i, f) in g.polygons.iter().enumerate() {
        let LayerRef::Copper(l) = f.layer else {
            continue;
        };
        let obj = if f.pour.is_some() {
            Obj::Pour
        } else {
            Obj::Region
        };
        let rings: Vec<Vec<P>> = std::iter::once(&f.outline)
            .chain(f.holes.iter())
            .map(|r| r.iter().map(|&q| pt(q)).collect::<Vec<P>>())
            .filter(|r| r.len() >= 3)
            .collect();
        if rings.is_empty() {
            continue;
        }
        for r in &rings {
            for j in 0..r.len() {
                out.push(Copper {
                    layer: Some(l),
                    net: f.net,
                    obj,
                    shape: Shape::Capsule {
                        a: r[j],
                        b: r[(j + 1) % r.len()],
                        r: 0.0,
                    },
                    item: Item::Polygon(i),
                    component: f.component,
                });
            }
        }
        let b = rings[0]
            .iter()
            .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
                [
                    b[0].min(p[0]),
                    b[1].min(p[1]),
                    b[2].max(p[0]),
                    b[3].max(p[1]),
                ]
            });
        areas.push((l, i, rings, b));
    }
    (out, areas)
}

/// Points inside a ring: its corners drawn in by `d`, and one deep in it.
fn within(v: &[P], d: f64) -> Vec<P> {
    let n = v.len();
    let mut out = Vec::new();
    for k in 0..n {
        let (a, b, c) = (v[(k + n - 1) % n], v[k], v[(k + 1) % n]);
        let unit = |p: P| {
            let (x, y) = (p[0] - b[0], p[1] - b[1]);
            let l = x.hypot(y).max(1e-9);
            [x / l, y / l]
        };
        let (u, w) = (unit(a), unit(c));
        for s in [1.0, -1.0] {
            // Along the corner's middle, d off both its sides.
            let m = [(u[0] + w[0]) * s, (u[1] + w[1]) * s];
            let half = (u[0] * m[1] - u[1] * m[0]).abs();
            if half > 0.05 {
                let p = [b[0] + m[0] * d / half, b[1] + m[1] * d / half];
                if inside(p, v) {
                    out.push(p);
                    break;
                }
            }
        }
    }
    // The middle of the widest stretch halfway up.
    let (lo, hi) = (v.iter()).fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p[1]), a.1.max(p[1])));
    let y = lo + (hi - lo) * 0.5001;
    let mut xs: Vec<f64> = (0..n)
        .filter_map(|k| {
            let (a, b) = (v[k], v[(k + 1) % n]);
            ((a[1] > y) != (b[1] > y)).then(|| a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]))
        })
        .collect();
    xs.sort_by(f64::total_cmp);
    if let Some(s) = (xs.chunks_exact(2)).max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0]))) {
        out.push([(s[0] + s[1]) / 2.0, y]);
    }
    out
}

/// Checks the board. At most `limit` violations of each kind are returned.
pub fn check(board: &Board, limit: usize) -> Vec<Violation> {
    let info = NetInfo::new(board);
    let mut rules: Vec<&Rule> = board
        .rules
        .iter()
        .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case("Clearance"))
        .collect();
    rules.sort_by_key(|r| r.priority);
    let clearances: Vec<ClearanceRule> = rules
        .iter()
        .filter_map(|r| ClearanceRule::new(r, &info))
        .collect();
    let fallback = crate::route::board_clearance(board);
    let needs = Needs {
        info: &info,
        rules: &clearances,
    };
    let seen: Seen = Default::default();
    let need = |a: &Copper, b: &Copper| (needs.of(a, b, &seen)).map(|(g, k)| (g, needs.name(k)));

    let (items, areas) = copper(board);
    let mut grid: HashMap<(u8, i32, i32), Vec<usize>> = HashMap::new();
    let max_gap = clearances
        .iter()
        .flat_map(|r| std::iter::once(r.gap).chain(r.gaps.values().copied()))
        .fold(fallback, f64::max);
    for (i, c) in items.iter().enumerate() {
        let Some(l) = c.layer else { continue };
        let b = c.shape.bbox();
        for gx in (b[0] / CELL).floor() as i32..=(b[2] / CELL).floor() as i32 {
            for gy in (b[1] / CELL).floor() as i32..=(b[3] / CELL).floor() as i32 {
                grid.entry((l, gx, gy)).or_default().push(i);
            }
        }
    }

    let alternates = alternate_parts(&items, &grid);
    // Net ties join their nets with their own copper on purpose.
    let ties = crate::nettie::ties(board);
    let g = &board.geometry;
    let owner = |i: Item| -> Option<u32> {
        match i {
            Item::Pad(k) => g.pads.get(k)?.component,
            Item::Track(k) => g.tracks.get(k)?.component,
            Item::Arc(k) => g.arcs.get(k)?.component,
            _ => None,
        }
    };
    let mut out: Vec<Violation> = Vec::new();
    // One report per pair of board items (a track against a pour, not
    // against every edge of it), the worst gap kept.
    let mut worst: HashMap<(Item, Item, u8), usize> = HashMap::new();
    let boxes: Vec<[f64; 4]> = items.iter().map(|c| c.shape.bbox()).collect();
    // What meets item `i` too closely: the other item, the gap, what is
    // asked and by which rule. `met` marks what was looked at last for.
    type Close = (usize, usize, f64, f64, usize);
    let look = |i: usize, met: &mut [u32], seen: &Seen, close: &mut Vec<Close>| {
        let a = &items[i];
        let Some(l) = a.layer else { return };
        let b = boxes[i];
        let reach = max_gap + 0.01;
        let cell = |v: f64| (v / CELL).floor() as i32;
        for gx in cell(b[0] - reach)..=cell(b[2] + reach) {
            for gy in cell(b[1] - reach)..=cell(b[3] + reach) {
                let Some(list) = grid.get(&(l, gx, gy)) else {
                    continue;
                };
                for &j in list {
                    if j <= i || met[j] == i as u32 + 1 {
                        continue;
                    }
                    met[j] = i as u32 + 1;
                    let e = &boxes[j];
                    let c = &items[j];
                    if b[0] - e[2] > reach
                        || e[0] - b[2] > reach
                        || b[1] - e[3] > reach
                        || e[1] - b[3] > reach
                        || a.item == c.item
                        || !strangers(a, c)
                    {
                        continue;
                    }
                    let gap = shape_gap(&a.shape, &c.shape);
                    if gap > max_gap {
                        continue;
                    }
                    // Pads of two footprints placed one on the other as
                    // alternatives (fit one or the other): their unused
                    // pins carry dummy nets of their own.
                    if let (Item::Pad(_), Item::Pad(_), Some(p), Some(q)) =
                        (a.item, c.item, a.component, c.component)
                    {
                        if alternates.contains(&(p.min(q), p.max(q))) {
                            continue;
                        }
                    }
                    // Pads of one part under one number are one pin, also
                    // where each carries a dummy net of its own.
                    if let (Item::Pad(p), Item::Pad(q)) = (a.item, c.item) {
                        let (p, q) = (&g.pads[p], &g.pads[q]);
                        if p.component.is_some()
                            && p.component == q.component
                            && !p.name.is_empty()
                            && p.name == q.name
                        {
                            continue;
                        }
                    }
                    if !ties.is_empty() {
                        if let (Some(p), Some(q)) = (owner(a.item), owner(c.item)) {
                            if p == q && ties.contains(&(p as usize)) {
                                continue;
                            }
                        }
                    }
                    let Some((gap_need, rule)) = needs.of(a, c, seen) else {
                        continue;
                    };
                    // Poured copper is flattened into short chords, which
                    // can cut up to a few tenths of a mil into a gap.
                    // Arcs too, by a hair.
                    let slack = if a.obj == Obj::Pour || c.obj == Obj::Pour {
                        0.35
                    } else if a.obj == Obj::Arc || c.obj == Obj::Arc {
                        0.03
                    } else {
                        // Half a micron: what a file's own rounding makes.
                        0.025
                    };
                    if gap < gap_need - slack {
                        close.push((i, j, gap, gap_need, rule));
                    }
                }
            }
        }
    };
    let next = std::sync::atomic::AtomicUsize::new(0);
    const BLOCK: usize = 256;
    let work = || {
        let mut met = vec![0u32; items.len()];
        let mut close = Vec::new();
        let seen: Seen = Default::default();
        loop {
            let from = next.fetch_add(BLOCK, std::sync::atomic::Ordering::Relaxed);
            if from >= items.len() {
                return close;
            }
            for i in from..(from + BLOCK).min(items.len()) {
                look(i, &mut met, &seen, &mut close);
            }
        }
    };
    let hands = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let mut close: Vec<Close> = if hands < 2 || items.len() < 4 * BLOCK {
        work()
    } else {
        std::thread::scope(|s| {
            let all: Vec<_> = (0..hands).map(|_| s.spawn(work)).collect();
            all.into_iter().flat_map(|h| h.join().unwrap()).collect()
        })
    };
    close.sort_by_key(|c| (c.0, c.1));
    for (i, j, gap, gap_need, rule) in close {
        let (a, c) = (&items[i], &items[j]);
        let Some(l) = a.layer else { continue };
        let (x, y) = if a.item <= c.item { (a, c) } else { (c, a) };
        let key = (x.item, y.item, l);
        let ca = center(&x.shape);
        let cb = center(&y.shape);
        let v = Violation {
            kind: if gap <= 0.0 {
                Kind::Short
            } else {
                Kind::Clearance
            },
            layer: Some(l),
            at: [(ca[0] + cb[0]) / 2.0, (ca[1] + cb[1]) / 2.0],
            nets: [x.net, y.net],
            items: [Some(x.item), Some(y.item)],
            objects: [Some(x.obj), Some(y.obj)],
            found: gap.max(0.0),
            need: gap_need,
            rule: needs.name(rule).to_string(),
        };
        match worst.get(&key) {
            Some(&k) if out[k].found <= v.found => {}
            Some(&k) => out[k] = v,
            None => {
                worst.insert(key, out.len());
                out.push(v);
            }
        }
    }
    // Copper sitting inside a copper area of another net.
    let strips: Vec<Strips> = (areas.iter())
        .map(|(_, _, rings, bb)| Strips::new(rings, *bb))
        .collect();
    for a in items
        .iter()
        .filter(|c| !matches!(c.obj, Obj::Pour | Obj::Region))
    {
        let Some(l) = a.layer else { continue };
        let p = center(&a.shape);
        for ((al, ai, _, bb), strips) in areas.iter().zip(&strips) {
            if *al != l || p[0] < bb[0] || p[0] > bb[2] || p[1] < bb[1] || p[1] > bb[3] {
                continue;
            }
            let f = &board.geometry.polygons[*ai];
            if f.net == a.net || f.net.is_none() || (a.net.is_none() && !free_pin(a)) {
                continue;
            }
            if strips.holds(p) {
                let key = (
                    a.item.min(Item::Polygon(*ai)),
                    a.item.max(Item::Polygon(*ai)),
                    l,
                );
                if worst.contains_key(&key) {
                    if let Some(&k) = worst.get(&key) {
                        out[k].kind = Kind::Short;
                        out[k].found = 0.0;
                    }
                    continue;
                }
                worst.insert(key, out.len());
                out.push(Violation {
                    kind: Kind::Short,
                    layer: Some(l),
                    at: p,
                    nets: [a.net, f.net],
                    items: [Some(a.item), Some(Item::Polygon(*ai))],
                    objects: [
                        Some(a.obj),
                        Some(if f.pour.is_some() {
                            Obj::Pour
                        } else {
                            Obj::Region
                        }),
                    ],
                    found: 0.0,
                    need: 0.0,
                    rule: "short".into(),
                });
            }
        }
    }

    // Copper in or too near a keepout, whatever its net. One report for
    // each piece of copper, keepout and layer, the worst kept.
    use crate::geometry::bars;
    let mut worst: HashMap<(Item, Item, u8), usize> = HashMap::new();
    let layers = board.stackup.copper_layers().count().max(1) as u8;
    for k in crate::keepout::all(board) {
        let keep = Copper {
            layer: k.layer,
            net: None,
            obj: Obj::Keepout,
            shape: k.shape,
            item: k.item,
            component: k.component,
        };
        let own = |i: Item| {
            k.component.is_some()
                && k.component
                    == match i {
                        Item::Polygon(i) => g.polygons[i].component,
                        _ => owner(i),
                    }
        };
        // What this keepout lets by.
        let barred = |a: &Copper| {
            k.bars
                & match (a.item, a.obj) {
                    (Item::Via(_), _) => bars::VIA,
                    (_, Obj::Track | Obj::Arc) => bars::TRACK,
                    (_, Obj::Pour | Obj::Region) => bars::COPPER,
                    (_, Obj::SmdPad) => bars::SMD_PAD,
                    _ => bars::TH_PAD,
                }
                != 0
        };
        let b = keep.shape.bbox();
        let cells = |v: f64| (v / CELL).floor() as i32;
        let mut found = |a: &Copper, l: u8, gap: f64, need: f64, rule: &str, at: P| {
            let v = Violation {
                kind: Kind::Keepout,
                layer: Some(l),
                at,
                nets: [a.net, None],
                items: [Some(a.item), Some(k.item)],
                objects: [Some(a.obj), Some(keep.obj)],
                found: gap.max(0.0),
                need,
                rule: rule.to_string(),
            };
            match worst.get(&(a.item, k.item, l)) {
                Some(&i) if out[i].found <= v.found => {}
                Some(&i) => out[i] = v,
                None => {
                    worst.insert((a.item, k.item, l), out.len());
                    out.push(v);
                }
            }
        };
        for l in k.layer.map_or(0..=layers - 1, |l| l..=l) {
            let mut seen = HashSet::new();
            for gx in cells(b[0] - max_gap)..=cells(b[2] + max_gap) {
                for gy in cells(b[1] - max_gap)..=cells(b[3] + max_gap) {
                    for &i in grid.get(&(l, gx, gy)).into_iter().flatten() {
                        let a = &items[i];
                        if !seen.insert(i) || own(a.item) || !barred(a) {
                            continue;
                        }
                        let gap = shape_gap(&a.shape, &keep.shape);
                        if gap >= max_gap {
                            continue;
                        }
                        let Some((gap_need, rule)) = need(a, &keep) else {
                            continue;
                        };
                        // As above, for copper flattened into chords.
                        let slack = if a.obj == Obj::Pour { 0.35 } else { 0.03 };
                        // Areas over a keepout are looked for below: here
                        // one may only lie against it, which a gap of
                        // nothing allows.
                        let on = gap <= 0.0 && !matches!(a.obj, Obj::Pour | Obj::Region);
                        if gap < gap_need - slack || on {
                            let c = center(&a.shape);
                            found(a, l, gap, gap_need, rule, c);
                        }
                    }
                }
            }
            // Copper areas right over it.
            if k.bars & bars::COPPER == 0 {
                continue;
            }
            // Points well inside it, so that copper filled exactly up to its
            // edge is not taken for copper over it.
            let deep = match &keep.shape {
                Shape::Capsule { a, .. } => vec![*a],
                Shape::Poly(v) => within(v, 0.4),
            };
            for (al, i, rings, bb) in areas.iter().filter(|a| a.0 == l) {
                if bb[0] > b[2] || bb[2] < b[0] || bb[1] > b[3] || bb[3] < b[1] {
                    continue;
                }
                let f = &g.polygons[*i];
                let over = |p: P| inside(p, &rings[0]) && !rings[1..].iter().any(|h| inside(p, h));
                let at = (deep.iter().copied().find(|&p| over(p))).or_else(|| {
                    let Shape::Poly(v) = &keep.shape else {
                        return None;
                    };
                    let far = |p: P| {
                        (0..v.len())
                            .all(|k| crate::route::point_seg(p, v[k], v[(k + 1) % v.len()]) > 0.4)
                    };
                    (rings.iter().flatten().copied()).find(|&p| {
                        p[0] > b[0]
                            && p[0] < b[2]
                            && p[1] > b[1]
                            && p[1] < b[3]
                            && inside(p, v)
                            && far(p)
                    })
                });
                if let Some(at) = at.filter(|_| !own(Item::Polygon(*i))) {
                    let a = Copper {
                        layer: Some(*al),
                        net: f.net,
                        obj: if f.pour.is_some() {
                            Obj::Pour
                        } else {
                            Obj::Region
                        },
                        shape: Shape::Poly(Vec::new()),
                        item: Item::Polygon(*i),
                        component: f.component,
                    };
                    found(&a, l, 0.0, 0.0, "keepout", at);
                }
            }
        }
    }

    // Track widths.
    let mut widths: Vec<&Rule> = board
        .rules
        .iter()
        .filter(|r| r.enabled && r.kind.eq_ignore_ascii_case("Width"))
        .collect();
    widths.sort_by_key(|r| r.priority);
    type Limits = Option<(f64, f64, String)>;
    type Drawn = (Option<u32>, Obj, Option<u8>, [i64; 4]);
    let mut width_rule: HashMap<Drawn, Limits> = HashMap::new();
    // Where an object lies matters only when a rule names a room.
    let by_place = widths.iter().any(|r| fab::asks_place(r));
    let mut width_of = |net: Option<u32>, obj: Obj, layer: Option<u8>, bb: [f64; 4]| {
        let place = if by_place {
            bb.map(|v| (v * 1e3).round() as i64)
        } else {
            [0; 4]
        };
        width_rule
            .entry((net, obj, layer, place))
            .or_insert_with(|| {
                let mut s = info.subject(net, obj);
                s.layer = layer.and_then(|l| Some(info.layers.get(l as usize)?.as_str()));
                s.bbox = Some(bb);
                widths.iter().find_map(|r| {
                    let scope = r.scope.first().map(String::as_str).unwrap_or("All");
                    if judge(scope, &s) != Some(true) {
                        return None;
                    }
                    let min = param(r, "MINLIMIT")
                        .and_then(Length::parse)
                        .map(Length::mil)
                        .unwrap_or(0.0);
                    let max = param(r, "MAXLIMIT")
                        .and_then(Length::parse)
                        .map(Length::mil)
                        .unwrap_or(f64::MAX);
                    Some((min, max, r.name.clone()))
                })
            })
            .clone()
    };
    let g = &board.geometry;
    let mut width_check = |item: Item,
                           net: Option<u32>,
                           obj: Obj,
                           w: f64,
                           layer: Option<u8>,
                           at: P,
                           run: &[P],
                           out: &mut Vec<Violation>| {
        let mut bb = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for p in run {
            for k in 0..2 {
                bb[k] = bb[k].min(p[k] - w / 2.0);
                bb[k + 2] = bb[k + 2].max(p[k] + w / 2.0);
            }
        }
        if let Some((min, max, rule)) = width_of(net, obj, layer, bb) {
            let need = if w < min - 0.01 {
                min
            } else if w > max + 0.01 {
                max
            } else {
                return;
            };
            out.push(Violation {
                kind: Kind::Width,
                layer,
                at,
                nets: [net, None],
                items: [Some(item), None],
                objects: [Some(obj), None],
                found: w,
                need,
                rule,
            });
        }
    };
    for (i, t) in g.tracks.iter().enumerate() {
        if let LayerRef::Copper(l) = t.layer {
            let (a, b) = (pt(t.start), pt(t.end));
            width_check(
                Item::Track(i),
                t.net,
                Obj::Track,
                t.width.mil(),
                Some(l),
                [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0],
                &[a, b],
                &mut out,
            );
        }
    }
    for (i, a) in g.arcs.iter().enumerate() {
        if let LayerRef::Copper(l) = a.layer {
            let (c, r) = (pt(a.center), a.radius.mil());
            let turn = (a.end_deg - a.start_deg).rem_euclid(360.0);
            let on = |k: usize| {
                let (y, x) = (a.start_deg + turn * k as f64 / 8.0).to_radians().sin_cos();
                [c[0] + r * x, c[1] + r * y]
            };
            width_check(
                Item::Arc(i),
                a.net,
                Obj::Arc,
                a.width.mil(),
                Some(l),
                c,
                &std::array::from_fn::<P, 9, _>(on),
                &mut out,
            );
        }
    }

    // Connections still to be made, each where the pieces come nearest.
    for a in crate::airlines::open_ends(board) {
        let long = (a.ends[0][0] - a.ends[1][0]).hypot(a.ends[0][1] - a.ends[1][1]);
        let end = |k: usize| {
            let named = a.pads[k].map(|i| &g.pads[i]).and_then(|p| {
                let c = board.components.get(p.component? as usize)?;
                Some(format!("{}-{}", c.designator, p.name))
            });
            named.unwrap_or_else(|| format!("({:.1}, {:.1})", a.ends[k][0], a.ends[k][1]))
        };
        let obj = |k: usize| {
            a.pads[k].map(|i| match g.pads[i].hole.0 > 0 {
                true => Obj::ThPad,
                false => Obj::SmdPad,
            })
        };
        out.push(Violation {
            kind: Kind::Unrouted,
            layer: None,
            at: a.ends[1],
            nets: [Some(a.net), None],
            items: [a.pads[1].map(Item::Pad), a.pads[0].map(Item::Pad)],
            objects: [obj(1), obj(0)],
            found: long,
            need: 0.0,
            rule: if long < 0.5 {
                format!(
                    "not joined at {}: its copper there is on two layers",
                    end(1)
                )
            } else {
                format!("not joined from {} to {}, {long:.0} mil", end(0), end(1))
            },
        });
    }

    fab::check(board, &info, &items, &mut out);
    si::check(board, &info, &mut out);
    crate::backdrill::check(board, fallback, &mut out);
    crate::bondcheck::check(board, &mut out);
    more::check(board, &info, &items, &areas, &mut out);

    // One report per place: copies of the same track or via (imported
    // boards often hold them, stacked) each met the same neighbour and
    // listed one short up to eight times.
    let mut once = std::collections::HashSet::new();
    out.retain(|v| {
        let mut nets = v.nets;
        let mut objs = v.objects.map(|o| o.map(|o| format!("{o:?}")));
        if (nets[1], &objs[1]) < (nets[0], &objs[0]) {
            nets.swap(0, 1);
            objs.swap(0, 1);
        }
        once.insert((
            v.kind,
            v.layer,
            (v.at[0] * 10.0).round() as i64,
            (v.at[1] * 10.0).round() as i64,
            nets,
            objs,
            (v.found * 100.0).round() as i64,
            v.rule.clone(),
        ))
    });
    out.sort_by(|a, b| {
        let rank = |k: Kind| Kind::ALL.iter().position(|&x| x == k).unwrap_or(0);
        rank(a.kind).cmp(&rank(b.kind)).then(
            a.found
                .partial_cmp(&b.found)
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
    once_per_barrel(&mut out);
    // At most `limit` of each kind, so thousands of one kind do not hide
    // the others.
    let mut seen: HashMap<Kind, usize> = HashMap::new();
    out.retain(|v| {
        let n = seen.entry(v.kind).or_insert(0);
        *n += 1;
        *n <= limit
    });
    out
}

/// Vias and through-hole pads meet alike on every layer: what is found of
/// them on several layers is told once, on none in particular.
fn once_per_barrel(out: &mut Vec<Violation>) {
    type Same = (Kind, [Option<Item>; 2], i64, String);
    let key = |v: &Violation| -> Option<Same> {
        let through = |o: &Option<Obj>| matches!(o, None | Some(Obj::Via | Obj::ThPad));
        let fits = v.layer.is_some() && v.items[0].is_some() && v.objects.iter().all(through);
        fits.then(|| {
            let mut items = v.items;
            items.sort();
            let found = (v.found * 100.0).round() as i64;
            (v.kind, items, found, v.rule.clone())
        })
    };
    let mut count: HashMap<Same, usize> = HashMap::new();
    for k in out.iter().filter_map(key) {
        *count.entry(k).or_default() += 1;
    }
    out.retain_mut(|v| {
        let Some(n) = key(v).and_then(|k| count.get_mut(&k)) else {
            return true;
        };
        match *n {
            0 => false,
            1 => true,
            _ => {
                *n = 0;
                v.layer = None;
                true
            }
        }
    });
}

/// One line for a violation, with net names.
pub fn describe(board: &Board, v: &Violation) -> String {
    let net = |n: Option<u32>| {
        n.and_then(|n| board.nets.get(n as usize))
            .map(|n| n.name.clone())
            .unwrap_or_else(|| "no net".into())
    };
    let obj = |o: Option<Obj>| o.map(Obj::label).unwrap_or("");
    match v.kind {
        Kind::Clearance => format!(
            "{} ({}) to {} ({}): {:.2} mil, needs {:.2} ({})",
            net(v.nets[0]),
            obj(v.objects[0]),
            net(v.nets[1]),
            obj(v.objects[1]),
            v.found,
            v.need,
            v.rule
        ),
        Kind::Short => format!(
            "{} ({}) touches {} ({})",
            net(v.nets[0]),
            obj(v.objects[0]),
            net(v.nets[1]),
            obj(v.objects[1])
        ),
        Kind::Width => format!(
            "{} {}: {:.2} mil wide, rule allows {} {:.2} ({})",
            net(v.nets[0]),
            obj(v.objects[0]),
            v.found,
            if v.found < v.need {
                "at least"
            } else {
                "at most"
            },
            v.need,
            v.rule
        ),
        Kind::Keepout if v.found <= 0.0 => {
            format!("{} {} in a keepout", net(v.nets[0]), obj(v.objects[0]))
        }
        Kind::Keepout => format!(
            "{} {} {:.2} mil from a keepout, rule asks {:.2} ({})",
            net(v.nets[0]),
            obj(v.objects[0]),
            v.found,
            v.need,
            v.rule
        ),
        Kind::Unrouted => format!("{}: {}", net(v.nets[0]), v.rule),
        Kind::ReturnPath | Kind::Crosstalk => si::describe(board, v),
        Kind::ViaStub | Kind::Backdrill => crate::backdrill::describe(board, v),
        Kind::WireBond => crate::bondcheck::describe(board, v),
        Kind::Height
        | Kind::NetAntennae
        | Kind::SmdToCorner
        | Kind::SmdNeckDown
        | Kind::ViasUnderSmd
        | Kind::ViaCount
        | Kind::ViaStyle
        | Kind::AcuteAngle
        | Kind::Length
        | Kind::Unpoured
        | Kind::EdgePlating
        | Kind::MissingLayer => more::describe(board, v),
        _ => fab::describe(board, v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;
    use std::collections::BTreeMap;

    fn p(x: f64, y: f64) -> Point {
        Point {
            x: Length::from_mil(x),
            y: Length::from_mil(y),
        }
    }

    fn track(net: u32, y: f64, w: f64) -> Track {
        Track {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(net),
            start: p(0.0, y),
            end: p(1000.0, y),
            width: Length::from_mil(w),
            text: false,
        }
    }

    fn rule(kind: &str, scope: [&str; 2], prio: i64, params: &[(&str, &str)]) -> Rule {
        Rule {
            kind: kind.into(),
            name: format!("{kind}{prio}"),
            enabled: true,
            priority: prio,
            scope: scope.iter().map(|s| s.to_string()).collect(),
            params: params
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>(),
        }
    }

    fn board() -> Board {
        let mut b = Board::default();
        for n in ["A", "B", "CLK_P"] {
            b.nets.push(Net {
                name: n.into(),
                pieces: 1,
                ..Default::default()
            });
        }
        b.net_classes.push(NetClass {
            name: "Fast".into(),
            members: vec!["CLK_P".into()],
        });
        b.rules
            .push(rule("Clearance", ["All", "All"], 2, &[("GAP", "8mil")]));
        b.rules.push(rule(
            "Clearance",
            ["InNetClass('Fast')", "All"],
            1,
            &[("GAP", "20mil")],
        ));
        b.rules.push(rule(
            "Width",
            ["All", "All"],
            1,
            &[("MINLIMIT", "5mil"), ("MAXLIMIT", "50mil")],
        ));
        b
    }

    /// A via is judged on each layer by that layer's rule, whichever it
    /// was met on first.
    #[test]
    fn a_layers_clearance_holds_for_vias_there() {
        let mut b = board();
        let layer = |name: &str| StackLayer {
            name: name.into(),
            kind: LayerKind::Copper,
            thickness: Length::from_mil(1.4),
            altium_id: None,
            dielectric_constant: None,
            roughness_um: None,
            loss_tangent: None,
            material: None,
            spec_ghz: None,
            etch_factor: None,
        };
        b.stackup.layers = vec![layer("L1"), layer("L2")];
        b.rules.push(rule(
            "Clearance",
            ["OnLayer('L1')", "All"],
            0,
            &[("GAP", "4mil")],
        ));
        // 6 mil from a via on both layers: enough on L1 only.
        for l in 0..2 {
            let mut t = track(0, 0.0, 10.0);
            t.layer = LayerRef::Copper(l);
            b.geometry.tracks.push(t);
        }
        b.geometry.vias.push(Via {
            net: Some(1),
            from_layer: 0,
            to_layer: 1,
            at: p(500.0, 21.0),
            diameter: Length::from_mil(20.0),
            hole: Length::from_mil(10.0),
            rings: Default::default(),
            fab: Default::default(),
        });
        let v = check(&b, 100);
        let v: Vec<_> = v.iter().filter(|v| v.kind == Kind::Clearance).collect();
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!((v[0].layer, v[0].need), (Some(1), 8.0));
    }

    /// Strips answer as going round every edge does.
    #[test]
    fn strips_find_what_lies_in_a_pour() {
        let ring = |x: f64, y: f64, r: f64, n: usize| -> Vec<P> {
            (0..n)
                .map(|k| (k as f64 / n as f64 * std::f64::consts::TAU).sin_cos())
                .map(|(s, c)| [x + r * c, y + r * s * (1.0 + 0.3 * (5.0 * c).cos())])
                .collect()
        };
        let rings = vec![
            ring(0.0, 0.0, 200.0, 90),
            ring(40.0, 30.0, 30.0, 12),
            ring(-70.0, -20.0, 45.0, 4),
        ];
        let mut bb = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for q in &rings[0] {
            bb = [
                bb[0].min(q[0]),
                bb[1].min(q[1]),
                bb[2].max(q[0]),
                bb[3].max(q[1]),
            ];
        }
        let s = Strips::new(&rings, bb);
        for i in -26..=26 {
            for j in -30..=30 {
                let c = [i as f64 * 9.3, j as f64 * 9.7];
                let on = inside(c, &rings[0]) && !rings[1..].iter().any(|h| inside(c, h));
                assert_eq!(s.holds(c), on, "{c:?}");
                let d = (rings.iter())
                    .flat_map(|v| (0..v.len()).map(|k| (v[k], v[(k + 1) % v.len()])))
                    .map(|(a, b)| crate::route::point_seg(c, a, b))
                    .fold(f64::MAX, f64::min);
                assert_eq!(s.meets(c, 6.0), on || d <= 6.0, "{c:?}");
                assert_eq!(s.gap(c, 6.0) <= 6.0, d <= 6.0);
            }
        }
    }

    /// The routers keep a class-to-class gap only between those nets, and
    /// a room's gap only in the room.
    #[test]
    fn route_gaps_between_classes_and_in_rooms() {
        let mut b = board();
        b.net_classes.push(NetClass {
            name: "HV".into(),
            members: vec!["A".into()],
        });
        b.rules.push(rule(
            "Clearance",
            ["InNetClass('HV')", "InNet('B')"],
            0,
            &[("GAP", "40mil")],
        ));
        let mut room = rule("RoomDefinition", ["All", "All"], 1, &[]);
        room.name = "DAC".into();
        for (i, (x, y)) in [(0, 0), (100, 0), (100, 100), (0, 100), (0, 0)]
            .into_iter()
            .enumerate()
        {
            room.params.insert(format!("VX{i}"), format!("{x}mil"));
            room.params.insert(format!("VY{i}"), format!("{y}mil"));
        }
        b.rules.push(room);
        b.rules.push(rule(
            "Clearance",
            ["WithinRoom('DAC')", "All"],
            0,
            &[("GAP", "60mil")],
        ));
        let g = route_gaps(&b);
        assert_eq!((g.pairs.len(), g.rooms.len()), (1, 1));
        // The class rule is not a gap of A against everything.
        assert_eq!(net_rules(&b)[0].1, Some(8.0));
        let mut obs = crate::route::Obstacles::new(&b);
        // Net B along y = 0, 10 mil wide.
        obs.add(Some(0), [0.0, 0.0], [1000.0, 0.0], 5.0, Some(1));
        // 20 mil from B, far from the room: A (HV) needs 40, CLK_P 8.
        let (p, q) = ([400.0, 30.0], [600.0, 30.0]);
        assert!(obs.check_track(0, p, q, 10.0, Some(0), 8.0).is_some());
        assert!(obs.check_track(0, p, q, 10.0, Some(2), 8.0).is_none());
        // 40 mil from B inside the room: 60 asked of every net.
        let (p, q) = ([20.0, 50.0], [80.0, 50.0]);
        assert!(obs.check_track(0, p, q, 10.0, Some(2), 8.0).is_some());
        let (p, q) = ([420.0, 50.0], [480.0, 50.0]);
        assert!(obs.check_track(0, p, q, 10.0, Some(2), 8.0).is_none());
    }

    #[test]
    fn alternate_footprints_on_one_spot() {
        let mut b = board();
        b.stackup.layers.push(StackLayer {
            name: "Top".into(),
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
        for n in ["D1", "D2"] {
            b.nets.push(Net {
                name: n.into(),
                pieces: 1,
                ..Default::default()
            });
        }
        // Two footprints on one centre: pins 1 and 2 on nets A and B, pin 3
        // left unused with a dummy net each (3 and 4).
        let pad = |part: u32, name: &str, x: f64, net: u32, w: f64| Pad {
            layer: LayerRef::Copper(0),
            net: Some(net),
            component: Some(part),
            name: name.into(),
            at: p(x, 0.0),
            size_x: Length::from_mil(w),
            size_y: Length::from_mil(20.0),
            hole: Length(0),
            shape: PadShape::Rect,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        };
        for (part, w, dummy) in [(0u32, 14.0, 3u32), (1, 10.0, 4)] {
            b.components.push(Component {
                designator: format!("T{}", part + 1),
                footprint: "BALUN".into(),
                library_ref: None,
                x: Length(0),
                y: Length(0),
                rotation_deg: 0.0,
                side: Side::Top,
                sheet: None,
                params: Default::default(),
                locked: false,
            });
            b.geometry.pads.push(pad(part, "1", 0.0, 0, w));
            b.geometry.pads.push(pad(part, "2", 40.0, 1, w));
            b.geometry
                .pads
                .push(pad(part, "3", 80.0 + part as f64 * 3.0, dummy, w));
        }
        let v = check(&b, 100);
        assert!(!v.iter().any(|v| v.kind == Kind::Short), "{v:?}");
        // One footprint alone over another net's pad is still a short.
        b.geometry.pads[4].net = Some(2);
        b.geometry.pads[1].net = Some(1);
        let v = check(&b, 100);
        assert!(v.iter().any(|v| v.kind == Kind::Short));
    }

    #[test]
    fn net_ties_may_join_their_nets() {
        let mut b = board();
        b.stackup.layers.push(StackLayer {
            name: "Top".into(),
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
        b.components.push(Component {
            designator: "X1".into(),
            footprint: "TIE".into(),
            library_ref: None,
            x: Length(0),
            y: Length(0),
            rotation_deg: 0.0,
            side: Side::Top,
            sheet: None,
            params: Default::default(),
            locked: false,
        });
        for (name, x, net) in [("1", 0.0, 0u32), ("2", 30.0, 1)] {
            b.geometry.pads.push(Pad {
                layer: LayerRef::Copper(0),
                net: Some(net),
                component: Some(0),
                name: name.into(),
                at: p(x, 0.0),
                size_x: Length::from_mil(20.0),
                size_y: Length::from_mil(20.0),
                hole: Length(0),
                shape: PadShape::Rect,
                rotation_deg: 0.0,
                outline: Vec::new(),
                stack: Vec::new(),
                fab: Default::default(),
            });
        }
        // The tie's own copper bridge, on net 0, over pad 2 of net 1.
        b.geometry.tracks.push(Track {
            layer: LayerRef::Copper(0),
            net: Some(0),
            start: p(0.0, 0.0),
            end: p(30.0, 0.0),
            width: Length::from_mil(10.0),
            component: Some(0),
            text: false,
        });
        let shorts = |b: &Board| {
            check(b, 100)
                .iter()
                .filter(|v| v.kind == Kind::Short)
                .count()
        };
        assert!(shorts(&b) > 0);
        crate::nettie::set(&mut b, &["X1".to_string()], true);
        assert_eq!(shorts(&b), 0);
        // Other copper over the tie is still a short.
        b.geometry.tracks[0].component = None;
        assert!(shorts(&b) > 0);
    }

    #[test]
    fn scopes() {
        let b = board();
        let info = NetInfo::new(&b);
        let s = info.subject(Some(2), Obj::Track);
        assert_eq!(
            judge("InNetClass('Fast') and not InNet('A')", &s),
            Some(true)
        );
        assert_eq!(judge("(InNet('A') or IsVia)", &s), Some(false));
        // A room the board does not have holds nothing.
        assert_eq!(judge("WithinRoom('X')", &s), Some(false));
        assert_eq!(judge("IsPad and HoleSize = 45", &s), Some(false));
        assert_eq!(judge("IsTrack and HoleSize = 45", &s), None);
        let mut s = info.subject(Some(2), Obj::ThPad);
        s.hole = Some(39.0);
        assert_eq!(judge("IsPad and HoleSize <= 39", &s), Some(true));
        assert_eq!(judge("IsPad and HoleSize = 45", &s), Some(false));
        assert_eq!(judge("OnLayer('L2')", &s), None);
        s.layer = Some("L2");
        assert_eq!(judge("OnLayer('L2') and IsPad", &s), Some(true));
        assert_eq!(judge("not InNet('A') or WithinRoom('X')", &s), Some(true));
    }

    #[test]
    fn rooms() {
        let mut b = board();
        let mut room = rule("RoomDefinition", ["All", "All"], 1, &[]);
        room.name = "DAC".into();
        room.enabled = false;
        for (i, (x, y)) in [(0, 0), (100, 0), (100, 100), (0, 100), (0, 0)]
            .into_iter()
            .enumerate()
        {
            room.params.insert(format!("VX{i}"), format!("{x}mil"));
            room.params.insert(format!("VY{i}"), format!("{y}mil"));
        }
        b.rules.push(room);
        let info = NetInfo::new(&b);
        let mut s = info.subject(Some(0), Obj::Via);
        assert_eq!(judge("WithinRoom('DAC')", &s), None, "no place");
        s.bbox = Some([10.0, 10.0, 20.0, 20.0]);
        assert_eq!(judge("WithinRoom('DAC')", &s), Some(true));
        assert_eq!(judge("WithinRoom('FMC')", &s), Some(false));
        s.bbox = Some([90.0, 10.0, 110.0, 20.0]);
        assert_eq!(judge("WithinRoom('DAC')", &s), Some(false));
        assert_eq!(judge("TouchesRoom('DAC')", &s), Some(true));
        s.bbox = Some([-50.0, -50.0, 150.0, 150.0]);
        assert_eq!(judge("TouchesRoom('DAC')", &s), Some(true), "around it");
        s.bbox = Some([200.0, 10.0, 210.0, 20.0]);
        assert_eq!(judge("TouchesRoom('DAC')", &s), Some(false));
    }

    #[test]
    fn room_rules_apply_inside_their_room() {
        let mut b = board();
        // A and B 10 mil apart edge to edge: fine under 8 mil, not under
        // the 12 mil of a rule for room R.
        b.geometry.tracks.push(track(0, 0.0, 10.0));
        b.geometry.tracks.push(track(1, 20.0, 10.0));
        b.rules.push(rule(
            "Clearance",
            ["WithinRoom('R')", "All"],
            1,
            &[("GAP", "12mil")],
        ));
        let mut room = rule("RoomDefinition", ["All", "All"], 1, &[]);
        room.name = "R".into();
        let mut add = |x: f64, y: f64, i: usize| {
            room.params.insert(format!("VX{i}"), format!("{x}mil"));
            room.params.insert(format!("VY{i}"), format!("{y}mil"));
        };
        // Far from the tracks first: the rule does not apply.
        for (i, (x, y)) in [(0.0, 500.0), (100.0, 500.0), (100.0, 600.0), (0.0, 600.0)]
            .into_iter()
            .enumerate()
        {
            add(x, y, i);
        }
        b.rules.push(room.clone());
        assert!(check(&b, 100).is_empty());
        // Around them: it does.
        let room = b.rules.last_mut().unwrap();
        for (i, (x, y)) in [
            (-50.0, -50.0),
            (1050.0, -50.0),
            (1050.0, 50.0),
            (-50.0, 50.0),
        ]
        .into_iter()
        .enumerate()
        {
            room.params.insert(format!("VX{i}"), format!("{x}mil"));
            room.params.insert(format!("VY{i}"), format!("{y}mil"));
        }
        let v = check(&b, 100);
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].need, 12.0);
    }

    #[test]
    fn clearance_short_and_width() {
        let mut b = board();
        // A and B 10 mil apart edge to edge: fine under 8 mil.
        b.geometry.tracks.push(track(0, 0.0, 10.0));
        b.geometry.tracks.push(track(1, 20.0, 10.0));
        assert!(check(&b, 100).is_empty());
        // The clock 15 mil from B breaks its 20 mil class rule.
        b.geometry.tracks.push(track(2, 40.0, 10.0));
        let v = check(&b, 100);
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].kind, Kind::Clearance);
        assert!((v[0].found - 10.0).abs() < 1e-6 && v[0].need == 20.0);
        // Crossing tracks short.
        b.geometry.tracks.push(Track {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(0),
            start: p(500.0, -100.0),
            end: p(500.0, 100.0),
            width: Length::from_mil(4.0),
            text: false,
        });
        let v = check(&b, 100);
        assert_eq!(
            v.iter().filter(|v| v.kind == Kind::Short).count(),
            2,
            "{v:?}"
        );
        assert_eq!(v.iter().filter(|v| v.kind == Kind::Width).count(), 1);
        // A stacked copy of the crossing track (imported boards hold them)
        // does not list the same shorts again.
        let copy = b.geometry.tracks.last().unwrap().clone();
        b.geometry.tracks.push(copy);
        let v = check(&b, 100);
        assert_eq!(
            v.iter().filter(|v| v.kind == Kind::Short).count(),
            2,
            "{v:?}"
        );
    }

    fn smd_pad(net: u32, x: f64, y: f64) -> Pad {
        Pad {
            layer: LayerRef::Copper(0),
            net: Some(net),
            component: None,
            name: "1".into(),
            at: p(x, y),
            size_x: Length::from_mil(40.0),
            size_y: Length::from_mil(20.0),
            hole: Length(0),
            shape: PadShape::Rect,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        }
    }

    fn seg(net: u32, a: (f64, f64), b: (f64, f64), w: f64) -> Track {
        Track {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(net),
            start: p(a.0, a.1),
            end: p(b.0, b.1),
            width: Length::from_mil(w),
            text: false,
        }
    }

    fn kinds(b: &Board, k: Kind) -> Vec<Violation> {
        check(b, 10_000)
            .into_iter()
            .filter(|v| v.kind == k)
            .collect()
    }

    #[test]
    fn net_antennae_finds_dangling_ends() {
        let mut b = board();
        b.rules.push(rule(
            "NetAntennae",
            ["All", "All"],
            1,
            &[("NETANTENNAETOLERANCE", "0mil")],
        ));
        b.geometry.pads.push(smd_pad(0, 0.0, 0.0));
        b.geometry.pads.push(smd_pad(0, 500.0, 0.0));
        // Pad to pad: joined at both ends.
        b.geometry
            .tracks
            .push(seg(0, (0.0, 0.0), (500.0, 0.0), 8.0));
        // A stub off the middle: its far end leads nowhere.
        b.geometry
            .tracks
            .push(seg(0, (250.0, 0.0), (250.0, 300.0), 8.0));
        let v = kinds(&b, Kind::NetAntennae);
        assert_eq!(v.len(), 1, "{v:?}");
        assert!((v[0].at[1] - 300.0).abs() < 1e-6);
        assert!(describe(&b, &v[0]).contains("joined to nothing"));
    }

    #[test]
    fn smd_neck_down_and_corner() {
        let mut b = board();
        b.rules
            .push(rule("SMDNeckDown", ["All", "All"], 1, &[("PERCENT", "50")]));
        b.rules.push(rule(
            "SMDToCorner",
            ["All", "All"],
            1,
            &[("DISTANCE", "30mil")],
        ));
        b.geometry.pads.push(smd_pad(0, 0.0, 0.0));
        // 15 mil wide out of a 20 mil pad (75%), bending 10 mil past the
        // pad's edge (x = 20).
        b.geometry
            .tracks
            .push(seg(0, (0.0, 0.0), (30.0, 0.0), 15.0));
        b.geometry
            .tracks
            .push(seg(0, (30.0, 0.0), (30.0, 200.0), 15.0));
        let neck = kinds(&b, Kind::SmdNeckDown);
        assert_eq!(neck.len(), 1);
        assert!((neck[0].found - 75.0).abs() < 1e-6);
        let corner = kinds(&b, Kind::SmdToCorner);
        assert_eq!(corner.len(), 1, "{corner:?}");
        assert!((corner[0].found - 10.0).abs() < 0.5, "{}", corner[0].found);
    }

    #[test]
    fn vias_under_pads_count_style_and_acute_angles() {
        let mut b = board();
        b.rules.push(rule(
            "ViasUnderSMD",
            ["All", "All"],
            1,
            &[("ALLOWED", "FALSE")],
        ));
        b.rules.push(rule(
            "MaximumViaCount",
            ["All", "All"],
            1,
            &[("LIMIT", "1")],
        ));
        b.rules.push(rule(
            "RoutingVias",
            ["All", "All"],
            1,
            &[
                ("MINWIDTH", "20mil"),
                ("MAXWIDTH", "40mil"),
                ("MINHOLEWIDTH", "8mil"),
                ("MAXHOLEWIDTH", "20mil"),
            ],
        ));
        b.rules
            .push(rule("AcuteAngle", ["All", "All"], 1, &[("MINIMUM", "90")]));
        let layer = |name: &str| StackLayer {
            name: name.into(),
            altium_id: None,
            kind: LayerKind::Copper,
            thickness: Length(0),
            dielectric_constant: None,
            loss_tangent: None,
            roughness_um: None,
            material: None,
            spec_ghz: None,
            etch_factor: None,
        };
        b.stackup.layers = vec![layer("Top"), layer("Bot")];
        b.geometry.pads.push(smd_pad(0, 0.0, 0.0));
        for (x, d) in [(0.0, 24.0), (300.0, 16.0)] {
            b.geometry.vias.push(Via {
                net: Some(0),
                from_layer: 0,
                to_layer: 1,
                at: p(x, 0.0),
                diameter: Length::from_mil(d),
                hole: Length::from_mil(10.0),
                rings: Vec::new(),
                fab: Default::default(),
            });
        }
        // A 45 degree joint.
        b.geometry
            .tracks
            .push(seg(1, (500.0, 0.0), (600.0, 0.0), 8.0));
        b.geometry
            .tracks
            .push(seg(1, (600.0, 0.0), (500.0, 100.0), 8.0));
        assert_eq!(kinds(&b, Kind::ViasUnderSmd).len(), 1);
        let n = kinds(&b, Kind::ViaCount);
        assert_eq!((n.len(), n[0].found), (1, 2.0));
        let st = kinds(&b, Kind::ViaStyle);
        assert_eq!(st.len(), 1);
        assert!((st[0].found - 16.0).abs() < 1e-6);
        let ac = kinds(&b, Kind::AcuteAngle);
        assert_eq!(ac.len(), 1);
        assert!((ac[0].found - 45.0).abs() < 1e-6);
    }

    #[test]
    fn length_rule_and_unpoured_pours() {
        let mut b = board();
        b.rules.push(rule(
            "Length",
            ["InNet('A')", "All"],
            1,
            &[("MINLIMIT", "0mil"), ("MAXLIMIT", "500mil")],
        ));
        b.rules
            .push(rule("UnpouredPolygon", ["All", "All"], 1, &[]));
        b.nets[0].routed_length = Length::from_mil(800.0);
        b.nets[1].routed_length = Length::from_mil(800.0);
        b.geometry.pours.push(Pour {
            layer: LayerRef::Copper(0),
            net: Some(1),
            outline: vec![p(0.0, 0.0), p(10.0, 0.0), p(10.0, 10.0)],
            remove_dead: false,
            order: 0,
            min_island: 0.0,
            kicad: false,
            min_width: 0.0,
            connect: None,
            hatch: None,
            shelved: false,
        });
        let l = kinds(&b, Kind::Length);
        assert_eq!(l.len(), 1, "only net A has the rule");
        assert_eq!(l[0].nets[0], Some(0));
        assert_eq!(kinds(&b, Kind::Unpoured).len(), 1);
        b.geometry.pours[0].shelved = true;
        assert!(kinds(&b, Kind::Unpoured).is_empty());
    }

    #[test]
    fn plated_edge_keeps_other_nets_off_its_band() {
        let mut b = board();
        b.geometry.outline = vec![
            p(0.0, 0.0),
            p(2000.0, 0.0),
            p(2000.0, 2000.0),
            p(0.0, 2000.0),
        ];
        b.edge_plating.push(EdgePlating {
            from: p(0.0, 0.0),
            to: p(2000.0, 0.0),
            net: Some(0),
            band: Length::from_mil(40.0),
        });
        // Net B 30 mil in from the plated edge: on the 40 mil band.
        b.geometry
            .tracks
            .push(seg(1, (500.0, 30.0), (900.0, 30.0), 8.0));
        // Net A (the plating's) on the band is fine; B far in is too.
        b.geometry
            .tracks
            .push(seg(0, (500.0, 20.0), (900.0, 20.0), 8.0));
        b.geometry
            .tracks
            .push(seg(1, (500.0, 1000.0), (900.0, 1000.0), 8.0));
        let v = kinds(&b, Kind::EdgePlating);
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].nets, [Some(1), Some(0)]);
        // A run off the outline.
        b.edge_plating[0].from = p(100.0, 500.0);
        b.edge_plating[0].to = p(900.0, 500.0);
        assert!(kinds(&b, Kind::EdgePlating).iter().any(|v| v.found < 0.0));
    }

    /// A track or another part's pad on an unused pin is a fault; free
    /// copper on it is not.
    #[test]
    fn unused_pins_are_kept_clear() {
        let copper = |net, component, item| Copper {
            layer: Some(0),
            net,
            obj: Obj::Track,
            shape: Shape::Poly(Vec::new()),
            item,
            component,
        };
        let pin = copper(None, Some(3), Item::Pad(0));
        for (other, apart) in [
            (copper(Some(1), None, Item::Track(0)), true),
            (copper(None, None, Item::Track(0)), false),
            (copper(None, Some(4), Item::Pad(1)), true),
            (copper(None, Some(3), Item::Pad(1)), false),
            (copper(Some(1), Some(3), Item::Pad(1)), false),
        ] {
            assert_eq!(strangers(&pin, &other), apart);
            assert_eq!(strangers(&other, &pin), apart);
        }
        // A logo without a net may lie on a net's copper.
        let logo = copper(None, Some(5), Item::Polygon(0));
        assert!(!strangers(&logo, &copper(Some(1), None, Item::Track(0))));
    }
}
