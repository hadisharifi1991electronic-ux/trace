//! Footprint wizard: IPC-7351B land patterns from a part's package
//! dimensions (mm, minimum and maximum as the datasheet gives them), for
//! chip parts, gull-wing parts (SOIC, SOP, QFP), no-lead parts (QFN, DFN)
//! and ball grid arrays, at the three density levels. Each footprint gets
//! its pads, silkscreen, an assembly outline (mechanical 13), a courtyard
//! (mechanical 15), a `.Designator` text, its height and a 3D body.
//!
//! Lands follow IPC-7351B: Z = Lmin + 2 Jt + √(CL² + F² + P²),
//! G = Smax − 2 Jh − √(CS² + F² + P²), X = Wmin + 2 Js + √(CW² + F² + P²),
//! with the lead span S toleranced as the root sum of squares of L and T.

use crate::footprint::{Footprint, FpText};
use crate::{Arc, Extrusion, LayerRef, Length, Pad, PadShape, Point, Track};

/// Fabrication and placement tolerances (mm).
const F: f64 = 0.05;
const P: f64 = 0.025;
/// Silkscreen line width and its gap from pads (mm).
const SILK: f64 = 0.15;
const SILK_GAP: f64 = 0.2;

/// IPC-7351 density level: most (M), nominal (N) or least (L) land.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Density {
    Most,
    #[default]
    Nominal,
    Least,
}

impl Density {
    pub const ALL: [Density; 3] = [Density::Most, Density::Nominal, Density::Least];

    pub fn letter(self) -> char {
        match self {
            Density::Most => 'M',
            Density::Nominal => 'N',
            Density::Least => 'L',
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Density::Most => "Most (M)",
            Density::Nominal => "Nominal (N)",
            Density::Least => "Least (L)",
        }
    }

    fn pick(self, m: f64, n: f64, l: f64) -> f64 {
        match self {
            Density::Most => m,
            Density::Nominal => n,
            Density::Least => l,
        }
    }

    /// Courtyard excess round the part (mm).
    fn courtyard(self, bga: bool) -> f64 {
        if bga {
            self.pick(2.0, 1.0, 0.5)
        } else {
            self.pick(0.5, 0.25, 0.1)
        }
    }
}

/// A toleranced dimension (mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tol {
    pub min: f64,
    pub max: f64,
}

impl Tol {
    pub fn new(min: f64, max: f64) -> Tol {
        Tol {
            min: min.min(max),
            max: min.max(max),
        }
    }

    /// A nominal value ± `t`.
    pub fn pm(nom: f64, t: f64) -> Tol {
        Tol::new(nom - t, nom + t)
    }

    pub fn nom(&self) -> f64 {
        (self.min + self.max) / 2.0
    }

    fn tol(&self) -> f64 {
        self.max - self.min
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipKind {
    Resistor,
    Capacitor,
    Inductor,
}

impl ChipKind {
    pub const ALL: [ChipKind; 3] = [ChipKind::Resistor, ChipKind::Capacitor, ChipKind::Inductor];

    fn prefix(self) -> &'static str {
        match self {
            ChipKind::Resistor => "RESC",
            ChipKind::Capacitor => "CAPC",
            ChipKind::Inductor => "INDC",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ChipKind::Resistor => "Resistor",
            ChipKind::Capacitor => "Capacitor",
            ChipKind::Inductor => "Inductor",
        }
    }
}

/// The package to make a footprint for.
#[derive(Clone, Debug, PartialEq)]
pub enum Package {
    /// A two-terminal chip: body length `l` (terminal to terminal), width
    /// `w`, terminal length `t`, height `h`.
    Chip {
        kind: ChipKind,
        l: Tol,
        w: Tol,
        t: Tol,
        h: f64,
    },
    /// Gull-wing leads on two sides (SOIC, SOP) or four (QFP): `pins` in
    /// all, `span` toe to toe across the pin rows (`span2` the other way on
    /// four sides), lead width `b` and foot length `t`, body `d` x `e`.
    GullWing {
        pins: u32,
        four_sides: bool,
        pitch: f64,
        span: Tol,
        span2: Tol,
        b: Tol,
        t: Tol,
        d: f64,
        e: f64,
        h: f64,
    },
    /// No-lead terminals under the body edge (QFN on four sides, DFN on
    /// two): `nx` pins on each of the top and bottom sides, `ny` on the
    /// left and right; body `d` x `e`, terminal width `b` and length `t`,
    /// an exposed pad when its size is given.
    NoLead {
        nx: u32,
        ny: u32,
        pitch: f64,
        d: Tol,
        e: Tol,
        b: Tol,
        t: Tol,
        exposed: Option<[f64; 2]>,
        h: f64,
    },
    /// A full grid of balls, `rows` x `cols` at `pitch`, ball diameter
    /// `ball`, body `d` x `e`.
    Bga {
        rows: u32,
        cols: u32,
        pitch: f64,
        ball: f64,
        d: f64,
        e: f64,
        h: f64,
    },
}

/// Fillet goals (toe, heel, side) in mm.
fn goals(pkg: &Package, den: Density) -> (f64, f64, f64) {
    match pkg {
        Package::Chip { l, .. } if l.nom() >= 1.5 => (
            den.pick(0.55, 0.35, 0.15),
            -0.05,
            den.pick(0.05, 0.0, -0.05),
        ),
        Package::Chip { .. } => (den.pick(0.30, 0.20, 0.10), 0.0, den.pick(0.05, 0.0, 0.0)),
        Package::GullWing { pitch, .. } if *pitch > 0.625 => (
            den.pick(0.55, 0.35, 0.15),
            den.pick(0.45, 0.35, 0.25),
            den.pick(0.05, 0.03, 0.01),
        ),
        Package::GullWing { .. } => (
            den.pick(0.55, 0.35, 0.15),
            den.pick(0.45, 0.35, 0.25),
            den.pick(0.01, -0.02, -0.04),
        ),
        Package::NoLead { .. } => (den.pick(0.40, 0.30, 0.20), 0.0, -0.04),
        Package::Bga { .. } => (0.0, 0.0, 0.0),
    }
}

fn round_to(v: f64, step: f64) -> f64 {
    (v / step).round() * step
}

/// Lands for a row of leads: (centre to centre across the row C, land
/// length along the lead, land width X), mm.
fn lands(l: Tol, t: Tol, w: Tol, jt: f64, jh: f64, js: f64) -> (f64, f64, f64) {
    let s_min = l.min - 2.0 * t.max;
    let s_max = l.max - 2.0 * t.min;
    let s_rms = (l.tol().powi(2) + 2.0 * t.tol().powi(2)).sqrt();
    // Shrink S's spread to the RMS one, about its middle.
    let d = ((s_max - s_min) - s_rms).max(0.0) / 2.0;
    let (s_min, s_max) = (s_min + d, s_max - d);
    let fp = |c: f64| (c * c + F * F + P * P).sqrt();
    let z = l.min + 2.0 * jt + fp(l.tol());
    let g = s_max - 2.0 * jh - fp(s_max - s_min);
    let x = w.min + 2.0 * js + fp(w.tol());
    let z = round_to(z, 0.01);
    let g = round_to(g.max(0.0), 0.01);
    (
        round_to((z + g) / 2.0, 0.005),
        round_to((z - g) / 2.0, 0.01),
        round_to(x, 0.01),
    )
}

/// IPC-7351 name, as `RESC1608X55N` or `SOIC127P600X175-8N`.
pub fn ipc_name(pkg: &Package, den: Density) -> String {
    let c = |v: f64| (v * 100.0).round() as i64;
    let tenth = |v: f64| (v * 10.0).round() as i64;
    let d = den.letter();
    match pkg {
        Package::Chip { kind, l, w, h, .. } => format!(
            "{}{:02}{:02}X{}{d}",
            kind.prefix(),
            tenth(l.nom()),
            tenth(w.nom()),
            c(*h)
        ),
        Package::GullWing {
            pins,
            four_sides: false,
            pitch,
            span,
            h,
            ..
        } => format!(
            "{}{}P{}X{}-{pins}{d}",
            if *pitch >= 1.27 - 1e-6 { "SOIC" } else { "SOP" },
            c(*pitch),
            c(span.nom()),
            c(*h)
        ),
        Package::GullWing {
            pins,
            pitch,
            span,
            span2,
            h,
            ..
        } => format!(
            "QFP{}P{}X{}X{}-{pins}{d}",
            c(*pitch),
            c(span.nom()),
            c(span2.nom()),
            c(*h)
        ),
        Package::NoLead {
            nx,
            ny,
            pitch,
            d: bd,
            e,
            exposed,
            h,
            ..
        } => format!(
            "{}{}P{}X{}X{}-{}{d}",
            if *nx == 0 { "DFN" } else { "QFN" },
            c(*pitch),
            c(bd.nom()),
            c(e.nom()),
            c(*h),
            2 * (nx + ny) + u32::from(exposed.is_some())
        ),
        Package::Bga {
            rows,
            cols,
            pitch,
            d: bd,
            e,
            h,
            ..
        } => format!(
            "BGA{}C{}P{cols}X{rows}_{}X{}X{}{d}",
            rows * cols,
            c(*pitch),
            c(*bd),
            c(*e),
            c(*h)
        ),
    }
}

/// BGA row letters: A..Z without I, O, Q, S, X, Z, then AA, AB...
pub fn bga_row(i: u32) -> String {
    const L: &[u8] = b"ABCDEFGHJKLMNPRTUVWY";
    let n = L.len() as u32;
    if i < n {
        (L[i as usize] as char).to_string()
    } else {
        format!(
            "{}{}",
            L[((i / n) - 1) as usize % L.len()] as char,
            L[(i % n) as usize] as char
        )
    }
}

fn mm(v: f64) -> Length {
    Length::from_mm(v)
}

fn pt(x: f64, y: f64) -> Point {
    Point { x: mm(x), y: mm(y) }
}

pub(crate) fn smd(name: String, x: f64, y: f64, sx: f64, sy: f64) -> Pad {
    Pad {
        layer: LayerRef::Copper(0),
        net: None,
        component: None,
        name,
        at: pt(x, y),
        size_x: mm(sx),
        size_y: mm(sy),
        hole: Length(0),
        shape: PadShape::Rect,
        rotation_deg: 0.0,
        outline: Vec::new(),
        stack: Vec::new(),
        fab: Default::default(),
    }
}

fn line(layer: LayerRef, a: (f64, f64), b: (f64, f64), w: f64) -> Track {
    Track {
        layer,
        net: None,
        start: pt(a.0, a.1),
        end: pt(b.0, b.1),
        width: mm(w),
        component: None,
        text: false,
    }
}

fn rect_lines(layer: LayerRef, x0: f64, y0: f64, x1: f64, y1: f64, w: f64) -> Vec<Track> {
    vec![
        line(layer.clone(), (x0, y0), (x1, y0), w),
        line(layer.clone(), (x1, y0), (x1, y1), w),
        line(layer.clone(), (x1, y1), (x0, y1), w),
        line(layer, (x0, y1), (x0, y0), w),
    ]
}

/// Extent (mm) of pads.
fn pad_box(pads: &[Pad]) -> [f64; 4] {
    pads.iter()
        .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
            let (x, y) = (p.at.x.mm(), p.at.y.mm());
            let (hx, hy) = (p.size_x.mm() / 2.0, p.size_y.mm() / 2.0);
            [
                b[0].min(x - hx),
                b[1].min(y - hy),
                b[2].max(x + hx),
                b[3].max(y + hy),
            ]
        })
}

/// Does a silk segment (mm) come within the silk gap of any pad?
fn hits_pad(pads: &[Pad], a: (f64, f64), b: (f64, f64)) -> bool {
    let r = SILK / 2.0 + SILK_GAP;
    pads.iter().any(|p| {
        let (x, y) = (p.at.x.mm(), p.at.y.mm());
        let (hx, hy) = (p.size_x.mm() / 2.0 + r, p.size_y.mm() / 2.0 + r);
        // Axis-aligned segments only (all silk here is).
        let (lx, ux) = (a.0.min(b.0), a.0.max(b.0));
        let (ly, uy) = (a.1.min(b.1), a.1.max(b.1));
        ux >= x - hx && lx <= x + hx && uy >= y - hy && ly <= y + hy
    })
}

/// Silk along a body edge from `a` to `b` (axis-aligned), split round the
/// pads it would cross: the pieces left, each at least a line wide.
fn silk_edge(pads: &[Pad], a: (f64, f64), b: (f64, f64)) -> Vec<Track> {
    let n = 200;
    let mut out = Vec::new();
    let at = |k: usize| {
        let t = k as f64 / n as f64;
        (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
    };
    let mut start: Option<usize> = None;
    for k in 0..n {
        let free = !hits_pad(pads, at(k), at(k + 1));
        match (free, start) {
            (true, None) => start = Some(k),
            (false, Some(s)) => {
                out.push((s, k));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, n));
    }
    out.into_iter()
        .map(|(s, e)| (at(s), at(e)))
        .filter(|(p, q)| (p.0 - q.0).hypot(p.1 - q.1) >= SILK * 2.0)
        .map(|(p, q)| line(LayerRef::TopSilk, p, q, SILK))
        .collect()
}

/// The footprint for `pkg` at density `den`, named by IPC-7351.
pub fn make(pkg: &Package, den: Density) -> Result<Footprint, String> {
    let (jt, jh, js) = goals(pkg, den);
    let mut pads = Vec::new();
    // Body (mm): half sizes, height, colour.
    let (bx, by, h, color, bga);
    match pkg {
        Package::Chip {
            kind,
            l,
            w,
            t,
            h: hh,
        } => {
            if l.min <= 2.0 * t.max || w.min <= 0.0 {
                return Err("chip: the terminals must leave a gap (L > 2 T)".into());
            }
            let (c, len, x) = lands(*l, *t, *w, jt, jh, js);
            if c <= len {
                return Err("chip: the lands overlap; check L and T".into());
            }
            pads.push(smd("1".into(), -c / 2.0, 0.0, len, x));
            pads.push(smd("2".into(), c / 2.0, 0.0, len, x));
            (bx, by, h, bga) = (l.nom() / 2.0, w.nom() / 2.0, *hh, false);
            color = match kind {
                ChipKind::Capacitor => [190, 160, 110],
                _ => [35, 35, 35],
            };
        }
        Package::GullWing {
            pins,
            four_sides,
            pitch,
            span,
            span2,
            b,
            t,
            d,
            e,
            h: hh,
        } => {
            let sides = if *four_sides { 4 } else { 2 };
            if *pins == 0 || pins % sides != 0 || *pitch <= 0.0 {
                return Err(format!("gull-wing: pins must be a multiple of {sides}"));
            }
            let x_cap = pitch - 0.15;
            let row =
                |c: f64, len: f64, x: f64, n: u32, side: u32, first: u32, pads: &mut Vec<Pad>| {
                    // Side 0 left (top to bottom), 1 bottom (left to right),
                    // 2 right (bottom to top), 3 top (right to left).
                    for k in 0..n {
                        let off = (k as f64 - (n as f64 - 1.0) / 2.0) * pitch;
                        let name = (first + k).to_string();
                        pads.push(match side {
                            0 => smd(name, -c / 2.0, -off, len, x),
                            1 => smd(name, off, -c / 2.0, x, len),
                            2 => smd(name, c / 2.0, off, len, x),
                            _ => smd(name, -off, c / 2.0, x, len),
                        });
                    }
                };
            let (c, len, x) = lands(*span, *t, *b, jt, jh, js);
            let x = x.min(x_cap);
            if *four_sides {
                let n = pins / 4;
                let (c2, len2, x2) = lands(*span2, *t, *b, jt, jh, js);
                let x2 = x2.min(x_cap);
                row(c, len, x, n, 0, 1, &mut pads);
                row(c2, len2, x2, n, 1, n + 1, &mut pads);
                row(c, len, x, n, 2, 2 * n + 1, &mut pads);
                row(c2, len2, x2, n, 3, 3 * n + 1, &mut pads);
            } else {
                let n = pins / 2;
                row(c, len, x, n, 0, 1, &mut pads);
                row(c, len, x, n, 2, n + 1, &mut pads);
            }
            // SOIC bodies are given as d along the rows, e across.
            let (dx, dy) = if *four_sides { (*d, *e) } else { (*e, *d) };
            (bx, by, h, bga) = (dx / 2.0, dy / 2.0, *hh, false);
            color = [35, 35, 35];
        }
        Package::NoLead {
            nx,
            ny,
            pitch,
            d,
            e,
            b,
            t,
            exposed,
            h: hh,
        } => {
            if *ny == 0 || *pitch <= 0.0 {
                return Err("no-lead: needs pins on the left and right".into());
            }
            let x_cap = pitch - 0.15;
            let (cx, lx, wx) = lands(*d, *t, *b, jt, jh, js);
            let (cy, ly, wy) = lands(*e, *t, *b, jt, jh, js);
            let (wx, wy) = (wx.min(x_cap), wy.min(x_cap));
            let mut k = 1;
            let mut side = |s: u32, n: u32, pads: &mut Vec<Pad>| {
                for i in 0..n {
                    let off = (i as f64 - (n as f64 - 1.0) / 2.0) * pitch;
                    let name = k.to_string();
                    k += 1;
                    pads.push(match s {
                        0 => smd(name, -cx / 2.0, -off, lx, wx),
                        1 => smd(name, off, -cy / 2.0, wy, ly),
                        2 => smd(name, cx / 2.0, off, lx, wx),
                        _ => smd(name, -off, cy / 2.0, wy, ly),
                    });
                }
            };
            side(0, *ny, &mut pads);
            side(1, *nx, &mut pads);
            side(2, *ny, &mut pads);
            side(3, *nx, &mut pads);
            if let Some([ex, ey]) = exposed {
                pads.push(smd((2 * (nx + ny) + 1).to_string(), 0.0, 0.0, *ex, *ey));
            }
            (bx, by, h, bga) = (d.nom() / 2.0, e.nom() / 2.0, *hh, false);
            color = [35, 35, 35];
        }
        Package::Bga {
            rows,
            cols,
            pitch,
            ball,
            d,
            e,
            h: hh,
        } => {
            if *rows == 0 || *cols == 0 || *ball >= *pitch {
                return Err("BGA: rows and columns, and a ball smaller than the pitch".into());
            }
            let land = round_to(ball * den.pick(0.85, 0.80, 0.75), 0.01);
            for r in 0..*rows {
                for c in 0..*cols {
                    let x = (c as f64 - (*cols as f64 - 1.0) / 2.0) * pitch;
                    let y = ((*rows as f64 - 1.0) / 2.0 - r as f64) * pitch;
                    let mut p = smd(format!("{}{}", bga_row(r), c + 1), x, y, land, land);
                    p.shape = PadShape::Round;
                    pads.push(p);
                }
            }
            (bx, by, h, bga) = (d / 2.0, e / 2.0, *hh, true);
            color = [35, 35, 35];
        }
    }
    let made = Made {
        name: ipc_name(pkg, den),
        description: description(pkg, den),
        pads,
        body: [bx, by],
        h,
        color,
        bga,
        dot: !matches!(pkg, Package::Chip { .. }),
    };
    Ok(finish(made, den))
}

/// Pads and a body (half sizes and height, mm) to make a footprint of.
pub(crate) struct Made {
    pub name: String,
    pub description: String,
    pub pads: Vec<Pad>,
    pub body: [f64; 2],
    pub h: f64,
    pub color: [u8; 3],
    pub bga: bool,
    /// Mark pin 1 on the silkscreen.
    pub dot: bool,
}

/// Adds the outlines, courtyard, silkscreen, designator and 3D body.
pub(crate) fn finish(made: Made, den: Density) -> Footprint {
    let Made {
        name,
        description,
        pads,
        body: [bx, by],
        h,
        color,
        bga,
        dot,
    } = made;
    let mut fp = Footprint {
        name,
        description,
        height: Some(mm(h)),
        copper: 2,
        ..Default::default()
    };
    // Assembly outline: the body.
    fp.tracks
        .extend(rect_lines(LayerRef::Mechanical(13), -bx, -by, bx, by, 0.1));
    // Courtyard: pads and body, grown, on a 0.05 mm grid.
    let pb = pad_box(&pads);
    let ex = den.courtyard(bga);
    let snap = |v: f64, up: bool| {
        let s = v / 0.05;
        (if up { s.ceil() } else { s.floor() }) * 0.05
    };
    let cy = [
        snap(pb[0].min(-bx) - ex, false),
        snap(pb[1].min(-by) - ex, false),
        snap(pb[2].max(bx) + ex, true),
        snap(pb[3].max(by) + ex, true),
    ];
    fp.tracks.extend(rect_lines(
        LayerRef::Mechanical(15),
        cy[0],
        cy[1],
        cy[2],
        cy[3],
        0.05,
    ));
    // Silkscreen: the body outline just outside the body, broken round
    // the pads; pin 1 marked by a dot outside its corner.
    let o = SILK / 2.0 + 0.05;
    let (sx, sy) = (bx + o, by + o);
    for (a, b) in [
        ((-sx, sy), (sx, sy)),
        ((sx, sy), (sx, -sy)),
        ((sx, -sy), (-sx, -sy)),
        ((-sx, -sy), (-sx, sy)),
    ] {
        fp.tracks.extend(silk_edge(&pads, a, b));
    }
    if dot {
        // Beside pin 1 (or A1), outside the pads.
        let p1 = &pads[0];
        let (x, y) = (p1.at.x.mm(), p1.at.y.mm());
        let r = 0.15;
        let at = if bga {
            (-sx - 0.4, sy + 0.4)
        } else {
            (pb[0] - 0.4, y.max(y + p1.size_y.mm() / 2.0 - r))
        };
        let at = if bga { at } else { (at.0.min(x - 0.4), at.1) };
        fp.arcs.push(Arc {
            layer: LayerRef::TopSilk,
            net: None,
            center: pt(at.0, at.1),
            radius: mm(r / 2.0),
            start_deg: 0.0,
            end_deg: 360.0,
            width: mm(r),
            component: None,
        });
    }
    fp.texts.push(FpText {
        layer: LayerRef::TopSilk,
        at: pt(cy[0], cy[3] + 0.3),
        height: mm(1.0),
        width: mm(0.15),
        rotation_deg: 0.0,
        mirror: false,
        text: ".Designator".into(),
    });
    fp.pads = pads;
    let mil = |v: f64| v / 0.0254;
    fp.bodies.push(Extrusion {
        outline: vec![
            [mil(-bx), mil(-by)],
            [mil(bx), mil(-by)],
            [mil(bx), mil(by)],
            [mil(-bx), mil(by)],
        ],
        lo: Length(0),
        hi: mm(h),
        color,
    });
    fp
}

fn description(pkg: &Package, den: Density) -> String {
    let what = match pkg {
        Package::Chip { kind, l, w, .. } => {
            format!("{} chip {:.2} x {:.2} mm", kind.label(), l.nom(), w.nom())
        }
        Package::GullWing {
            pins,
            four_sides,
            pitch,
            ..
        } => format!(
            "{} {pins} pins, {pitch} mm pitch",
            if *four_sides { "QFP" } else { "SOIC/SOP" }
        ),
        Package::NoLead {
            nx,
            ny,
            pitch,
            exposed,
            ..
        } => format!(
            "{} {} pins, {pitch} mm pitch{}",
            if *nx == 0 { "DFN" } else { "QFN" },
            2 * (nx + ny),
            if exposed.is_some() {
                ", exposed pad"
            } else {
                ""
            }
        ),
        Package::Bga {
            rows, cols, pitch, ..
        } => format!("BGA {rows} x {cols}, {pitch} mm pitch"),
    };
    format!("{what}; IPC-7351B density {}", den.letter())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad<'a>(fp: &'a Footprint, n: &str) -> &'a Pad {
        fp.pads.iter().find(|p| p.name == n).unwrap()
    }

    #[test]
    fn chip_0603_resistor() {
        // A 1608 (0603) resistor: L 1.45-1.75, W 0.65-0.95, T 0.15-0.45.
        let pkg = Package::Chip {
            kind: ChipKind::Resistor,
            l: Tol::new(1.45, 1.75),
            w: Tol::new(0.65, 0.95),
            t: Tol::new(0.15, 0.45),
            h: 0.55,
        };
        let fp = make(&pkg, Density::Nominal).unwrap();
        assert_eq!(fp.name, "RESC1608X55N");
        let (a, b) = (pad(&fp, "1"), pad(&fp, "2"));
        let c = b.at.x.mm() - a.at.x.mm();
        // Commercial calculators give about 1.5-1.6 mm centres, 0.8-0.95 x
        // 0.95-1.0 lands for 1608N.
        assert!((1.4..1.75).contains(&c), "{c}");
        assert!((0.7..1.0).contains(&a.size_x.mm()), "{}", a.size_x.mm());
        assert!((0.85..1.1).contains(&a.size_y.mm()), "{}", a.size_y.mm());
        assert_eq!(fp.bodies.len(), 1);
        assert!(fp
            .tracks
            .iter()
            .any(|t| t.layer == LayerRef::Mechanical(15)));
        // Most is larger than least.
        let m = make(&pkg, Density::Most).unwrap();
        let l = make(&pkg, Density::Least).unwrap();
        assert!(pad(&m, "1").size_x.0 > pad(&l, "1").size_x.0);
    }

    #[test]
    fn soic8_and_its_numbering() {
        let pkg = Package::GullWing {
            pins: 8,
            four_sides: false,
            pitch: 1.27,
            span: Tol::new(5.8, 6.2),
            span2: Tol::new(5.8, 6.2),
            b: Tol::new(0.31, 0.51),
            t: Tol::new(0.4, 1.27),
            d: 4.9,
            e: 3.9,
            h: 1.75,
        };
        let fp = make(&pkg, Density::Nominal).unwrap();
        assert_eq!(fp.name, "SOIC127P600X175-8N");
        assert_eq!(fp.pads.len(), 8);
        // Pin 1 top left, 4 bottom left, 5 bottom right, 8 top right.
        let (p1, p4, p5, p8) = (pad(&fp, "1"), pad(&fp, "4"), pad(&fp, "5"), pad(&fp, "8"));
        assert!(p1.at.x.0 < 0 && p1.at.y.0 > 0);
        assert!(p4.at.x.0 < 0 && p4.at.y.0 < 0);
        assert!(p5.at.x.0 > 0 && p5.at.y.0 < 0);
        assert!(p8.at.x.0 > 0 && p8.at.y.0 > 0);
        let c = p8.at.x.mm() - p1.at.x.mm();
        // Calculators give 5.3-5.5 mm centres and 1.5-1.6 mm lands for
        // SOIC-8; the full JEDEC foot range (0.4-1.27) toleranced as IPC
        // says reaches further in: about 4.9 and 2.0.
        assert!((4.8..5.7).contains(&c), "{c}");
        assert!((1.3..2.1).contains(&p1.size_x.mm()), "{}", p1.size_x.mm());
        assert!(p1.size_y.mm() <= 1.27 - 0.15 + 1e-9);
        // Silk never on a pad.
        for t in fp.tracks.iter().filter(|t| t.layer == LayerRef::TopSilk) {
            assert!(!hits_pad(
                &fp.pads,
                (t.start.x.mm(), t.start.y.mm()),
                (t.end.x.mm(), t.end.y.mm())
            ));
        }
    }

    #[test]
    fn qfn_with_exposed_pad_and_bga_names() {
        let q = Package::NoLead {
            nx: 4,
            ny: 4,
            pitch: 0.5,
            d: Tol::pm(3.0, 0.05),
            e: Tol::pm(3.0, 0.05),
            b: Tol::new(0.18, 0.30),
            t: Tol::new(0.3, 0.5),
            exposed: Some([1.7, 1.7]),
            h: 0.9,
        };
        let fp = make(&q, Density::Nominal).unwrap();
        assert_eq!(fp.name, "QFN50P300X300X90-17N");
        assert_eq!(fp.pads.len(), 17);
        // Pin 1 is on the left side, at the top; 5 on the bottom, leftmost.
        let (p1, p5) = (pad(&fp, "1"), pad(&fp, "5"));
        assert!(p1.at.x.0 < 0 && p1.at.y.0 > 0);
        assert!(p5.at.y.0 < 0 && p5.at.x.0 < 0);
        // Lands reach past the body edge by about the toe goal.
        let outer = -p1.at.x.mm() + p1.size_x.mm() / 2.0;
        assert!(outer > 1.5 && outer < 2.0, "{outer}");
        let b = Package::Bga {
            rows: 10,
            cols: 10,
            pitch: 0.8,
            ball: 0.4,
            d: 9.0,
            e: 9.0,
            h: 1.2,
        };
        let fp = make(&b, Density::Nominal).unwrap();
        assert_eq!(fp.name, "BGA100C80P10X10_900X900X120N");
        assert_eq!(fp.pads.len(), 100);
        assert!(fp.pads.iter().any(|p| p.name == "K10"));
        assert!(!fp.pads.iter().any(|p| p.name.starts_with('I')));
        assert_eq!(bga_row(20), "AA");
    }
}
