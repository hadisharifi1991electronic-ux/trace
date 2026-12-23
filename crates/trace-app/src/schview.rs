//! The schematic editor: draws Altium sheets, cross-probes nets and parts
//! with the board, edits the sheets (move, turn and delete parts, wires,
//! net labels, names and values), saves them as a Trace file, and carries
//! the edits to the board.

use crate::canvas::View;
use crate::scene::Scene;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, RichText, Shape, Stroke};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use trace_core::eco::{Change, PartInfo, Plan, Sources};
use trace_core::footprint::{designator_prefix, next_designator, Footprint};
use trace_core::hier::{self, Scope};
use trace_core::sch_edit::{snap, Xf, HARNESS_LINE, WIRE_COLOR};
use trace_core::sch_line::ThickLine;
use trace_core::sch_select::SchSel;
use trace_core::schematic::{Pt, TagKind};
use trace_core::{Drawing, SavedSheet, SchFile, SchGeom, Sheet};

mod erc;
mod graphic;
mod harness_form;
mod params;
mod sheet_form;
mod spicewin;
mod tag_form;
mod template;

/// The one part, tag and wire a selection holds alone, for the side panel.
fn singles(sel: &SchSel) -> (Option<usize>, Option<usize>, Option<usize>) {
    let only = |v: &[usize], rest: usize| (v.len() == 1 && rest == 0).then(|| v[0]);
    (
        only(&sel.parts, sel.len() - sel.parts.len()),
        only(&sel.tags, sel.len() - sel.tags.len() - sel.wires.len()),
        only(&sel.wires, sel.len() - sel.wires.len() - sel.tags.len()),
    )
}

/// Sets the selection field by field, so it works while a sheet is
/// borrowed.
macro_rules! set_sel {
    ($s:ident, $sel:expr) => {{
        let x = $sel;
        ($s.sel_part, $s.sel_tag, $s.sel_wire) = singles(&x);
        $s.sel = x;
    }};
}

/// What a press at `p` takes hold of: a power port (by its symbol too),
/// else a part, a wire, a junction or a No ERC marker.
fn hit_sel(d: &Drawing, boxes: &[[f32; 4]], p: [f64; 2], tol: f64) -> SchSel {
    let near = |a: [f64; 2], r: f64| (a[0] - p[0]).hypot(a[1] - p[1]) < r;
    let tag = d.tags.iter().position(|t| {
        t.kind != TagKind::SheetEntry
            && (t.at.iter().any(|&a| near(a, tol * 2.0))
                || (t.kind == TagKind::Port
                    && t.at.len() == 2
                    && seg_dist(p, t.at[0], t.at[1]) < tol * 2.0))
    });
    let tag = tag.or_else(|| {
        let (x, y) = (p[0] as f32, p[1] as f32);
        d.shapes.iter().enumerate().find_map(|(si, s)| {
            let b = boxes.get(si)?;
            let t = s.tag?;
            let kind = d.tags.get(t as usize)?.kind;
            (kind == TagKind::Power && x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3])
                .then_some(t as usize)
        })
    });
    if let Some(t) = tag {
        return SchSel::tag(t);
    }
    if let Some(i) = part_at(d, p) {
        return SchSel::part(i);
    }
    if let Some(h) = d.harnesses.iter().position(|h| {
        p[0] >= h.min[0] - tol
            && p[0] <= h.max[0] + tol
            && p[1] >= h.min[1] - tol
            && p[1] <= h.max[1] + tol
    }) {
        return SchSel {
            harnesses: vec![h],
            ..Default::default()
        };
    }
    if let Some(e) = d
        .bus_entries
        .iter()
        .position(|e| seg_dist(p, e[0], e[1]) < tol)
    {
        return SchSel {
            bus_entries: vec![e],
            ..Default::default()
        };
    }
    if let Some(m) = d.no_erc.iter().position(|&a| near(a, tol * 2.0)) {
        return SchSel {
            no_erc: vec![m],
            ..Default::default()
        };
    }
    if let Some(w) = d
        .wires
        .iter()
        .position(|w| w.windows(2).any(|s| seg_dist(p, s[0], s[1]) < tol))
    {
        return SchSel::wire(w);
    }
    if let Some(j) = d.junctions.iter().position(|&a| near(a, tol * 2.0)) {
        return SchSel {
            junctions: vec![j],
            ..Default::default()
        };
    }
    let on_line = |w: &Vec<[f64; 2]>, t: f64| w.windows(2).any(|s| seg_dist(p, s[0], s[1]) < t);
    if let Some(b) = d
        .signal_harnesses
        .iter()
        .position(|w| on_line(w, tol * 2.0))
    {
        return SchSel {
            signal_harnesses: vec![b],
            ..Default::default()
        };
    }
    if let Some(b) = d.buses.iter().position(|w| on_line(w, tol * 1.5)) {
        return SchSel {
            buses: vec![b],
            ..Default::default()
        };
    }
    // A sheet symbol, anywhere in its box or on its name; where they
    // overlap the smallest.
    let area = |i: &usize| {
        let l = &d.links[*i];
        (l.max[0] - l.min[0]) * (l.max[1] - l.min[1])
    };
    let on_text = |k: usize| {
        let (a, b) = trace_core::sch_select::text_box(&d.texts[k]);
        p[0] >= a[0] && p[0] <= b[0] && p[1] >= a[1] && p[1] <= b[1]
    };
    let link = (0..d.links.len())
        .filter(|&i| {
            let l = &d.links[i];
            let inside = (0..2).all(|k| p[k] >= l.min[k] - tol && p[k] <= l.max[k] + tol);
            inside || d.symbol_texts(i).into_iter().flatten().any(on_text)
        })
        .min_by(|a, b| area(a).total_cmp(&area(b)));
    if let Some(l) = link {
        return SchSel {
            links: vec![l],
            ..Default::default()
        };
    }
    // Free texts (notes, titles), then drawn lines and boxes (by their
    // edges, so a click inside a sheet's frame still picks nothing).
    if let Some(t) = (0..d.texts.len()).rev().find(|&i| {
        d.is_free_text(i) && {
            let (a, b) = trace_core::sch_select::text_box(&d.texts[i]);
            p[0] >= a[0] - tol && p[0] <= b[0] + tol && p[1] >= a[1] - tol && p[1] <= b[1] + tol
        }
    }) {
        return SchSel {
            texts: vec![t],
            ..Default::default()
        };
    }
    if let Some(g) = (0..d.shapes.len()).rev().find(|&i| {
        d.is_graphic(i)
            && trace_core::sch_select::geom_segments(&d.shapes[i].geom)
                .iter()
                .any(|s| seg_dist(p, s[0], s[1]) < tol * 1.5)
    }) {
        return SchSel {
            shapes: vec![g],
            ..Default::default()
        };
    }
    SchSel::default()
}

/// Draws the lines and circles of `g` as a preview in one colour.
fn paint_ghost(painter: &egui::Painter, view: View, g: &Drawing, c: Color32) {
    let to = |p: &[f64; 2]| view.to_screen(p[0] as f32, p[1] as f32);
    let stroke = Stroke::new((10.0 * view.scale).max(1.5), c);
    for s in &g.shapes {
        match &s.geom {
            SchGeom::Line(v) => {
                painter.add(Shape::line(v.iter().map(to).collect(), stroke));
            }
            SchGeom::Poly(v) => {
                painter.add(Shape::closed_line(v.iter().map(to).collect(), stroke));
            }
            SchGeom::Arc {
                c: cc,
                r,
                start,
                end,
            } => {
                let pts: Vec<Pos2> = arc_points(*cc, *r, *start, *end).iter().map(to).collect();
                painter.add(Shape::line(pts, stroke));
            }
            SchGeom::Rect { min, max, .. } => {
                painter.rect_stroke(Rect::from_two_pos(to(min), to(max)), 0.0, stroke);
            }
        }
    }
    for t in &g.texts {
        let size = (t.size as f32 * view.scale).max(9.0);
        let fx = [0.0, 0.5, 1.0][(t.just % 3) as usize];
        let fy = [1.0, 0.5, 0.0][(t.just / 3).min(2) as usize];
        let align = egui::Align2([
            [egui::Align::Min, egui::Align::Center, egui::Align::Max][(fx * 2.0) as usize],
            [egui::Align::Min, egui::Align::Center, egui::Align::Max][(fy * 2.0) as usize],
        ]);
        painter.text(
            to(&t.at),
            align,
            &t.text,
            FontId::proportional(size * 0.92),
            c,
        );
    }
}

/// Grid the editing tools snap to, in mil.
const GRID: f64 = 50.0;

/// The standard bar's commands, done on the sheet.
#[derive(Clone, Copy, Debug)]
pub enum SchCmd {
    Undo,
    Redo,
    Save,
    Cut,
    Copy,
    Paste,
    Fit,
    Zoom(f32),
}

/// What a click on the sheet does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SchTool {
    #[default]
    Select,
    Wire,
    Label,
    /// Places power ports (GND, +3V3...).
    Power,
    /// Places No ERC markers.
    NoErc,
    /// Draws buses (thick lines carrying D[0..7] and the like).
    Bus,
    /// Places 45 degree bus entries on a bus (Space turns them).
    BusEntry,
    /// Places harness connectors.
    Harness,
    /// Draws signal harnesses between connectors, ports and sheet entries.
    SignalHarness,
    /// Places sheet symbols: two corners.
    SheetSymbol,
    /// Places free text, a note that names no net.
    Text,
    /// Draws a graphic line (click each corner, double-click or Esc ends).
    Line,
    /// Draws a graphic rectangle: two corners.
    Rect,
    /// Draws a graphic ellipse: centre, then a corner of its box.
    Ellipse,
    /// Places ports, for nets, buses and harnesses that leave the sheet.
    Port,
    /// Places directives: a net class and PCB rules (impedance, width,
    /// gap, clearance, length) for the net, carried over by Update PCB.
    Directive,
}

/// A wire, bus or signal harness being reshaped by a corner or segment.
#[derive(Clone, Copy, Debug)]
struct LineDrag {
    /// None for a wire.
    thick: Option<ThickLine>,
    line: usize,
    /// Which corner, or segment.
    k: usize,
    corner: bool,
    from: Pt,
}

/// An edit worked out while drawing, made once the drawing is done with.
enum Act {
    /// Places a sheet symbol between two corners.
    SheetSymbol(Pt, Pt),
    /// Shifts the selection (one undo step covers a whole drag).
    Move([f64; 2]),
    /// Turns or mirrors the selection.
    Xf(XfKind),
    Delete,
    CopyPart(usize),
    Copy,
    Cut,
    Paste,
    /// Copies the selection and pastes it to follow the pointer.
    Duplicate,
    SelectAll,
    Power([f64; 2]),
    NoErc([f64; 2]),
    Wire(Vec<[f64; 2]>),
    Bus(Vec<[f64; 2]>),
    SignalHarness(Vec<[f64; 2]>),
    BusEntry([f64; 2]),
    Harness([f64; 2]),
    Port([f64; 2]),
    /// Drags a drawn shape's handle: the shape, and what it becomes.
    Reshape(usize, SchGeom),
    /// Drags a wire's segment (or corner, when true) by the whole drag so
    /// far, from the sheet as it was when the drag began.
    DragWire(LineDrag, [f64; 2]),
    Label([f64; 2], String),
    Directive([f64; 2], String, Vec<(String, String)>),
    Text([f64; 2], String),
    Graphic(trace_core::schematic::SchGeom),
    Align(trace_core::sch_select::SchAlign),
    /// Takes back a symbol that was being placed.
    CancelPlace,
    Undo,
    Redo,
    Save,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum XfKind {
    Turn,
    MirrorX,
    MirrorY,
}

/// (designator, pad name) -> board net.
type PadNets = HashMap<(String, String), u32>;

/// Net highlight colour on the sheet.
const HIGHLIGHT: Color32 = Color32::from_rgb(255, 120, 0);

enum Load {
    Sheet(usize, Result<Sheet, String>),
}

/// One sheet slot: the file, and the sheet once read.
pub struct Slot {
    pub path: PathBuf,
    pub name: String,
    pub sheet: Option<Sheet>,
    pub error: Option<String>,
    /// Box of each shape, for skipping what is off screen.
    boxes: Vec<[f32; 4]>,
    /// Junction dots the sheet does not store (`Drawing::auto_junctions`),
    /// with a hash of the wiring they were found from.
    auto: (u64, Vec<Pt>),
}

impl Slot {
    /// Finds the unstored junction dots again when the wiring changed.
    fn refresh_junctions(&mut self) {
        use std::hash::{Hash, Hasher};
        let Some(s) = &self.sheet else { return };
        let d = &s.drawing;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for w in &d.wires {
            for p in w {
                p.map(f64::to_bits).hash(&mut h);
            }
            u64::MAX.hash(&mut h);
        }
        for p in d.pins.iter().map(|p| &p.at).chain(&d.junctions) {
            p.map(f64::to_bits).hash(&mut h);
        }
        let h = h.finish();
        if h != self.auto.0 {
            self.auto = (h, d.auto_junctions());
        }
    }
}

/// What the person picked on a sheet, for the app to act on.
pub enum Pick {
    BoardNet(u32),
    Part(String),
    /// Carry the schematic edits to the board, as one step.
    Eco(Vec<trace_core::edit::Edit>),
    /// Something to tell the person.
    Message(String, bool),
}

#[derive(Default)]
pub struct Schematics {
    pub slots: Vec<Slot>,
    /// Find Text (Ctrl+F).
    pub find: crate::schfind::Find,
    pub project: Option<PathBuf>,
    pub current: usize,
    view: View,
    needs_fit: bool,
    loader: Option<Receiver<Load>>,
    textures: HashMap<(usize, usize), Option<egui::TextureHandle>>,
    /// Selected sheet net (on the current sheet) and part.
    sel_net: Option<usize>,
    sel_part: Option<usize>,
    /// Board net the highlight was worked out for, and the sheet nets it covers.
    hl_for: Option<(u32, usize)>,
    highlight: Vec<HashSet<usize>>,
    /// (designator, pin) -> board net, for the open board.
    pad_nets: Option<(PathBuf, PadNets)>,
    pub hover: Option<String>,
    /// The board net picked from the sheet, so a pick made elsewhere clears
    /// the sheet selection.
    picked: Option<u32>,
    /// Area to frame on the next frame, once the view knows its size.
    focus: Option<[f32; 4]>,
    pub tool: SchTool,
    /// Each sheet as the board last matched it.
    baseline: Vec<Option<Drawing>>,
    /// Each step: the sheets it changed, as they were.
    undo: Vec<Vec<(usize, Sheet)>>,
    redo: Vec<Vec<(usize, Sheet)>>,
    /// Electrical rule check results, and annotation settings.
    erc: erc::ErcState,
    /// The Parameter Manager window.
    params: params::ParamState,
    /// The Sheet Template window.
    tpl: template::TplState,
    /// The SPICE window.
    spice: spicewin::SpiceState,
    /// Start a SPICE run on the next frame (TRACE_OPEN=spice:power).
    spice_start: bool,
    /// How the sheets' nets join (the project's net identifier scope).
    pub scope: Scope,
    /// Designators renamed on the sheets: now -> as on the board.
    renames: HashMap<String, String>,
    /// The sheets as first read, which the board file as it was matches,
    /// and every rename since.
    original: Vec<Option<Drawing>>,
    original_renames: HashMap<String, String>,
    /// Edited since saved.
    pub dirty: bool,
    /// The Trace schematic file the sheets were read from or saved to.
    pub saved_to: Option<PathBuf>,
    /// Made new and never saved: saving asks for a file.
    unnamed: bool,
    sel_wire: Option<usize>,
    sel_tag: Option<usize>,
    /// Everything selected on the current sheet.
    sel: SchSel,
    /// The selection is being dragged: the grid point it was last moved to.
    drag: Option<[f64; 2]>,
    /// Where a selection box was started, in sheet mil.
    boxing: Option<[f64; 2]>,
    /// What Ctrl+C took, as a sheet of its own.
    clip: Option<Sheet>,
    /// The power port the Power tool places: net, Altium style, quarter
    /// turns from pointing right.
    power_net: String,
    power_style: i64,
    power_orient: i64,
    /// Points of the wire being drawn.
    wire_pts: Vec<[f64; 2]>,
    /// Where a net label goes, while its name is typed.
    label_at: Option<[f64; 2]>,
    /// Where free text goes, while its words are asked.
    text_at: Option<[f64; 2]>,
    /// What the Active Bar asked for, done with the sheet's own actions.
    bar_act: Option<Act>,
    label_text: String,
    /// Where a directive goes, while its fields are filled in.
    directive_at: Option<[f64; 2]>,
    /// A directive's class, then each of `directive::PARAMS`.
    directive_fields: Vec<String>,
    /// Name and value fields for the selected part: (sheet, part).
    edit_for: Option<(usize, usize)>,
    edit_name: String,
    edit_value: String,
    edit_desc: String,
    /// Datasheet searches for selected parts.
    datasheet: crate::datasheet::Lookup,
    edit_tag: String,
    /// The tags the form is for, and the name they had.
    tags_for: (usize, Vec<usize>),
    tags_were: String,
    /// The window of the selected label's or port's properties is open.
    tag_open: bool,
    /// Changes waiting to go to the board.
    eco: Option<Plan>,
    /// Parts taken off the sheets stay on the board.
    keep_removed: bool,
    /// The Update PCB plan is to be worked out again.
    eco_stale: bool,
    pub note: Option<String>,
    /// Symbol libraries, for placing new parts.
    pub libs: crate::symlib::Libraries,
    /// The symbol library editor.
    pub symedit: crate::symedit::SymEditor,
    /// The dragged part follows the pointer until a click drops it (a
    /// symbol just taken from a library).
    floating: bool,
    /// Dragging moves without wires following (Altium's Move) instead of
    /// with them (Drag). Ctrl at the start of a drag does the other one.
    pub move_breaks: bool,
    /// Whether the drag going on drags (wires follow).
    drag_keeps: bool,
    /// A wire segment (or corner) being dragged: wire, segment or point,
    /// corner, where the drag began.
    wire_drag: Option<LineDrag>,
    /// A handle of a drawn line or box being dragged: the shape, the
    /// handle, and the shape as the drag found it.
    handle_drag: Option<(usize, usize, SchGeom)>,
    /// The properties form of drawn lines, boxes and texts.
    graphic: graphic::Form,
    symbol: sheet_form::SymbolForm,
    harness: harness_form::HarnessForm,
    /// The sheet as a drag of the selection found it, and how far it has
    /// gone since.
    move_from: Option<(Box<Sheet>, Pt)>,
    /// Bus entry tool: quarter turns of the entry, from up and right.
    entry_turn: u8,
    /// Harness connector tool: its type and entries.
    harness_kind: String,
    harness_entries: String,
    harness_left: bool,
    /// Port tool: its name.
    port_name: String,
    /// Bus breakout: the members' bus name, and which side.
    breakout_name: String,
    breakout_flip: bool,
}

/// The drawing to keep as the board's match: no pictures.
fn synced(d: &Drawing) -> Drawing {
    let mut d = d.clone();
    d.images.clear();
    d
}

/// The smallest part box holding `p`.
fn part_at(d: &Drawing, p: [f64; 2]) -> Option<usize> {
    d.parts
        .iter()
        .enumerate()
        .filter(|(_, q)| {
            p[0] >= q.min[0] && p[0] <= q.max[0] && p[1] >= q.min[1] && p[1] <= q.max[1]
        })
        .min_by(|a, b| {
            let area = |q: &trace_core::SchPart| (q.max[0] - q.min[0]) * (q.max[1] - q.min[1]);
            area(a.1).total_cmp(&area(b.1))
        })
        .map(|(i, _)| i)
}

/// The point on the wire nearest `p`, if one runs within `catch`: on the
/// grid along the wire where that stays on it.
fn on_wire_near(d: &Drawing, p: [f64; 2], catch: f64) -> Option<[f64; 2]> {
    on_line_near(&d.wires, p, catch)
}

/// The nearest point on one of `lines` within `catch` of `p`, on the
/// grid along level and upright runs.
fn on_line_near(lines: &[Vec<[f64; 2]>], p: [f64; 2], catch: f64) -> Option<[f64; 2]> {
    let mut best: Option<([f64; 2], f64)> = None;
    for w in lines {
        for s in w.windows(2) {
            let dist = seg_dist(p, s[0], s[1]);
            if dist < catch && best.is_none_or(|b| dist < b.1) {
                let (a, b) = (s[0], s[1]);
                let q = if (a[0] - b[0]).abs() < 1e-6 {
                    let y = snap(p, GRID)[1];
                    let y = if y >= a[1].min(b[1]) && y <= a[1].max(b[1]) {
                        y
                    } else {
                        p[1]
                    };
                    [a[0], y]
                } else if (a[1] - b[1]).abs() < 1e-6 {
                    let x = snap(p, GRID)[0];
                    let x = if x >= a[0].min(b[0]) && x <= a[0].max(b[0]) {
                        x
                    } else {
                        p[0]
                    };
                    [x, a[1]]
                } else {
                    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy))
                        .clamp(0.0, 1.0);
                    [a[0] + t * dx, a[1] + t * dy]
                };
                best = Some((q, dist));
            }
        }
    }
    best.map(|b| b.0)
}

/// The sheet's 100 mil grid, faint, fading in as it opens up, with every
/// tenth line a little stronger.
fn paint_grid(painter: &egui::Painter, view: View, paper: Rect, size: [f64; 2], paper_c: Color32) {
    const STEP: f32 = 100.0;
    let gap = STEP * view.scale;
    if gap < 6.0 {
        return;
    }
    // Lines a shade darker than the paper; bluish on light paper.
    let fade = ((gap - 6.0) / 14.0).clamp(0.0, 1.0);
    let ink = if paper_c.r() as u32 + paper_c.g() as u32 + paper_c.b() as u32 > 380 {
        Color32::from_rgb(90, 110, 150)
    } else {
        Color32::from_rgb(200, 200, 210)
    };
    let minor = Stroke::new(1.0_f32, ink.gamma_multiply(0.10 * fade));
    let major = Stroke::new(1.0_f32, ink.gamma_multiply(0.22));
    let clip = paper.intersect(painter.clip_rect());
    if clip.width() <= 0.0 || clip.height() <= 0.0 {
        return;
    }
    let a = view.to_board(clip.min);
    let b = view.to_board(clip.max);
    let (x0, x1) = (a[0].min(b[0]).max(0.0), a[0].max(b[0]).min(size[0] as f32));
    let (y0, y1) = (a[1].min(b[1]).max(0.0), a[1].max(b[1]).min(size[1] as f32));
    let mut i = (x0 / STEP).ceil() as i64;
    while (i as f32) * STEP <= x1 {
        let x = view.to_screen(i as f32 * STEP, 0.0).x.round() + 0.5;
        let s = if i % 10 == 0 { major } else { minor };
        painter.line_segment([Pos2::new(x, clip.min.y), Pos2::new(x, clip.max.y)], s);
        i += 1;
    }
    let mut j = (y0 / STEP).ceil() as i64;
    while (j as f32) * STEP <= y1 {
        let y = view.to_screen(0.0, j as f32 * STEP).y.round() + 0.5;
        let s = if j % 10 == 0 { major } else { minor };
        painter.line_segment([Pos2::new(clip.min.x, y), Pos2::new(clip.max.x, y)], s);
        j += 1;
    }
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn key(d: &str, p: &str) -> (String, String) {
    (d.to_ascii_uppercase(), p.to_ascii_uppercase())
}

/// The documents an Altium project lists, in order.
fn project_docs(prj: &Path) -> Vec<PathBuf> {
    let dir = prj.parent().unwrap_or(Path::new("."));
    std::fs::read(prj)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().strip_prefix("DocumentPath="))
        .map(|p| dir.join(p.replace('\\', std::path::MAIN_SEPARATOR_STR)))
        .collect()
}

/// Keeps a file about to be replaced as `name.bak`, the first time only.
fn backup(p: &Path) -> Result<(), String> {
    if !p.exists() {
        return Ok(());
    }
    let mut bak = p.as_os_str().to_owned();
    bak.push(".bak");
    let bak = PathBuf::from(bak);
    if !bak.exists() {
        std::fs::copy(p, &bak).map_err(|e| format!("{}: {e}", bak.display()))?;
    }
    Ok(())
}

/// A project's text with its sheets pointing at the files written (by
/// name, next to it) and its other documents at where they are.
fn retarget_project(text: &str, from_dir: &Path, sheets: &[(PathBuf, String)]) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let Some(p) = line.trim_start().strip_prefix("DocumentPath=") else {
            out.push_str(line);
            out.push_str("\r\n");
            continue;
        };
        let full = from_dir.join(p.replace('\\', std::path::MAIN_SEPARATOR_STR));
        let same = |a: &Path| {
            a.file_name().map(|f| f.to_ascii_lowercase())
                == full.file_name().map(|f| f.to_ascii_lowercase())
        };
        let new = match sheets.iter().find(|(src, _)| same(src)) {
            Some((_, name)) => name.clone(),
            None => full.display().to_string(),
        };
        out.push_str(&format!("DocumentPath={new}\r\n"));
    }
    out
}

fn ext(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// The project that lists this board, looked for next to it and one folder up.
pub fn find_project(board: &Path) -> Option<PathBuf> {
    let name = board.file_name()?.to_string_lossy().to_ascii_lowercase();
    let dir = board.parent()?;
    for d in [Some(dir), dir.parent()].into_iter().flatten() {
        let Ok(entries) = std::fs::read_dir(d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if ext(&p) == "prjpcb"
                && project_docs(&p).iter().any(|doc| {
                    doc.file_name()
                        .is_some_and(|f| f.to_string_lossy().to_ascii_lowercase() == name)
                })
            {
                return Some(p);
            }
        }
    }
    None
}

/// The boards a project lists.
pub fn project_boards(prj: &Path) -> Vec<PathBuf> {
    project_docs(prj)
        .into_iter()
        .filter(|p| ext(p) == "pcbdoc")
        .collect()
}

fn shape_box(g: &SchGeom, w: f64) -> [f32; 4] {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut add = |p: [f64; 2]| {
        b = [
            b[0].min(p[0]),
            b[1].min(p[1]),
            b[2].max(p[0]),
            b[3].max(p[1]),
        ];
    };
    match g {
        SchGeom::Line(v) | SchGeom::Poly(v) => v.iter().for_each(|&p| add(p)),
        SchGeom::Rect { min, max, .. } => {
            add(*min);
            add(*max);
        }
        SchGeom::Arc { c, r, .. } => {
            add([c[0] - r[0], c[1] - r[1]]);
            add([c[0] + r[0], c[1] + r[1]]);
        }
    }
    let h = w / 2.0;
    [
        (b[0] - h) as f32,
        (b[1] - h) as f32,
        (b[2] + h) as f32,
        (b[3] + h) as f32,
    ]
}

fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

fn seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
    };
    ((a[0] + t * dx - p[0]).powi(2) + (a[1] + t * dy - p[1]).powi(2)).sqrt()
}

/// Ear-clipping for small polygons (port shapes, arrows, glyphs).
pub(crate) fn triangulate(pts: &[Pos2]) -> Vec<[usize; 3]> {
    let n = pts.len();
    if n < 3 {
        return Vec::new();
    }
    let area: f32 = (0..n)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            a.x * b.y - b.x * a.y
        })
        .sum();
    let ccw = area > 0.0;
    let mut idx: Vec<usize> = (0..n).collect();
    let mut out = Vec::new();
    let cross = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    let mut guard = 0;
    while idx.len() > 3 && guard < n * n {
        guard += 1;
        let m = idx.len();
        let mut cut = None;
        for i in 0..m {
            let (ia, ib, ic) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (a, b, c) = (pts[ia], pts[ib], pts[ic]);
            let cr = cross(a, b, c);
            if (cr > 0.0) != ccw || cr == 0.0 {
                continue;
            }
            let inside = idx.iter().any(|&j| {
                if j == ia || j == ib || j == ic {
                    return false;
                }
                let p = pts[j];
                let (d1, d2, d3) = (cross(a, b, p), cross(b, c, p), cross(c, a, p));
                if ccw {
                    d1 > 0.0 && d2 > 0.0 && d3 > 0.0
                } else {
                    d1 < 0.0 && d2 < 0.0 && d3 < 0.0
                }
            });
            if !inside {
                cut = Some(i);
                out.push([ia, ib, ic]);
                break;
            }
        }
        match cut {
            Some(i) => {
                idx.remove(i);
            }
            None => break,
        }
    }
    if idx.len() == 3 {
        out.push([idx[0], idx[1], idx[2]]);
    }
    out
}

fn arc_points(c: [f64; 2], r: [f64; 2], start: f64, end: f64) -> Vec<[f64; 2]> {
    let steps = (((end - start).abs() / 360.0) * 48.0).ceil().max(6.0) as usize;
    (0..=steps)
        .map(|i| {
            let a = (start + (end - start) * i as f64 / steps as f64).to_radians();
            [c[0] + r[0] * a.cos(), c[1] + r[1] * a.sin()]
        })
        .collect()
}

impl Schematics {
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn loading(&self) -> Option<(usize, usize)> {
        self.loader.as_ref()?;
        let done = self
            .slots
            .iter()
            .filter(|s| s.sheet.is_some() || s.error.is_some())
            .count();
        Some((done, self.slots.len()))
    }

    /// Opens sheets in the background, keeping their order.
    pub fn open(&mut self, files: Vec<PathBuf>, project: Option<PathBuf>, ctx: &egui::Context) {
        let libs = std::mem::take(&mut self.libs);
        *self = Schematics {
            project,
            needs_fit: true,
            libs,
            ..Default::default()
        };
        self.slots = files
            .iter()
            .map(|p| Slot {
                path: p.clone(),
                name: p
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                sheet: None,
                error: None,
                boxes: Vec::new(),
                auto: Default::default(),
            })
            .collect();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for (i, f) in files.into_iter().enumerate() {
                let r = trace_altium::read_schdoc(&f).map_err(|e| e.to_string());
                if tx.send(Load::Sheet(i, r)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        self.loader = Some(rx);
    }

    /// Opens a `.SchDoc`, a Trace schematic, or every sheet of a `.PrjPcb`
    /// (from its Trace schematic, when it has been saved as one).
    pub fn open_path(&mut self, path: &Path, ctx: &egui::Context) {
        if ext(path) == "tracesch" {
            if let Err(e) = self.open_saved(path, None) {
                self.note = Some(format!("Could not read {}: {e}", path.display()));
            }
            return;
        }
        if ext(path) == "prjpcb" {
            let saved = path.with_extension("tracesch");
            if saved.exists() && self.open_saved(&saved, Some(path.to_path_buf())).is_ok() {
                return;
            }
            let sheets = project_docs(path)
                .into_iter()
                .filter(|p| ext(p) == "schdoc" && p.exists())
                .collect();
            self.open(sheets, Some(path.to_path_buf()), ctx);
            self.scope = trace_altium::project_scope(path);
            self.project_libs();
        } else {
            self.open(vec![path.to_path_buf()], None, ctx);
        }
    }

    /// Shows the box `[x0, y0, x1, y1]` (mil, or fractions of the sheet
    /// when all are 0..1) once the sheet is drawn
    /// (`TRACE_OPEN=schat:x0,y0,x1,y1`, for screenshots).
    pub fn focus_on(&mut self, b: [f32; 4]) {
        self.needs_fit = false;
        self.focus = Some(b);
    }

    pub fn with_libs(libs: crate::symlib::Libraries) -> Self {
        Schematics {
            libs,
            ..Default::default()
        }
    }

    /// Opens the symbol libraries the project lists.
    fn project_libs(&mut self) {
        if let Some(prj) = &self.project {
            let libs: Vec<PathBuf> = project_docs(prj)
                .into_iter()
                .filter(|p| ext(p) == "schlib" || ext(p) == "intlib")
                .collect();
            self.libs.load_quietly(&libs);
        }
    }

    /// The designator for a new unit of library symbol `lib`: for a later
    /// unit of a multi-part component (U1B), the first placed component of
    /// the same kind that lacks that unit; otherwise the next free one.
    fn unit_designator(&self, lib: &trace_core::LibSymbol, scene: Option<&Scene>) -> String {
        if lib.parts > 1 {
            let letter = trace_core::schematic::part_suffix(lib.part);
            let mut units: std::collections::BTreeMap<String, HashSet<String>> = Default::default();
            for sheet in self.slots.iter().filter_map(|s| s.sheet.as_ref()) {
                let d = &sheet.drawing;
                for (i, q) in d.parts.iter().enumerate() {
                    let same = sheet
                        .symbols
                        .get(q.symbol)
                        .is_some_and(|s| s.library_ref == lib.name);
                    if !same {
                        continue;
                    }
                    let set = units.entry(q.designator.clone()).or_default();
                    for t in d.texts.iter().filter(|t| t.part == Some(i as u32)) {
                        if let Some(l) = t.text.strip_prefix(q.designator.as_str()) {
                            if !l.is_empty() && l.chars().all(|c| c.is_ascii_uppercase()) {
                                set.insert(l.to_string());
                            }
                        }
                    }
                }
            }
            if let Some((d, _)) = units.iter().find(|(_, set)| !set.contains(&letter)) {
                return d.clone();
            }
        }
        self.free_designator(&lib.symbol.designator, scene)
    }

    /// Takes symbol `at` of the libraries onto the current sheet, at the
    /// middle of the view, following the pointer until a click drops it.
    fn start_place(&mut self, at: (usize, usize), scene: Option<&Scene>) {
        let Some(lib) = self.libs.symbol(at).cloned() else {
            return;
        };
        self.place_lib(lib, scene);
    }

    /// What the symbol editor asked for.
    pub fn symbol_act(&mut self, act: crate::symedit::SymAct, scene: Option<&Scene>) {
        use crate::symedit::SymAct;
        match act {
            SymAct::Saved(p) => {
                if let Err(e) = self.libs.load(&p) {
                    self.symedit.note = Some(format!("Saved, but could not read it back: {e}"));
                }
            }
            SymAct::Place(lib) => {
                self.place_lib(*lib, scene);
                if let Some(n) = &self.note {
                    self.symedit.note = Some(n.clone());
                }
            }
            SymAct::Update(parts) => {
                let mut step = Vec::new();
                let mut done: Vec<String> = Vec::new();
                let mut moved = 0;
                let mut lost: Vec<String> = Vec::new();
                for i in 0..self.slots.len() {
                    let Some(sheet) = self.slots[i].sheet.as_mut() else {
                        continue;
                    };
                    let before = sheet.clone();
                    let rep = sheet.update_from_library(&parts);
                    if rep.updated.is_empty() {
                        continue;
                    }
                    step.push((i, before));
                    done.extend(rep.updated);
                    moved += rep.wires_moved;
                    lost.extend(rep.lost_pins);
                }
                let name = parts.first().map(|p| p.name.clone()).unwrap_or_default();
                let text = if step.is_empty() {
                    format!("No placed {name} on the open sheets.")
                } else {
                    let changed: Vec<usize> = step.iter().map(|s| s.0).collect();
                    self.undo.push(step);
                    self.redo.clear();
                    for i in changed {
                        self.after_edit(i);
                    }
                    let mut t = format!(
                        "Redrew {} placed part(s) of {name} ({}); wires followed {moved} moved pin(s).",
                        done.len(),
                        done.iter().take(8).cloned().collect::<Vec<_>>().join(", ")
                    );
                    if !lost.is_empty() {
                        t += &format!(
                            " Pins gone from the symbol (their wires are loose): {}.",
                            lost.iter().take(8).cloned().collect::<Vec<_>>().join(", ")
                        );
                    }
                    t
                };
                self.note = Some(text.clone());
                self.symedit.note = Some(text);
            }
        }
    }

    /// Takes a library symbol onto the current sheet, at the middle of the
    /// view, following the pointer until a click drops it.
    fn place_lib(&mut self, lib: trace_core::LibSymbol, scene: Option<&Scene>) {
        if self
            .slots
            .get(self.current)
            .and_then(|s| s.sheet.as_ref())
            .is_none()
        {
            self.note = Some("Open a sheet first.".into());
            return;
        }
        let c = self.view.to_board(self.view.rect.center());
        let spot = snap([c[0] as f64, c[1] as f64], GRID);
        let name = self.unit_designator(&lib, scene);
        let mut made = None;
        let n2 = name.clone();
        self.edit(|s| made = s.place_symbol(&lib, spot, &n2));
        if let Some(n) = made {
            self.tool = SchTool::Select;
            self.pick_sel(SchSel::part(n));
            self.drag = Some(spot);
            self.floating = true;
            self.note = Some(format!(
                "Placing {name} ({}): click to drop it, Space turns it, Esc cancels.",
                lib.title()
            ));
        }
    }

    fn poll(&mut self) {
        let Some(rx) = &self.loader else { return };
        let mut done = false;
        loop {
            match rx.try_recv() {
                Ok(Load::Sheet(i, r)) => {
                    let s = &mut self.slots[i];
                    match r {
                        Ok(sheet) => {
                            s.boxes = sheet
                                .drawing
                                .shapes
                                .iter()
                                .map(|sh| shape_box(&sh.geom, sh.width))
                                .collect();
                            if self.baseline.len() < i + 1 {
                                self.baseline.resize(i + 1, None);
                            }
                            self.baseline[i] = Some(synced(&sheet.drawing));
                            if self.original.len() < i + 1 {
                                self.original.resize(i + 1, None);
                            }
                            self.original[i] = Some(synced(&sheet.drawing));
                            s.sheet = Some(sheet);
                        }
                        Err(e) => s.error = Some(e),
                    }
                    self.hl_for = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
            }
        }
        if done {
            self.loader = None;
        }
    }

    /// Reads sheets saved by Trace.
    pub fn open_saved(&mut self, path: &Path, project: Option<PathBuf>) -> Result<(), String> {
        let f = SchFile::load(path).map_err(|e| e.to_string())?;
        self.take_file(f, path, project);
        Ok(())
    }

    /// Shows a schematic just made; it has no file until it is saved, and
    /// then asks for one (`path` is the name it offers).
    pub fn take_new(&mut self, f: SchFile, path: &Path) {
        self.take_file(f, path, None);
        self.unnamed = true;
        self.dirty = true;
        // Nothing of it is on a board yet.
        self.baseline.iter_mut().for_each(|b| *b = None);
        self.original.iter_mut().for_each(|b| *b = None);
    }

    /// One more blank sheet, shown at once.
    pub fn add_sheet(&mut self, name: &str, paper: &str, title: &str) -> Result<(), String> {
        if name.contains(['/', '\\', '|', ' ', ':']) {
            return Err("A sheet's name has no spaces, slashes or colons.".into());
        }
        self.run_script(&format!("newsheet {name}.SchDoc {paper} | {title}"))?;
        self.select_sheet(self.slots.len() - 1);
        Ok(())
    }

    /// "Sheet2": the next such name no sheet has.
    pub fn free_name(&self) -> String {
        (1..)
            .map(|n| format!("Sheet{n}"))
            .find(|n| !self.slots.iter().any(|s| s.name.eq_ignore_ascii_case(n)))
            .unwrap_or_default()
    }

    /// Lists the changes that bring the board up to date with the sheets.
    pub fn update_board(&mut self, scene: &Scene, library: &[Footprint]) {
        let plan = self.plan(scene, library);
        if plan.changes.is_empty() {
            self.note = Some("The board already matches the sheets.".into());
        } else {
            self.eco = Some(plan);
        }
    }

    fn take_file(&mut self, f: SchFile, path: &Path, project: Option<PathBuf>) {
        let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let libs = std::mem::take(&mut self.libs);
        *self = Schematics {
            libs,
            project: project.or_else(|| {
                f.project
                    .as_ref()
                    .map(|p| dir.join(p))
                    .filter(|p| p.exists())
            }),
            needs_fit: true,
            saved_to: Some(path.to_path_buf()),
            ..Default::default()
        };
        for mut s in f.sheets {
            // Harness bundles are worked out, not saved.
            s.sheet.drawing.connect();
            let file = dir.join(&s.file);
            self.slots.push(Slot {
                name: file
                    .file_stem()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path: file,
                boxes: s
                    .sheet
                    .drawing
                    .shapes
                    .iter()
                    .map(|sh| shape_box(&sh.geom, sh.width))
                    .collect(),
                error: None,
                sheet: None,
                auto: Default::default(),
            });
            let base = s.synced.unwrap_or_else(|| synced(&s.sheet.drawing));
            self.original
                .push(Some(s.original.unwrap_or_else(|| base.clone())));
            self.baseline.push(Some(base));
            self.slots.last_mut().unwrap().sheet = Some(s.sheet);
        }
        self.renames = f.renames.into_iter().collect();
        self.original_renames = f.original_renames.into_iter().collect();
        self.scope = f.scope;
        self.project_libs();
    }

    /// Where the sheets save to: the file they came from, else next to the
    /// project or first sheet.
    pub fn save_path(&self) -> Option<PathBuf> {
        self.saved_to
            .clone()
            .or_else(|| self.project.as_ref().map(|p| p.with_extension("tracesch")))
            .or_else(|| {
                self.slots
                    .first()
                    .map(|s| s.path.with_extension("tracesch"))
            })
    }

    /// Saves every sheet as one Trace schematic file.
    pub fn save(&mut self) -> Result<PathBuf, String> {
        if self.loader.is_some() {
            return Err("Wait until every sheet has been read.".into());
        }
        let mut path = self.save_path().ok_or("Nothing to save.")?;
        if self.unnamed {
            let mut ask = rfd::FileDialog::new()
                .add_filter("Trace schematic", &["tracesch"])
                .set_file_name(name_of(&path));
            if let Some(d) = path.parent().filter(|d| d.is_dir()) {
                ask = ask.set_directory(d);
            }
            path = ask.save_file().ok_or("Not saved: no file chosen.")?;
            path.set_extension("tracesch");
            let dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
            for s in &mut self.slots {
                s.path = dir.join(name_of(&s.path));
            }
        }
        let file = self.as_file();
        file.save(&path).map_err(|e| e.to_string())?;
        self.saved_to = Some(path.clone());
        self.unnamed = false;
        self.dirty = false;
        Ok(path)
    }

    /// Runs a sheet script (the `trace schedit` commands) on the open
    /// sheets; one undo step takes back every sheet it changed. Returns
    /// its report, a line per change.
    pub fn run_script(&mut self, script: &str) -> Result<Vec<String>, String> {
        if self.loader.is_some() {
            return Err("Wait until every sheet has been read.".into());
        }
        if self.slots.iter().all(|s| s.sheet.is_none()) {
            return Err("Open a schematic first.".into());
        }
        let mut file = self.as_file();
        let log = trace_core::sch_script::run(&mut file, script)?;
        let dir = self
            .slots
            .first()
            .and_then(|s| s.path.parent())
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut step = Vec::new();
        for s in file.sheets {
            let at = self.slots.iter().position(|sl| {
                sl.path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy() == s.file)
            });
            match at {
                Some(i) => {
                    let old = self.slots[i].sheet.clone();
                    let same = |a: &Sheet| {
                        serde_json::to_string(a).ok() == serde_json::to_string(&s.sheet).ok()
                    };
                    if !old.as_ref().is_some_and(same) {
                        if let Some(o) = old {
                            step.push((i, o));
                        }
                        let mut sheet = s.sheet;
                        sheet.drawing.connect();
                        self.slots[i].boxes = sheet
                            .drawing
                            .shapes
                            .iter()
                            .map(|sh| shape_box(&sh.geom, sh.width))
                            .collect();
                        self.slots[i].sheet = Some(sheet);
                    }
                }
                None => {
                    // A new sheet (newsheet): added, not undone.
                    let path = dir.join(&s.file);
                    let mut sheet = s.sheet;
                    sheet.drawing.connect();
                    self.slots.push(Slot {
                        name: path
                            .file_stem()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                        path,
                        boxes: sheet
                            .drawing
                            .shapes
                            .iter()
                            .map(|sh| shape_box(&sh.geom, sh.width))
                            .collect(),
                        error: None,
                        sheet: Some(sheet),
                        auto: Default::default(),
                    });
                    self.original.push(None);
                    self.baseline.push(None);
                }
            }
        }
        if !step.is_empty() {
            self.undo.push(step);
            self.redo.clear();
        }
        self.dirty = true;
        Ok(log)
    }

    /// Every sheet as one Trace schematic file, as saved.
    /// All sheets as a file, once every one has been read.
    pub fn whole_file(&self) -> Option<SchFile> {
        self.loader.is_none().then(|| self.as_file())
    }

    /// Opened from a kept copy: unsaved edits of `file`, whose sheets came
    /// from `sheets`.
    pub fn kept(&mut self, file: Option<PathBuf>, sheets: Vec<PathBuf>) {
        for (s, p) in self.slots.iter_mut().zip(sheets) {
            s.path = p;
        }
        // One that was never saved still asks for a file.
        self.unnamed = self.project.is_none()
            && file.as_ref().is_some_and(|f| !f.exists())
            && self.slots.iter().all(|s| !s.path.exists());
        self.saved_to = file;
        self.dirty = true;
    }

    fn as_file(&self) -> SchFile {
        SchFile {
            version: env!("CARGO_PKG_VERSION").to_string(),
            project: self
                .project
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|f| f.to_string_lossy().into_owned()),
            sheets: self
                .slots
                .iter()
                .enumerate()
                .filter_map(|(i, s)| {
                    Some(SavedSheet {
                        file: s.path.file_name()?.to_string_lossy().into_owned(),
                        sheet: s.sheet.clone()?,
                        synced: self.baseline.get(i).cloned().flatten(),
                        original: self.original.get(i).cloned().flatten(),
                    })
                })
                .collect(),
            renames: self
                .renames
                .iter()
                .map(|(a, b)| (a.clone(), b.clone()))
                .collect(),
            original_renames: self
                .original_renames
                .iter()
                .map(|(a, b)| (a.clone(), b.clone()))
                .collect(),
            scope: self.scope,
        }
    }

    /// Writes every sheet into `dir` as an Altium `.SchDoc`, keeping what
    /// each sheet's own `.SchDoc` holds that Trace does not draw. A file
    /// already there is kept as `.bak` first. With a project, a copy of it
    /// that lists the written sheets goes there too. Returns how many
    /// sheets were written.
    pub fn save_altium(&mut self, dir: &Path) -> Result<usize, String> {
        if self.loader.is_some() {
            return Err("Wait until every sheet has been read.".into());
        }
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut written = Vec::new();
        for slot in &self.slots {
            let Some(sheet) = &slot.sheet else { continue };
            let name = format!("{}.SchDoc", slot.name);
            let original =
                (ext(&slot.path) == "schdoc" && slot.path.is_file()).then_some(slot.path.as_path());
            let bytes =
                trace_altium::write_schdoc(sheet, original).map_err(|e| format!("{name}: {e}"))?;
            let to = dir.join(&name);
            backup(&to)?;
            std::fs::write(&to, bytes).map_err(|e| format!("{}: {e}", to.display()))?;
            written.push((slot.path.clone(), name));
        }
        if let Some(prj) = &self.project {
            let from_dir = prj.parent().unwrap_or(Path::new("."));
            if from_dir.canonicalize().ok() != dir.canonicalize().ok() {
                let text = std::fs::read(prj)
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .map_err(|e| e.to_string())?;
                let to = dir.join(prj.file_name().unwrap_or_default());
                backup(&to)?;
                std::fs::write(&to, retarget_project(&text, from_dir, &written))
                    .map_err(|e| format!("{}: {e}", to.display()))?;
            }
        }
        Ok(written.len())
    }

    /// The folder of the project, or of the first sheet.
    fn project_dir(&self) -> PathBuf {
        self.project
            .as_ref()
            .or(self.slots.first().map(|s| &s.path))
            .and_then(|p| p.parent())
            .unwrap_or(Path::new("."))
            .to_path_buf()
    }

    /// What carrying the sheet edits to `board` would change. A board read
    /// fresh from its file is compared with the sheets as first read; one
    /// already updated (or saved by Trace after an update) with the sheets
    /// as it last took them.
    fn plan(&self, scene: &Scene, library: &[Footprint]) -> Plan {
        let fresh = !scene.from_sheets && ext(&scene.path) != "tracepcb";
        let (base, renames) = if fresh {
            (&self.original, &self.original_renames)
        } else {
            (&self.baseline, &self.renames)
        };
        // On a board with nothing on it yet, all of the sheets are new.
        let blank = scene.board.components.is_empty() && scene.board.nets.is_empty();
        let base = if blank { &Vec::new() } else { base };
        let before: Vec<&Drawing> = base.iter().flatten().collect();
        let after: Vec<&Drawing> = self
            .slots
            .iter()
            .filter_map(|s| s.sheet.as_ref().map(|s| &s.drawing))
            .collect();
        let before_names: Vec<&str> = base
            .iter()
            .zip(&self.slots)
            .filter(|(b, _)| b.is_some())
            .map(|(_, s)| s.name.as_str())
            .collect();
        let after_names: Vec<&str> = self
            .slots
            .iter()
            .filter(|s| s.sheet.is_some())
            .map(|s| s.name.as_str())
            .collect();
        // Renames still standing: the new name is on a sheet, the old one
        // no longer is.
        let on_sheets: HashSet<String> = after
            .iter()
            .flat_map(|d| d.parts.iter().map(|p| p.designator.to_ascii_uppercase()))
            .collect();
        let renames: HashMap<String, String> = renames
            .iter()
            .filter(|(now, was)| on_sheets.contains(*now) && !on_sheets.contains(*was))
            .map(|(a, b)| (a.clone(), b.clone()))
            .collect();
        // What the sheets say about each part, for parts new on them.
        let mut parts: HashMap<String, PartInfo> = HashMap::new();
        for slot in &self.slots {
            let Some(sheet) = &slot.sheet else { continue };
            for p in &sheet.drawing.parts {
                let Some(sym) = sheet.symbols.get(p.symbol) else {
                    continue;
                };
                parts
                    .entry(p.designator.to_ascii_uppercase())
                    .or_insert_with(|| PartInfo {
                        footprint: sym.footprint.clone(),
                        value: sym.value.clone(),
                        library_ref: sym.library_ref.clone(),
                        sheet: slot.name.clone(),
                    });
            }
        }
        // The open footprint library first, then those of open IntLibs.
        let all: Vec<Footprint>;
        let library = if self.libs.has_footprints() {
            all = library
                .iter()
                .chain(self.libs.footprints())
                .cloned()
                .collect();
            &all[..]
        } else {
            library
        };
        let sources = Sources {
            parts: Some(&parts),
            library,
            hier: Some(trace_core::eco::Hier {
                before: &before_names,
                after: &after_names,
                scope: self.scope,
            }),
            keep_removed: self.keep_removed,
        };
        trace_core::eco::plan_with(&before, &after, &renames, &scene.board, sources)
    }

    /// The first free designator with the letters of `like` (R for R12),
    /// across every sheet and the board.
    fn free_designator(&self, like: &str, scene: Option<&Scene>) -> String {
        let taken: HashSet<String> = self
            .slots
            .iter()
            .filter_map(|s| s.sheet.as_ref())
            .flat_map(|s| s.drawing.parts.iter())
            .map(|p| p.designator.to_ascii_uppercase())
            .collect();
        let prefix = designator_prefix(like);
        let prefix = if prefix.is_empty() { "U" } else { prefix };
        match scene {
            Some(sc) => next_designator(&sc.board, prefix, &taken),
            None => next_designator(&trace_core::Board::default(), prefix, &taken),
        }
    }

    /// Copies part `i` of the current sheet beside it as a new part with
    /// the next free designator, and selects the copy.
    fn copy_part(&mut self, i: usize, scene: Option<&Scene>) {
        let cur = self.current;
        let Some((name, d)) = self
            .slots
            .get(cur)
            .and_then(|s| s.sheet.as_ref())
            .and_then(|s| {
                Some((
                    s.drawing.parts.get(i)?.designator.clone(),
                    s.drawing.clear_spot(i),
                ))
            })
        else {
            return;
        };
        let new = self.free_designator(&name, scene);
        let mut made = None;
        let n2 = new.clone();
        self.edit(|s| made = s.copy_part(i, d, &n2));
        if let Some(n) = made {
            self.pick_sel(SchSel::part(n));
            self.note = Some(format!(
                "Copied {name} as {new}. Wire it up, then Update PCB adds it to the board."
            ));
        }
    }

    /// Selects `sel`; one part, wire or tag alone is also the one the side
    /// panel edits.
    fn pick_sel(&mut self, sel: SchSel) {
        set_sel!(self, sel);
    }

    /// What a placing tool puts down before anything was typed for it, with
    /// or without the Navigator panel in view.
    fn tool_defaults(&mut self) {
        if self.tool == SchTool::Harness && self.harness_kind.is_empty() {
            self.harness_kind = "SPI".into();
            self.harness_entries = "MOSI, MISO, SCK, CS".into();
        }
        if self.tool == SchTool::Port && self.port_name.is_empty() {
            self.port_name = "PORT".into();
        }
        if self.tool == SchTool::Power && self.power_net.is_empty() {
            self.power_net = "GND".into();
            self.power_style = 4;
            self.power_orient = 3;
        }
    }

    /// New designators for the parts of a clipboard sheet: the next free
    /// ones, gates of one part sharing theirs.
    fn paste_names(&self, clip: &Sheet, scene: Option<&Scene>) -> HashMap<String, String> {
        let mut taken: HashSet<String> = self
            .slots
            .iter()
            .filter_map(|s| s.sheet.as_ref())
            .flat_map(|s| s.drawing.parts.iter())
            .map(|p| p.designator.to_ascii_uppercase())
            .collect();
        let empty = trace_core::Board::default();
        let board = scene.map_or(&empty, |sc| &sc.board);
        let mut names = HashMap::new();
        for q in &clip.drawing.parts {
            if names.contains_key(&q.designator) {
                continue;
            }
            let prefix = designator_prefix(&q.designator);
            let prefix = if prefix.is_empty() { "U" } else { prefix };
            let n = next_designator(board, prefix, &taken);
            taken.insert(n.to_ascii_uppercase());
            names.insert(q.designator.clone(), n);
        }
        names
    }

    /// Pastes the clipboard to follow the pointer (at `at`) until a click
    /// drops it.
    fn paste(&mut self, at: [f64; 2], scene: Option<&Scene>) {
        let Some(clip) = self.clip.clone() else {
            self.note = Some("Nothing copied yet: select something and press Ctrl+C.".into());
            return;
        };
        let Some((lo, _)) = clip.drawing.sel_bounds(&clip.drawing.select_all()) else {
            return;
        };
        let names = self.paste_names(&clip, scene);
        let d = snap([at[0] - lo[0], at[1] - lo[1]], GRID);
        let mut made = SchSel::default();
        self.edit(|s| made = s.paste_clip(&clip, d, &names));
        let n = made.parts.len();
        self.pick_sel(made);
        self.tool = SchTool::Select;
        self.drag = Some(snap(at, GRID));
        self.floating = true;
        self.note = Some(if n > 0 {
            format!("Pasted with new designators ({n} parts): click to drop, Space turns, X / Y mirror, Esc cancels.")
        } else {
            "Pasted: click to drop, Space turns, X / Y mirror, Esc cancels.".into()
        });
    }

    /// The board now matches the sheets.
    /// Update PCB without the dialog, for scripts: the changes as text
    /// and the edits to apply to the board. The sheets count as synced.
    pub fn update_for_script(
        &mut self,
        scene: &Scene,
        library: &[Footprint],
    ) -> (Vec<String>, Vec<trace_core::edit::Edit>) {
        let plan = self.plan(scene, library);
        let text = plan.changes.iter().map(|c| c.describe()).collect();
        if !plan.edits.is_empty() {
            self.synced_now();
        }
        (text, plan.edits)
    }

    fn synced_now(&mut self) {
        self.baseline = self
            .slots
            .iter()
            .map(|s| s.sheet.as_ref().map(|s| synced(&s.drawing)))
            .collect();
        self.renames.clear();
        self.dirty = true;
    }

    /// Makes one edit to the current sheet as an undoable step.
    fn edit(&mut self, f: impl FnOnce(&mut Sheet)) {
        let cur = self.current;
        let Some(sheet) = self.slots.get_mut(cur).and_then(|s| s.sheet.as_mut()) else {
            return;
        };
        self.undo.push(vec![(cur, sheet.clone())]);
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
        f(sheet);
        self.after_edit(cur);
    }

    /// Brings what is worked out from a sheet up to date after it changed.
    fn after_edit(&mut self, i: usize) {
        self.move_from = None;
        if let Some(s) = self.slots.get_mut(i) {
            if let Some(sheet) = &s.sheet {
                if i == self.current {
                    self.sel.clamp(&sheet.drawing);
                }
                s.boxes = sheet
                    .drawing
                    .shapes
                    .iter()
                    .map(|sh| shape_box(&sh.geom, sh.width))
                    .collect();
            }
        }
        self.hl_for = None;
        self.sel_net = None;
        self.dirty = true;
        self.erc.stale = true;
    }

    fn step(&mut self, back: bool) {
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some(group) = from.pop() else { return };
        let mut back = Vec::new();
        let mut touched = Vec::new();
        for (i, sheet) in group {
            let Some(slot) = self.slots.get_mut(i) else {
                continue;
            };
            if let Some(now) = slot.sheet.replace(sheet) {
                back.push((i, now));
            }
            touched.push(i);
        }
        if !back.is_empty() {
            to.push(back);
        }
        if !touched.contains(&self.current) {
            if let Some(&i) = touched.first() {
                self.select_sheet(i);
            }
        }
        self.pick_sel(SchSel::default());
        for i in touched {
            self.after_edit(i);
        }
        self.erc.stale = true;
    }

    pub fn select_sheet(&mut self, i: usize) {
        if i < self.slots.len() && i != self.current {
            self.current = i;
            self.sel_net = None;
            self.pick_sel(SchSel::default());
            self.wire_pts.clear();
            self.drag = None;
            self.boxing = None;
            self.needs_fit = true;
        }
    }

    /// How the sheets nest (sheets not read yet count as empty).
    fn hier_tree(&self) -> hier::Tree {
        let empty = Drawing::default();
        let names: Vec<&str> = self.slots.iter().map(|s| s.name.as_str()).collect();
        let ds: Vec<&Drawing> = self
            .slots
            .iter()
            .map(|s| s.sheet.as_ref().map_or(&empty, |s| &s.drawing))
            .collect();
        hier::tree(&names, &ds)
    }

    /// The port a sheet entry leads to, or the sheet entry above a port.
    fn other_end(&self, sheet: usize, tag: usize) -> Option<(usize, Pt)> {
        let empty = Drawing::default();
        let ds: Vec<&Drawing> = self
            .slots
            .iter()
            .map(|s| s.sheet.as_ref().map_or(&empty, |s| &s.drawing))
            .collect();
        let (s, t) = hier::other_end(&ds, &self.hier_tree(), sheet, tag)?;
        Some((s, ds[s].tags[t].at.first().copied()?))
    }

    /// Goes to sheet `i` and frames `at`.
    fn go_to(&mut self, i: usize, at: Pt) {
        self.select_sheet(i);
        self.needs_fit = false;
        let (x, y) = (at[0] as f32, at[1] as f32);
        self.focus = Some([x - 2400.0, y - 1600.0, x + 2400.0, y + 1600.0]);
    }

    fn pad_nets(&mut self, scene: &Scene) -> &HashMap<(String, String), u32> {
        if self.pad_nets.as_ref().map(|p| &p.0) != Some(&scene.path) {
            let b = &scene.board;
            let mut m = HashMap::new();
            for p in &b.geometry.pads {
                if let (Some(c), Some(n)) = (p.component, p.net) {
                    if let Some(comp) = b.components.get(c as usize) {
                        m.entry(key(&comp.designator, &p.name)).or_insert(n);
                    }
                }
            }
            self.pad_nets = Some((scene.path.clone(), m));
        }
        &self.pad_nets.as_ref().unwrap().1
    }

    /// The board net a sheet net is, found through its pins, else its name.
    fn board_net(&mut self, sheet: usize, net: usize, scene: &Scene) -> Option<u32> {
        let pins: Vec<(String, String)> = {
            let d = &self.slots[sheet].sheet.as_ref()?.drawing;
            d.nets[net]
                .pins
                .iter()
                .map(|&p| {
                    let pin = &d.pins[p as usize];
                    key(&d.parts[pin.part as usize].designator, &pin.number)
                })
                .collect()
        };
        let map = self.pad_nets(scene);
        if let Some(n) = pins.iter().find_map(|k| map.get(k).copied()) {
            return Some(n);
        }
        let d = &self.slots[sheet].sheet.as_ref()?.drawing;
        let name = d.nets[net].name.as_ref()?;
        scene.net_by_name.get(name).copied().or_else(|| {
            scene
                .board
                .nets
                .iter()
                .position(|n| n.name.eq_ignore_ascii_case(name))
                .map(|i| i as u32)
        })
    }

    /// Which sheet nets belong to a board net, on every sheet.
    fn update_highlight(&mut self, board_net: Option<u32>, scene: Option<&Scene>) {
        let loaded = self.slots.iter().filter(|s| s.sheet.is_some()).count();
        let want = board_net.map(|n| (n, loaded));
        if self.hl_for == want && self.highlight.len() == self.slots.len() {
            return;
        }
        self.hl_for = want;
        self.highlight = vec![HashSet::new(); self.slots.len()];
        let (Some(n), Some(scene)) = (board_net, scene) else {
            return;
        };
        let b = &scene.board;
        let pads: HashSet<(String, String)> = b
            .geometry
            .pads
            .iter()
            .filter(|p| p.net == Some(n))
            .filter_map(|p| {
                let c = b.components.get(p.component? as usize)?;
                Some(key(&c.designator, &p.name))
            })
            .collect();
        let name = b.nets.get(n as usize).map(|x| x.name.to_ascii_uppercase());
        for (si, slot) in self.slots.iter().enumerate() {
            let Some(sheet) = &slot.sheet else { continue };
            let d = &sheet.drawing;
            for (ni, net) in d.nets.iter().enumerate() {
                let by_pin = net.pins.iter().any(|&p| {
                    let pin = &d.pins[p as usize];
                    pads.contains(&key(&d.parts[pin.part as usize].designator, &pin.number))
                });
                let by_name = net.pins.is_empty()
                    && net
                        .name
                        .as_ref()
                        .is_some_and(|x| Some(x.to_ascii_uppercase()) == name);
                if by_pin || by_name {
                    self.highlight[si].insert(ni);
                }
            }
        }
    }

    /// Sheets where the board net appears.
    pub fn sheets_with(&mut self, board_net: u32, scene: &Scene) -> Vec<usize> {
        self.update_highlight(Some(board_net), Some(scene));
        (0..self.slots.len())
            .filter(|&i| !self.highlight[i].is_empty())
            .collect()
    }

    /// Goes to the first sheet with the board net and frames it.
    pub fn reveal(&mut self, board_net: u32, scene: &Scene) -> bool {
        let sheets = self.sheets_with(board_net, scene);
        let Some(&first) = sheets
            .iter()
            .find(|&&i| i == self.current)
            .or(sheets.first())
        else {
            return false;
        };
        self.select_sheet(first);
        self.needs_fit = false;
        let Some(d) = self.slots[first].sheet.as_ref().map(|s| &s.drawing) else {
            return false;
        };
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let mut grow = |p: [f64; 2]| {
            b = [
                b[0].min(p[0] as f32),
                b[1].min(p[1] as f32),
                b[2].max(p[0] as f32),
                b[3].max(p[1] as f32),
            ];
        };
        for &ni in &self.highlight[first] {
            let net = &d.nets[ni];
            for &w in &net.wires {
                d.wires[w as usize].iter().for_each(|&p| grow(p));
            }
            for &p in &net.pins {
                grow(d.pins[p as usize].at);
            }
        }
        if b[0] <= b[2] {
            // At least a quarter of an A4 sheet, so there is context around.
            let (cx, cy) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
            let (hw, hh) = (
                ((b[2] - b[0]) / 2.0).max(2400.0),
                ((b[3] - b[1]) / 2.0).max(1600.0),
            );
            let b = [cx - hw, cy - hh, cx + hw, cy + hh];
            let pad = 300.0;
            self.focus = Some([b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad]);
        }
        true
    }

    /// Goes to the sheet with this part and frames it.
    pub fn reveal_part(&mut self, designator: &str) -> bool {
        for (si, slot) in self.slots.iter().enumerate() {
            let Some(sheet) = &slot.sheet else { continue };
            if let Some(pi) = sheet
                .drawing
                .parts
                .iter()
                .position(|p| p.designator.eq_ignore_ascii_case(designator))
            {
                let p = &sheet.drawing.parts[pi];
                let b = [
                    p.min[0] as f32 - 800.0,
                    p.min[1] as f32 - 800.0,
                    p.max[0] as f32 + 800.0,
                    p.max[1] as f32 + 800.0,
                ];
                self.select_sheet(si);
                self.needs_fit = false;
                self.focus = Some(b);
                self.pick_sel(SchSel::part(pi));
                return true;
            }
        }
        false
    }

    /// The sheet list for the side panel.
    pub fn side_panel(
        &mut self,
        ui: &mut egui::Ui,
        board_net: Option<u32>,
        scene: Option<&Scene>,
        library: &[Footprint],
    ) {
        self.poll();
        self.update_highlight(board_net, scene);
        if let Some(p) = &self.project {
            ui.label(
                RichText::new(
                    p.file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                )
                .strong(),
            );
        }
        if let Some((done, total)) = self.loading() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Reading sheets: {done} of {total}"));
            });
        }
        // Editing tools.
        ui.horizontal(|ui| {
            for (t, name, tip) in [
                (
                    SchTool::Select,
                    "Select",
                    "Click to select (Shift or Ctrl+click adds), drag to move, drag on the sheet for a box (left to right: inside; right to left: touching). Right or middle drag pans.",
                ),
                (
                    SchTool::Wire,
                    "Wire",
                    "Draw wires: click each corner, double-click or Esc to end (W)",
                ),
                (
                    SchTool::Label,
                    "Net label",
                    "Click a wire or pin to name its net (N)",
                ),
                (
                    SchTool::Power,
                    "Power port",
                    "Click a pin or wire end to place a power port: GND, +3V3... (G; Space turns it)",
                ),
                (
                    SchTool::NoErc,
                    "No ERC",
                    "Click a pin or wire to mark it as left open on purpose: the ERC does not check it",
                ),
                (
                    SchTool::Port,
                    "Port",
                    "Click a wire, bus or signal harness end to place a port that carries it to other sheets",
                ),
                (
                    SchTool::Directive,
                    "Directive",
                    "Click a wire to give its net a net class and PCB rules (impedance, width, gap, clearance, length): Update PCB makes them on the board",
                ),
            ] {
                if ui
                    .selectable_label(self.tool == t, name)
                    .on_hover_text(tip)
                    .clicked()
                {
                    self.tool = t;
                    self.wire_pts.clear();
                }
            }
        });
        ui.horizontal(|ui| {
            for (t, name, tip) in [
                (
                    SchTool::Bus,
                    "Bus",
                    "Draw a bus: click each corner, double-click or Esc to end (B). Name it with a net label like D[0..7]; its members join by their own labels D0..D7.",
                ),
                (
                    SchTool::BusEntry,
                    "Bus entry",
                    "Click a bus to place a 45 degree entry; Space turns it",
                ),
                (
                    SchTool::Harness,
                    "Harness",
                    "Place a harness connector: its type and entries below, click for its top-left corner",
                ),
                (
                    SchTool::SignalHarness,
                    "Signal harness",
                    "Draw a signal harness from a connector to a port, sheet entry or another connector (double-click or Esc ends)",
                ),
                (
                    SchTool::SheetSymbol,
                    "Sheet symbol",
                    "Place a sheet symbol, which stands for another sheet: click two corners",
                ),
            ] {
                if ui
                    .selectable_label(self.tool == t, name)
                    .on_hover_text(tip)
                    .clicked()
                {
                    self.tool = t;
                    self.wire_pts.clear();
                }
            }
        });
        ui.checkbox(&mut self.move_breaks, "Move breaks wires")
            .on_hover_text("Off: dragging parts keeps their wires connected, rubber-banded (Altium's Drag). On: they move alone and the wires stay (Altium's Move). Ctrl at the start of a drag does the other one.");
        self.tool_defaults();
        if self.tool == SchTool::Harness {
            ui.horizontal(|ui| {
                ui.label("Type");
                ui.add(egui::TextEdit::singleline(&mut self.harness_kind).desired_width(90.0));
                ui.checkbox(&mut self.harness_left, "Entries on the left");
            });
            ui.horizontal(|ui| {
                ui.label("Entries");
                ui.add(egui::TextEdit::singleline(&mut self.harness_entries).desired_width(200.0));
            });
        }
        if self.tool == SchTool::Port {
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(&mut self.port_name).desired_width(120.0));
            });
            ui.label(
                RichText::new("On a bus name it D[0..7]; on a signal harness its name names the harness (SPI1.MOSI).")
                    .weak()
                    .small(),
            );
        }
        if self.tool == SchTool::BusEntry {
            let way =
                ["up right", "up left", "down left", "down right"][self.entry_turn as usize % 4];
            ui.label(
                RichText::new(format!("Leans {way}: Space turns it."))
                    .weak()
                    .small(),
            );
        }
        if self.tool == SchTool::Power {
            ui.horizontal(|ui| {
                for (net, style, orient) in [
                    ("GND", 4, 3),
                    ("AGND", 5, 3),
                    ("+3V3", 2, 1),
                    ("+5V", 2, 1),
                    ("VCC", 1, 1),
                ] {
                    if ui.selectable_label(self.power_net == net, net).clicked() {
                        self.power_net = net.into();
                        self.power_style = style;
                        self.power_orient = orient;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Net");
                ui.add(egui::TextEdit::singleline(&mut self.power_net).desired_width(90.0));
                let name = trace_altium::POWER_STYLES
                    .iter()
                    .find(|s| s.0 == self.power_style)
                    .map_or("Bar", |s| s.1);
                egui::ComboBox::from_id_salt("power-style")
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for (k, n) in trace_altium::POWER_STYLES {
                            ui.selectable_value(&mut self.power_style, k, n);
                        }
                    });
            });
            let way = ["right", "up", "left", "down"][self.power_orient.rem_euclid(4) as usize];
            ui.label(
                RichText::new(format!("Points {way}: Space turns it."))
                    .weak()
                    .small(),
            );
        }
        // What is selected, and what can be done with it.
        if self.sel.len() > 1 {
            let s = &self.sel;
            let mut what = Vec::new();
            for (n, one, many) in [
                (s.parts.len(), "part", "parts"),
                (s.wires.len(), "wire", "wires"),
                (s.tags.len(), "label or port", "labels and ports"),
                (s.junctions.len(), "junction", "junctions"),
                (s.no_erc.len(), "No ERC marker", "No ERC markers"),
                (s.buses.len(), "bus", "buses"),
                (s.bus_entries.len(), "bus entry", "bus entries"),
                (s.harnesses.len(), "harness connector", "harness connectors"),
                (
                    s.signal_harnesses.len(),
                    "signal harness",
                    "signal harnesses",
                ),
                (s.shapes.len(), "drawn line or box", "drawn lines and boxes"),
                (s.texts.len(), "text", "texts"),
            ] {
                if n > 0 {
                    what.push(format!("{n} {}", if n == 1 { one } else { many }));
                }
            }
            ui.label(RichText::new(format!("Selected: {}", what.join(", "))).strong());
            let mut kind = None;
            let mut del = false;
            let mut copy = false;
            ui.horizontal_wrapped(|ui| {
                if ui.button("Turn").on_hover_text("Space").clicked() {
                    kind = Some(Xf::Turn([0.0, 0.0]));
                }
                if ui
                    .button("Mirror X")
                    .on_hover_text("X: flip left to right")
                    .clicked()
                {
                    kind = Some(Xf::MirrorX(0.0));
                }
                if ui
                    .button("Mirror Y")
                    .on_hover_text("Y: flip top to bottom")
                    .clicked()
                {
                    kind = Some(Xf::MirrorY(0.0));
                }
                if ui
                    .button("Copy")
                    .on_hover_text("Ctrl+C; Ctrl+V pastes")
                    .clicked()
                {
                    copy = true;
                }
                if ui.button("Delete").on_hover_text("Delete").clicked() {
                    del = true;
                }
            });
            let cur = self.current;
            let sel = self.sel.clone();
            let centre = self
                .slots
                .get(cur)
                .and_then(|s| s.sheet.as_ref())
                .and_then(|s| s.drawing.sel_centre(&sel));
            if let (Some(k), Some(c)) = (kind, centre) {
                let xf = match k {
                    Xf::Turn(_) => Xf::Turn(c),
                    Xf::MirrorX(_) => Xf::MirrorX(c[0]),
                    _ => Xf::MirrorY(c[1]),
                };
                self.edit(|s| s.drawing.xf_sel(&sel, xf));
            }
            if copy {
                self.clip = self
                    .slots
                    .get(cur)
                    .and_then(|s| s.sheet.as_ref())
                    .map(|s| s.clip(&sel));
                self.note = Some("Copied: Ctrl+V pastes it here or on another sheet.".into());
            }
            if del {
                self.edit(|s| s.drawing.delete_sel(&sel));
                self.pick_sel(SchSel::default());
            }
        }
        self.graphic_form(ui, "navigator");
        self.symbol_form(ui, "navigator");
        self.harness_form(ui, "navigator");
        if self.tags_selected().len() > 1 {
            self.tag_form(ui, "navigator");
        }
        // One bus: break it out into named members.
        if self.sel.len() == 1 && self.sel.buses.len() == 1 {
            let b = self.sel.buses[0];
            ui.label(RichText::new("Bus").strong());
            if self.breakout_name.is_empty() {
                self.breakout_name = "D[0..7]".into();
            }
            let mut go = false;
            ui.horizontal(|ui| {
                ui.label("Members");
                ui.add(egui::TextEdit::singleline(&mut self.breakout_name).desired_width(100.0));
                ui.checkbox(&mut self.breakout_flip, "Other side");
                go = ui
                    .button("Break out")
                    .on_hover_text("An entry, a wire and a net label per member, 100 mil apart from the bus's start, and a label naming the bus")
                    .clicked();
            });
            if go {
                match trace_core::bus_members(self.breakout_name.trim()) {
                    Some(m) => {
                        let (name, flip) =
                            (self.breakout_name.trim().to_string(), self.breakout_flip);
                        let cur = self.current;
                        let start = self
                            .slots
                            .get(cur)
                            .and_then(|s| s.sheet.as_ref())
                            .and_then(|s| s.drawing.buses.get(b))
                            .and_then(|bus| {
                                let (a, c) = (bus[0], bus[1]);
                                let l = (c[0] - a[0]).hypot(c[1] - a[1]);
                                (l > 0.0).then(|| {
                                    [
                                        a[0] + (c[0] - a[0]) / l * 100.0,
                                        a[1] + (c[1] - a[1]) / l * 100.0,
                                    ]
                                })
                            });
                        if let Some(start) = start {
                            let mut n = 0;
                            self.edit(|s| {
                                n = s.drawing.bus_breakout(b, &name, start, 100.0, 300.0, flip)
                            });
                            self.note = Some(format!("Broke out {n} of {} members.", m.len()));
                        }
                    }
                    None => self.note = Some("Write the members as a range, like D[0..7].".into()),
                }
            }
        }
        if ui
            .button("Place symbol…")
            .on_hover_text("Place a new part from a symbol library (.SchLib or .IntLib) (P)")
            .clicked()
        {
            self.libs.open = true;
        }
        if ui
            .button("Symbol editor…")
            .on_hover_text("Draw and edit library symbols (.SchLib): body, pins, pin table, parts; then update the placed parts")
            .clicked()
        {
            self.symedit.open = true;
        }
        ui.horizontal(|ui| {
            let save = ui
                .add_enabled(self.dirty, egui::Button::new("Save"))
                .on_hover_text("Save the sheets as one Trace schematic file next to the project (Ctrl+S)");
            if save.clicked() {
                self.note = Some(match self.save() {
                    Ok(p) => format!("Saved {}", p.display()),
                    Err(e) => e,
                });
            }
            if ui
                .button("Save as Altium…")
                .on_hover_text("Write each sheet as an Altium .SchDoc (with a copy of the project) into a folder you pick")
                .clicked()
            {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_title("Folder for the Altium sheets")
                    .set_directory(self.project_dir())
                    .pick_folder()
                {
                    self.note = Some(match self.save_altium(&dir) {
                        Ok(n) => format!("Wrote {n} Altium sheets to {}", dir.display()),
                        Err(e) => e,
                    });
                }
            }
            if let Some(scene) = scene {
                if ui
                    .button("Update PCB…")
                    .on_hover_text(
                        "Carry the sheet edits to the board: pin nets, new nets, net and part names, \
                         new and removed parts; tracks follow their pads to new nets",
                    )
                    .clicked()
                {
                    self.update_board(scene, library);
                }
                if std::mem::take(&mut self.eco_stale) && self.eco.is_some() {
                    self.eco = Some(self.plan(scene, library));
                }
            }
            if ui
                .add_enabled(!self.undo.is_empty(), egui::Button::new("⟲"))
                .on_hover_text("Undo (Ctrl+Z)")
                .clicked()
            {
                self.step(true);
            }
            if ui
                .add_enabled(!self.redo.is_empty(), egui::Button::new("⟳"))
                .on_hover_text("Redo (Ctrl+Y)")
                .clicked()
            {
                self.step(false);
            }
        });
        ui.horizontal(|ui| {
            if ui
                .button("Annotate…")
                .on_hover_text("Number parts without a designator number (R?, U?A), or every part again, in sheet order")
                .clicked()
            {
                self.erc.annotate_open = true;
            }
            if ui
                .button("Parameters…")
                .on_hover_text("Parameter Manager: every part on the open sheets in one table; edit values, footprints and descriptions, find and replace down a column")
                .clicked()
            {
                self.open_params();
            }
            if ui
                .button("Template…")
                .on_hover_text("Sheet template: paper, border zones and title block fields, for this sheet or all of them")
                .clicked()
            {
                self.open_template();
            }
            if ui
                .button("SPICE…")
                .on_hover_text("Simulate the open sheets in ngspice or LTspice: operating point, transient (with power measurements: ripple, start-up, jitter, efficiency) or AC sweep; or write the SPICE deck")
                .clicked()
            {
                self.open_spice();
            }
            if ui
                .button("Check (ERC)")
                .on_hover_text("Electrical rule check: unconnected pins, one-pin nets, outputs driving each other, undriven inputs, duplicate designators, nets with two names, loose wire ends")
                .clicked()
            {
                self.run_erc();
            }
            if ui
                .button("PDF…")
                .on_hover_text("Draw every sheet into one PDF, a page per sheet at its own paper size")
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Save the sheets as PDF")
                    .set_directory(self.project_dir())
                    .add_filter("PDF", &["pdf"])
                    .save_file()
                {
                    let (_, sheets) = self.sheets();
                    let title = path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let bytes = trace_export::sheets_pdf(&sheets, &title);
                    self.note = Some(match std::fs::write(&path, bytes) {
                        Ok(()) => format!("Wrote {} sheets to {}", sheets.len(), path.display()),
                        Err(e) => format!("Could not write {}: {e}", path.display()),
                    });
                }
            }
            if ui
                .button("Netlist…")
                .on_hover_text("Write the sheets' net list: Protel/Altium .NET (parts, then nets) or a text list (one line per net: name and part.pin)")
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Save the net list")
                    .set_directory(self.project_dir())
                    .add_filter("Protel/Altium net list", &["NET", "net"])
                    .add_filter("Text net list", &["txt"])
                    .save_file()
                {
                    self.note = Some(match self.save_netlist(&path) {
                        Ok(n) => format!("Wrote {n} nets to {}", path.display()),
                        Err(e) => e,
                    });
                }
            }
        });
        if let Some(n) = &self.note {
            ui.label(RichText::new(n).weak().small());
        }
        ui.separator();
        let tree = self.hier_tree();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Sheets").weak());
            if let Some((p, li)) = tree.parent.get(self.current).copied().flatten() {
                let name = self.slots[p].name.clone();
                if ui
                    .small_button(format!("⬆ {name}"))
                    .on_hover_text("Up to the sheet that places this one")
                    .clicked()
                {
                    let at = self.slots[p].sheet.as_ref().and_then(|s| {
                        let l = s.drawing.links.get(li)?;
                        Some([(l.min[0] + l.max[0]) / 2.0, (l.min[1] + l.max[1]) / 2.0])
                    });
                    match at {
                        Some(at) => self.go_to(p, at),
                        None => self.select_sheet(p),
                    }
                }
            }
        });
        let before = self.scope;
        ui.horizontal(|ui| {
            ui.label("Nets join");
            egui::ComboBox::from_id_salt("net_scope")
                .selected_text(self.scope.label())
                .width(200.0)
                .show_ui(ui, |ui| {
                    for s in Scope::ALL {
                        ui.selectable_value(&mut self.scope, s, s.label());
                    }
                })
                .response
                .on_hover_text("How nets join across sheets (Altium's net identifier scope, read from the project). Automatic: hierarchical when there are sheet entries, flat when there are ports, global otherwise.");
        });
        if self.scope != before {
            self.dirty = true;
            self.erc.stale = true;
        }
        let mut go = None;
        egui::ScrollArea::vertical()
            .id_salt("sheets")
            .max_height(ui.available_height() * 0.6)
            .show(ui, |ui| {
                // Channels each sheet is placed as.
                let mut placed = vec![0usize; self.slots.len()];
                for (si, kids) in tree.child.iter().enumerate() {
                    let Some(sheet) = &self.slots[si].sheet else {
                        continue;
                    };
                    for (li, c) in kids.iter().enumerate() {
                        if let (Some(c), Some(l)) = (*c, sheet.drawing.links.get(li)) {
                            placed[c] += l.channels().len();
                        }
                    }
                }
                for (i, depth) in tree.order() {
                    let s = &self.slots[i];
                    let name = if placed[i] > 1 {
                        format!("{} ×{}", s.name, placed[i])
                    } else {
                        s.name.clone()
                    };
                    let mut text = RichText::new(name);
                    if self.highlight.get(i).is_some_and(|h| !h.is_empty()) {
                        text = text.color(HIGHLIGHT);
                    }
                    if s.error.is_some() {
                        text = text.strikethrough();
                    }
                    let r = ui
                        .horizontal(|ui| {
                            ui.add_space(depth as f32 * 14.0);
                            ui.selectable_label(i == self.current, text)
                        })
                        .inner;
                    let r = if placed[i] > 1 {
                        r.on_hover_text(format!(
                            "Placed {} times: each copy's parts get the channel's name (R1_CH1)",
                            placed[i]
                        ))
                    } else {
                        r
                    };
                    let r = match &s.error {
                        Some(e) => r.on_hover_text(e),
                        None => r,
                    };
                    if r.clicked() {
                        go = Some(i);
                    }
                }
            });
        if let Some(i) = go {
            self.select_sheet(i);
        }
        if board_net.is_some() {
            ui.label(
                RichText::new("Sheets in orange have the selected net.")
                    .weak()
                    .small(),
            );
        }
        ui.separator();
        let cur = self.current;
        // Name and value of the selected part, which can be changed.
        if let Some(pi) = self.sel_part {
            let found = self
                .slots
                .get(cur)
                .and_then(|s| s.sheet.as_ref())
                .and_then(|sheet| {
                    let p = sheet.drawing.parts.get(pi)?;
                    let sym = sheet.symbols.get(p.symbol)?;
                    Some((
                        p.designator.clone(),
                        sym.value.clone().unwrap_or_default(),
                        sym.library_ref.clone(),
                        sym.description.clone(),
                    ))
                });
            if let Some((name, value, lib, desc)) = found {
                if self.edit_for != Some((cur, pi)) {
                    self.edit_for = Some((cur, pi));
                    self.edit_name = name.clone();
                    self.edit_value = value.clone();
                    self.edit_desc = desc.clone();
                }
                ui.label(RichText::new(&name).strong().size(16.0));
                let mut apply = false;
                egui::Grid::new("part_fields")
                    .num_columns(2)
                    .show(ui, |ui| {
                        ui.label("Designator");
                        let r = ui.text_edit_singleline(&mut self.edit_name);
                        apply |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.end_row();
                        ui.label("Value");
                        let r = ui.text_edit_singleline(&mut self.edit_value);
                        apply |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.end_row();
                        ui.label("Description");
                        let r = ui.add(
                            egui::TextEdit::multiline(&mut self.edit_desc)
                                .desired_rows(2)
                                .hint_text("what the part does, notes…"),
                        );
                        apply |= r.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.ctrl);
                        ui.end_row();
                    });
                let changed = self.edit_name.trim() != name
                    || self.edit_value.trim() != value
                    || self.edit_desc.trim() != desc.trim();
                let mut copy = false;
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(changed, egui::Button::new("Apply"))
                        .clicked()
                    {
                        apply = true;
                    }
                    copy = ui
                        .button("Copy part")
                        .on_hover_text("A copy beside it with the next free designator and the same footprint (Ctrl+D)")
                        .clicked();
                });
                if copy {
                    self.copy_part(pi, scene);
                }
                if apply && changed {
                    let (new_name, new_value) = (
                        self.edit_name.trim().to_string(),
                        self.edit_value.trim().to_string(),
                    );
                    let taken = new_name != name
                        && self.slots.iter().filter_map(|s| s.sheet.as_ref()).any(|s| {
                            s.drawing
                                .parts
                                .iter()
                                .any(|p| p.designator.eq_ignore_ascii_case(&new_name))
                        });
                    if new_name.is_empty() || taken {
                        self.note = Some(format!(
                            "{new_name} is already used; pick another designator."
                        ));
                    } else {
                        if new_name != name {
                            // Every unit of a multi-part component shares the name.
                            let was = self
                                .renames
                                .remove(&name.to_ascii_uppercase())
                                .unwrap_or_else(|| name.to_ascii_uppercase());
                            self.renames.insert(new_name.to_ascii_uppercase(), was);
                            let first = self
                                .original_renames
                                .remove(&name.to_ascii_uppercase())
                                .unwrap_or_else(|| name.to_ascii_uppercase());
                            self.original_renames
                                .insert(new_name.to_ascii_uppercase(), first);
                        }
                        let (n2, v2, old) = (new_name.clone(), new_value.clone(), name.clone());
                        let d2 = self.edit_desc.trim().to_string();
                        self.edit(move |sheet| {
                            let units: Vec<usize> = sheet
                                .drawing
                                .parts
                                .iter()
                                .enumerate()
                                .filter(|(_, p)| p.designator == old)
                                .map(|(i, _)| i)
                                .collect();
                            for i in units {
                                if n2 != old {
                                    sheet.drawing.rename_part(i, &n2);
                                }
                                sheet.set_value(i, &v2);
                                let k = sheet.drawing.parts[i].symbol;
                                if let Some(y) = sheet.symbols.get_mut(k) {
                                    y.description = d2.clone();
                                }
                            }
                        });
                        self.edit_for = None;
                        self.note = Some(
                            "Changed on the sheet. Update PCB carries it to the board.".into(),
                        );
                    }
                }
                ui.label(RichText::new(&lib).weak());
                // The datasheet, searched on the web for the selected part.
                ui.separator();
                ui.label(RichText::new("Datasheet").strong());
                match crate::datasheet::part_number(&value, &lib) {
                    Some(pn) => {
                        let ctx = ui.ctx().clone();
                        let mut retry = false;
                        match self.datasheet.get(&pn, &ctx) {
                            None => {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(format!("Searching the web for {pn}…"));
                                });
                            }
                            Some(Ok(found)) => {
                                for f in found {
                                    let t = if f.title.is_empty() { &f.url } else { &f.title };
                                    ui.hyperlink_to(t, &f.url).on_hover_text(&f.url);
                                }
                            }
                            Some(Err(e)) => {
                                ui.label(RichText::new(format!("{pn}: {e}")).weak());
                                retry = ui.small_button("Search again").clicked();
                            }
                        }
                        if retry {
                            self.datasheet.retry(&pn);
                        }
                        ui.hyperlink_to(
                            format!("Search for {pn} in the browser"),
                            crate::datasheet::search_url(&pn),
                        );
                    }
                    None => {
                        ui.label(
                            RichText::new("No part number in its value or library name.")
                                .weak()
                                .small(),
                        );
                        let q = if value.is_empty() { &lib } else { &value };
                        ui.hyperlink_to("Search in the browser", crate::datasheet::search_url(q));
                    }
                }
            }
        } else if let Some(t) = self.sel_tag {
            let found = self
                .slots
                .get(cur)
                .and_then(|s| s.sheet.as_ref())
                .and_then(|s| s.drawing.tags.get(t))
                .map(|t| (t.text.clone(), t.kind, t.params.clone()));
            if let Some((text, kind, params)) = found {
                if kind == trace_core::TagKind::Directive {
                    ui.label(RichText::new(format!("{kind:?} {text}")).strong());
                    if self.edit_for != Some((cur, usize::MAX - t)) {
                        self.edit_for = Some((cur, usize::MAX - t));
                        self.directive_fields = fields_of(&text, &params);
                    }
                    directive_fields(ui, &mut self.directive_fields);
                    let (class, new) = directive_params(&self.directive_fields, &params);
                    if ui
                        .add_enabled(class != text || new != params, egui::Button::new("Apply"))
                        .clicked()
                    {
                        self.edit(move |s| s.drawing.set_directive(t, &class, &new));
                        self.edit_for = None;
                    }
                    ui.label(
                        RichText::new("Update PCB carries the class and rules to the board.")
                            .weak()
                            .small(),
                    );
                }
                if self.tags_selected().len() == 1 {
                    self.tag_form(ui, "navigator");
                }
            }
        }
        if let Some(sheet) = self.slots.get(self.current).and_then(|s| s.sheet.as_ref()) {
            if self.sel_part.is_some() || self.sel_tag.is_some() {
            } else if let Some(ni) = self.sel_net {
                if let Some(n) = sheet.drawing.nets.get(ni) {
                    ui.label(
                        RichText::new(n.name.clone().unwrap_or_else(|| "Unnamed net".into()))
                            .strong()
                            .size(16.0),
                    );
                    ui.label(format!("{} pins on this sheet", n.pins.len()));
                }
            } else {
                ui.label(
                    RichText::new(format!(
                        "{} parts, {} nets",
                        sheet.drawing.parts.len(),
                        sheet.drawing.nets.len()
                    ))
                    .weak(),
                );
            }
        }
    }

    /// The Active Bar floating over the top of the sheet, as Altium's
    /// schematic editor has it: one button per group of tools, each with
    /// its drop-down (the small triangle, or a right-click).
    fn active_bar(&mut self, ctx: &egui::Context, rect: Rect) {
        use crate::toolbar::{divider, group, Icon};
        use trace_core::sch_select::SchAlign;
        #[derive(Clone, Copy)]
        enum B {
            Tool(SchTool),
            Power(&'static str, i64, i64),
            Find,
            All,
            Clear,
            Turn,
            MirrorX,
            MirrorY,
            Delete,
            Breaks(bool),
            Align(SchAlign),
            Place,
            Annotate,
            Params,
            Template,
            Spice,
            Erc,
        }
        let mut b: Option<B> = None;
        let t = self.tool;
        let any = !self.sel.is_empty();
        let many = self.sel.parts.len()
            + self.sel.tags.len()
            + self.sel.harnesses.len()
            + self.sel.links.len()
            > 1;
        let breaks = self.move_breaks;
        let mi = |ui: &mut egui::Ui, b: &mut Option<B>, on: bool, label: &str, a: B| {
            if ui.add_enabled(on, egui::Button::new(label)).clicked() {
                *b = Some(a);
            }
        };
        let tool_mi = |ui: &mut egui::Ui, b: &mut Option<B>, label: &str, k: SchTool| {
            if ui.selectable_label(t == k, label).clicked() {
                *b = Some(B::Tool(k));
            }
        };
        egui::Area::new(egui::Id::new("sch_active_bar"))
            .order(egui::Order::Middle)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(egui::pos2(rect.center().x, rect.top() + 8.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(Color32::from_rgba_unmultiplied(28, 31, 37, 236))
                    .stroke(Stroke::new(1.0f32, Color32::from_gray(62)))
                    .rounding(6.0)
                    .inner_margin(egui::Margin::symmetric(6.0, 4.0))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 2.0),
                        blur: 8.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(90),
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let b = &mut b;
                            if group(ui, Icon::Filter, false, true, "Find Text (Ctrl+F): find parts, nets and text on every sheet", |ui| {
                                mi(ui, b, true, "Find Text…", B::Find);
                                mi(ui, b, true, "Select all (Ctrl+A)", B::All);
                            }) {
                                *b = Some(B::Find);
                            }
                            divider(ui);
                            if group(ui, Icon::Move, false, true, "Move and drag: drag the selection with the Select tool; turn and mirror it", |ui| {
                                if ui.selectable_label(!breaks, "Drag (wires follow)").clicked() {
                                    *b = Some(B::Breaks(false));
                                }
                                if ui.selectable_label(breaks, "Move (wires stay)").clicked() {
                                    *b = Some(B::Breaks(true));
                                }
                                ui.separator();
                                mi(ui, b, any, "Rotate selection (Space)", B::Turn);
                                mi(ui, b, any, "Mirror X (X)", B::MirrorX);
                                mi(ui, b, any, "Mirror Y (Y)", B::MirrorY);
                                mi(ui, b, any, "Delete selection", B::Delete);
                            }) {
                                *b = Some(if any { B::Turn } else { B::Tool(SchTool::Select) });
                            }
                            if group(ui, Icon::Select, t == SchTool::Select, true, "Select: click (Shift or Ctrl adds), drag a box (left to right: inside; right to left: touching)", |ui| {
                                tool_mi(ui, b, "Select (box, click)", SchTool::Select);
                                mi(ui, b, true, "Select all", B::All);
                                mi(ui, b, any, "Clear selection", B::Clear);
                            }) {
                                *b = Some(B::Tool(SchTool::Select));
                            }
                            if group(ui, Icon::Align, false, many, "Align the selected parts (select two or more)", |ui| {
                                for (k, how) in SchAlign::ALL.into_iter().enumerate() {
                                    if k == 3 || k == 6 {
                                        ui.separator();
                                    }
                                    mi(ui, b, many, how.label(), B::Align(how));
                                }
                            }) {
                                *b = Some(B::Align(SchAlign::Left));
                            }
                            divider(ui);
                            if group(ui, Icon::Component, false, true, "Place Part from a symbol library (P)", |ui| {
                                mi(ui, b, true, "Place Part… (P)", B::Place);
                                mi(ui, b, true, "Annotate…", B::Annotate);
                            }) {
                                *b = Some(B::Place);
                            }
                            let wiring = matches!(t, SchTool::Wire | SchTool::Bus | SchTool::BusEntry | SchTool::SignalHarness);
                            let wire_icon = if t == SchTool::Bus { Icon::Bus } else { Icon::Wire };
                            if group(ui, wire_icon, wiring, true, "Wire (W): click each corner, double-click or Esc ends", |ui| {
                                tool_mi(ui, b, "Wire (W)", SchTool::Wire);
                                tool_mi(ui, b, "Bus (B)", SchTool::Bus);
                                tool_mi(ui, b, "Bus Entry", SchTool::BusEntry);
                                tool_mi(ui, b, "Signal Harness", SchTool::SignalHarness);
                            }) {
                                *b = Some(B::Tool(if wiring { t } else { SchTool::Wire }));
                            }
                            if group(ui, Icon::Power, t == SchTool::Power, true, "Power Port (G): GND, +3V3...; Space turns it", |ui| {
                                for (label, net, style, orient) in [
                                    ("GND power port", "GND", 4, 3),
                                    ("AGND signal ground", "AGND", 5, 3),
                                    ("VCC power port", "VCC", 1, 1),
                                    ("+3V3 power port", "+3V3", 2, 1),
                                    ("+5V power port", "+5V", 2, 1),
                                ] {
                                    mi(ui, b, true, label, B::Power(net, style, orient));
                                }
                            }) {
                                *b = Some(B::Tool(SchTool::Power));
                            }
                            if group(ui, Icon::Harness, matches!(t, SchTool::Harness), true, "Harness Connector: its type and entries in the side panel", |ui| {
                                tool_mi(ui, b, "Harness Connector", SchTool::Harness);
                                tool_mi(ui, b, "Signal Harness", SchTool::SignalHarness);
                            }) {
                                *b = Some(B::Tool(SchTool::Harness));
                            }
                            if group(ui, Icon::Port, matches!(t, SchTool::Port), true, "Port: carries a wire, bus or harness to other sheets", |ui| {
                                tool_mi(ui, b, "Port", SchTool::Port);
                                tool_mi(ui, b, "Sheet Symbol", SchTool::SheetSymbol);
                                tool_mi(ui, b, "Net Label (N)", SchTool::Label);
                            }) {
                                *b = Some(B::Tool(SchTool::Port));
                            }
                            if group(ui, Icon::NetLabel, t == SchTool::Label, true, "Net Label (N): click a wire or pin to name its net", |ui| {
                                tool_mi(ui, b, "Net Label (N)", SchTool::Label);
                                tool_mi(ui, b, "Power Port", SchTool::Power);
                            }) {
                                *b = Some(B::Tool(SchTool::Label));
                            }
                            let dir = matches!(t, SchTool::NoErc | SchTool::Directive);
                            if group(ui, if t == SchTool::NoErc { Icon::NoErc } else { Icon::Directive }, dir, true, "Directives: Parameter Set (net class and PCB rules), Generic No ERC", |ui| {
                                tool_mi(ui, b, "Parameter Set (net class, rules)", SchTool::Directive);
                                tool_mi(ui, b, "Generic No ERC", SchTool::NoErc);
                            }) {
                                *b = Some(B::Tool(if dir { t } else { SchTool::Directive }));
                            }
                            if group(ui, Icon::Text, t == SchTool::Text, true, "Text String: a note on the sheet", |ui| {
                                tool_mi(ui, b, "Text String", SchTool::Text);
                                tool_mi(ui, b, "Net Label", SchTool::Label);
                            }) {
                                *b = Some(B::Tool(SchTool::Text));
                            }
                            let drawing = matches!(t, SchTool::Line | SchTool::Rect | SchTool::Ellipse);
                            if group(ui, Icon::Drawing, drawing, true, "Drawing Tools: line, rectangle, ellipse", |ui| {
                                tool_mi(ui, b, "Line", SchTool::Line);
                                tool_mi(ui, b, "Rectangle", SchTool::Rect);
                                tool_mi(ui, b, "Ellipse", SchTool::Ellipse);
                            }) {
                                *b = Some(B::Tool(if drawing { t } else { SchTool::Line }));
                            }
                            divider(ui);
                            if group(ui, Icon::Erc, false, true, "Validate (ERC): electrical rule check of the project", |ui| {
                                mi(ui, b, true, "Check (ERC)", B::Erc);
                                mi(ui, b, true, "Annotate…", B::Annotate);
                                mi(ui, b, true, "Parameter Manager…", B::Params);
                                mi(ui, b, true, "Sheet Template…", B::Template);
                                mi(ui, b, true, "SPICE Simulation…", B::Spice);
                            }) {
                                *b = Some(B::Erc);
                            }
                        });
                    });
            });
        match b {
            Some(B::Tool(k)) => self.use_tool(k),
            Some(B::Power(net, style, orient)) => {
                self.power_net = net.into();
                self.power_style = style;
                self.power_orient = orient;
                self.tool = SchTool::Power;
                self.wire_pts.clear();
            }
            Some(B::Find) => self.find.show_box(),
            Some(B::All) => self.bar_act = Some(Act::SelectAll),
            Some(B::Clear) => self.pick_sel(SchSel::default()),
            Some(B::Turn) => self.bar_act = Some(Act::Xf(XfKind::Turn)),
            Some(B::MirrorX) => self.bar_act = Some(Act::Xf(XfKind::MirrorX)),
            Some(B::MirrorY) => self.bar_act = Some(Act::Xf(XfKind::MirrorY)),
            Some(B::Delete) => self.bar_act = Some(Act::Delete),
            Some(B::Breaks(on)) => self.move_breaks = on,
            Some(B::Align(how)) => self.bar_act = Some(Act::Align(how)),
            Some(B::Place) => self.libs.open = true,
            Some(B::Annotate) => self.erc.annotate_open = true,
            Some(B::Params) => self.open_params(),
            Some(B::Template) => self.open_template(),
            Some(B::Spice) => self.open_spice(),
            Some(B::Erc) => self.run_erc(),
            None => {}
        }
    }

    pub fn use_tool(&mut self, tool: SchTool) {
        self.tool = tool;
        self.wire_pts.clear();
    }

    /// Opens the window that parts are placed from.
    pub fn place_part(&mut self) {
        self.libs.open = true;
    }

    /// Whether the standard bar's Undo, Redo and Copy can act.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn has_sel(&self) -> bool {
        !self.sel.is_empty()
    }

    /// A command from the standard bar over the sheet.
    pub fn command(&mut self, c: SchCmd) {
        self.bar_act = match c {
            SchCmd::Undo => Some(Act::Undo),
            SchCmd::Redo => Some(Act::Redo),
            SchCmd::Save => Some(Act::Save),
            SchCmd::Cut => Some(Act::Cut),
            SchCmd::Copy => Some(Act::Copy),
            SchCmd::Paste => Some(Act::Paste),
            SchCmd::Fit => {
                self.needs_fit = true;
                None
            }
            SchCmd::Zoom(k) => {
                let c = self.view.to_board(self.view.rect.center());
                self.view
                    .center_on(c, (self.view.scale * k).clamp(0.002, 50.0));
                None
            }
        };
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        board_net: Option<u32>,
        scene: Option<&Scene>,
    ) -> Option<Pick> {
        self.tool_defaults();
        self.poll();
        if let Some(slot) = self.slots.get_mut(self.current) {
            slot.refresh_junctions();
        }
        self.update_highlight(board_net, scene);
        if self.sel_net.is_some() && board_net != self.picked {
            self.sel_net = None;
        }
        let (rect, resp) =
            ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        self.view.rect = rect;
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(40, 42, 48));
        self.active_bar(ui.ctx(), rect);
        let cur = self.current;
        let Some(sheet) = self.slots.get(cur).and_then(|s| s.sheet.as_ref()) else {
            let msg = match self.slots.get(cur).and_then(|s| s.error.clone()) {
                Some(e) => format!("Could not read this sheet: {e}"),
                None => "Reading the sheet…".into(),
            };
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                msg,
                FontId::proportional(16.0),
                Color32::GRAY,
            );
            return None;
        };
        let size = sheet.drawing.size;
        if self.needs_fit {
            self.view
                .fit_rect([0.0, 0.0, size[0] as f32, size[1] as f32], 0.96);
            self.needs_fit = false;
        }
        if let Some(mut b) = self.focus.take() {
            // A box given in fractions of the sheet (from `focus_on`).
            if b.iter().all(|v| (0.0..=1.0).contains(v)) {
                let [w, h] = [size[0] as f32, size[1] as f32];
                b = [b[0] * w, b[1] * h, b[2] * w, b[3] * h];
            }
            self.view.fit_rect(b, 0.9);
        }
        // Zoom about the cursor, pan by dragging.
        if resp.hovered() {
            let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let k = zoom * (scroll * 0.0025).exp();
            if (k - 1.0).abs() > 1e-4 {
                if let Some(p) = resp.hover_pos() {
                    let (px, py) = (p.x - rect.min.x, p.y - rect.min.y);
                    self.view.tx = px - (px - self.view.tx) * k;
                    self.view.ty = py - (py - self.view.ty) * k;
                    self.view.scale *= k;
                }
            }
        }
        // With the Select tool, pressing on something drags it (with the
        // rest of the selection when it is selected), and pressing on the
        // empty sheet draws a selection box: left to right picks what is
        // wholly inside, right to left what it touches. The right or
        // middle button pans, and so does the left with the other tools.
        let primary = resp.drag_started_by(egui::PointerButton::Primary);
        if primary && self.tool == SchTool::Select && !self.floating {
            let origin = ui.input(|i| i.pointer.press_origin());
            if let Some(o) = origin {
                let b = self.view.to_board(o);
                let p = [b[0] as f64, b[1] as f64];
                let tol = (5.0 / self.view.scale as f64).max(8.0);
                let hit = hit_sel(&sheet.drawing, &self.slots[cur].boxes, p, tol);
                let ctrl = ui.input(|i| i.modifiers.command);
                self.drag_keeps = self.move_breaks == ctrl;
                // A wire on its own drags by the segment (or corner) taken
                // hold of, the rest of the wiring staying connected.
                // So do a bus and a signal harness.
                let lone_line = [
                    (None, hit.wires.first()),
                    (Some(ThickLine::Bus), hit.buses.first()),
                    (Some(ThickLine::Signal), hit.signal_harnesses.first()),
                ]
                .into_iter()
                .find_map(|(of, i)| Some((of, *i?)))
                .filter(|_| hit.len() == 1 && (self.sel.len() < 2 || self.sel == hit));
                // The one selected shape reshapes by its handles.
                let handle = match (self.sel.shapes.as_slice(), self.sel.len()) {
                    (&[i], 1) => sheet.drawing.shapes.get(i).and_then(|s| {
                        trace_core::sch_graphic::handles(&s.geom)
                            .iter()
                            .position(|q| (q[0] - p[0]).hypot(q[1] - p[1]) < tol * 1.5)
                            .map(|k| (i, k, s.geom.clone()))
                    }),
                    _ => None,
                };
                if handle.is_some() {
                    self.handle_drag = handle;
                    self.undo.push(vec![(cur, sheet.clone())]);
                    self.redo.clear();
                    self.drag = Some(snap(p, GRID));
                    self.sel_net = None;
                } else if hit.is_empty() {
                    self.boxing = Some(p);
                } else if let Some((thick, line)) = lone_line {
                    let pts = match thick {
                        None => &sheet.drawing.wires[line],
                        Some(of) => &sheet.drawing.thick_lines(of)[line],
                    };
                    let corner = pts
                        .iter()
                        .position(|q| (q[0] - p[0]).hypot(q[1] - p[1]) < tol * 1.5);
                    let seg = pts
                        .windows(2)
                        .enumerate()
                        .min_by(|a, b| {
                            seg_dist(p, a.1[0], a.1[1]).total_cmp(&seg_dist(p, b.1[0], b.1[1]))
                        })
                        .map(|(k, _)| k)
                        .unwrap_or(0);
                    set_sel!(self, hit);
                    self.undo.push(vec![(cur, sheet.clone())]);
                    self.redo.clear();
                    self.wire_drag = Some(LineDrag {
                        thick,
                        line,
                        k: corner.unwrap_or(seg),
                        corner: corner.is_some(),
                        from: snap(p, GRID),
                    });
                    self.drag = Some(snap(p, GRID));
                    self.sel_net = None;
                } else {
                    if !self.sel.holds(&hit) {
                        set_sel!(self, hit);
                    }
                    self.undo.push(vec![(cur, sheet.clone())]);
                    self.redo.clear();
                    self.drag = Some(snap(p, GRID));
                    self.sel_net = None;
                }
            }
        }
        let pan = resp.dragged_by(egui::PointerButton::Secondary)
            || resp.dragged_by(egui::PointerButton::Middle)
            || (resp.dragged_by(egui::PointerButton::Primary)
                && self.drag.is_none()
                && self.boxing.is_none()
                && self.tool != SchTool::Select);
        if pan {
            let d = resp.drag_delta();
            self.view.tx += d.x;
            self.view.ty += d.y;
        }
        if !resp.dragged() && !resp.drag_started() && !self.floating {
            self.drag = None;
            self.wire_drag = None;
            self.handle_drag = None;
        }
        let (ctrl_f, f3, shift_f3) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::F),
                i.consume_key(egui::Modifiers::NONE, egui::Key::F3),
                i.consume_key(egui::Modifiers::SHIFT, egui::Key::F3),
            )
        });
        if ctrl_f {
            self.find.show_box();
        }
        let mut find_go = None;
        if f3 || shift_f3 {
            find_go = self.find.step(if shift_f3 { -1 } else { 1 });
        }
        if ui.input(|i| i.key_pressed(egui::Key::F) && i.modifiers.is_none())
            && !ui.ctx().wants_keyboard_input()
        {
            self.needs_fit = true;
        }
        let view = self.view;
        let vis = view.visible();
        let ctx = ui.ctx().clone();
        let paper = Rect::from_two_pos(
            view.to_screen(0.0, 0.0),
            view.to_screen(size[0] as f32, size[1] as f32),
        );
        // The sheet lies on the desk with a soft shadow under it.
        for (k, a) in [(18.0, 16u8), (11.0, 26), (6.0, 38), (2.5, 55)] {
            painter.rect_filled(
                paper
                    .translate(egui::vec2(k * 0.45, k * 0.7))
                    .expand(k * 0.5),
                k,
                Color32::from_black_alpha(a),
            );
        }
        painter.rect_filled(paper, 0.0, rgb(sheet.drawing.paper));
        paint_grid(&painter, view, paper, size, rgb(sheet.drawing.paper));
        // Pictures next, under the drawing.
        for (ii, im) in sheet.drawing.images.iter().enumerate() {
            let tex = self.textures.entry((cur, ii)).or_insert_with(|| {
                let img = image::load_from_memory(&im.data).ok()?.to_rgba8();
                let (w, h) = img.dimensions();
                let ci = egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    img.as_raw(),
                );
                Some(ctx.load_texture(
                    format!("sheet-{cur}-{ii}"),
                    ci,
                    egui::TextureOptions::LINEAR,
                ))
            });
            let a = view.to_screen(im.min[0] as f32, im.max[1] as f32);
            let b = view.to_screen(im.max[0] as f32, im.min[1] as f32);
            let mut r = Rect::from_two_pos(a, b);
            if let Some(t) = tex {
                if im.keep_aspect {
                    let [tw, th] = t.size().map(|v| v as f32);
                    let k = (r.width() / tw).min(r.height() / th);
                    r = Rect::from_center_size(r.center(), egui::vec2(tw * k, th * k));
                }
                painter.image(
                    t.id(),
                    r,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
        let d = &sheet.drawing;
        let slot = &self.slots[cur];
        let mut shapes: Vec<Shape> = Vec::new();
        let hl = self.highlight.get(cur).cloned().unwrap_or_default();
        let sel_net = self.sel_net;
        // Highlighted nets: a wide glow under their wires and pins.
        let net_of_wire: HashMap<u32, usize> = d
            .nets
            .iter()
            .enumerate()
            .flat_map(|(ni, n)| n.wires.iter().map(move |&w| (w, ni)))
            .collect();
        let lit = |ni: usize| hl.contains(&ni) || sel_net == Some(ni);
        let glow = Stroke::new((45.0 * view.scale).max(6.0), HIGHLIGHT.gamma_multiply(0.55));
        for (ni, n) in d.nets.iter().enumerate() {
            if !lit(ni) {
                continue;
            }
            for &w in &n.wires {
                let pts: Vec<Pos2> = d.wires[w as usize]
                    .iter()
                    .map(|p| view.to_screen(p[0] as f32, p[1] as f32))
                    .collect();
                shapes.push(Shape::line(pts, glow));
            }
            for &p in &n.pins {
                let pin = &d.pins[p as usize];
                shapes.push(Shape::line_segment(
                    [
                        view.to_screen(pin.at[0] as f32, pin.at[1] as f32),
                        view.to_screen(pin.base[0] as f32, pin.base[1] as f32),
                    ],
                    glow,
                ));
            }
        }
        for p in self.sel.parts.iter().filter_map(|&i| d.parts.get(i)) {
            let r = Rect::from_two_pos(
                view.to_screen(p.min[0] as f32 - 30.0, p.min[1] as f32 - 30.0),
                view.to_screen(p.max[0] as f32 + 30.0, p.max[1] as f32 + 30.0),
            );
            shapes.push(Shape::rect_filled(r, 2.0, HIGHLIGHT.gamma_multiply(0.25)));
        }
        // A selected power port's symbol.
        for &t in &self.sel.tags {
            let mut b: Option<[f32; 4]> = None;
            for (si, sh) in d.shapes.iter().enumerate() {
                if sh.tag == Some(t as u32) {
                    let x = slot.boxes[si];
                    b = Some(b.map_or(x, |o| {
                        [
                            o[0].min(x[0]),
                            o[1].min(x[1]),
                            o[2].max(x[2]),
                            o[3].max(x[3]),
                        ]
                    }));
                }
            }
            if let Some(x) = b {
                let r = Rect::from_two_pos(
                    view.to_screen(x[0] - 20.0, x[1] - 20.0),
                    view.to_screen(x[2] + 20.0, x[3] + 20.0),
                );
                shapes.push(Shape::rect_filled(r, 2.0, HIGHLIGHT.gamma_multiply(0.25)));
            }
        }
        let px = |w: f64| ((w as f32) * view.scale).max(1.0);
        // Filled part bodies cast a small shadow, painted under everything.
        let mut shadows: Vec<Shape> = Vec::new();
        let lift = (30.0 * view.scale).clamp(1.5, 6.0);
        let shade = Color32::from_black_alpha(40);
        // Buses, harnesses and their kin are drawn from their lists.
        let (xs, xt) = d.bus_harness_graphics();
        let all_shapes = d
            .shapes
            .iter()
            .enumerate()
            .map(|(i, s)| (slot.boxes.get(i).copied(), s))
            .chain(xs.iter().map(|s| (None, s)));
        for (bx, sh) in all_shapes {
            let bx = bx.unwrap_or_else(|| shape_box(&sh.geom, sh.width));
            if !overlaps(bx, vis) {
                continue;
            }
            let mut stroke = sh
                .stroke
                .map(|c| Stroke::new(px(sh.width), rgb(c)))
                .unwrap_or(Stroke::NONE);
            if let Some(w) = sh.wire {
                if net_of_wire.get(&w).is_some_and(|&ni| lit(ni)) {
                    stroke.color = HIGHLIGHT;
                }
            }
            let fill = sh.fill.map(rgb);
            let to = |p: &[f64; 2]| view.to_screen(p[0] as f32, p[1] as f32);
            // Part bodies, and boxes such as notes and sheet symbols.
            let body =
                fill.is_some() && (sh.part.is_some() || matches!(sh.geom, SchGeom::Rect { .. }));
            match &sh.geom {
                SchGeom::Line(v) => {
                    let pts: Vec<Pos2> = v.iter().map(to).collect();
                    if sh.dashed {
                        shapes.extend(Shape::dashed_line(
                            &pts,
                            stroke,
                            (40.0 * view.scale).max(3.0),
                            (25.0 * view.scale).max(2.0),
                        ));
                    } else {
                        // Wires end and turn round, as a pen draws them.
                        if sh.wire.is_some() && stroke.width >= 2.5 {
                            for &p in &pts {
                                shapes.push(Shape::circle_filled(
                                    p,
                                    stroke.width * 0.5,
                                    stroke.color,
                                ));
                            }
                        }
                        shapes.push(Shape::line(pts, stroke));
                    }
                }
                SchGeom::Poly(v) => {
                    let pts: Vec<Pos2> = v.iter().map(to).collect();
                    if let Some(f) = fill {
                        let mut mesh = egui::epaint::Mesh::default();
                        for &p in &pts {
                            mesh.colored_vertex(p, f);
                        }
                        for t in triangulate(&pts) {
                            mesh.add_triangle(t[0] as u32, t[1] as u32, t[2] as u32);
                        }
                        if body {
                            let mut m = mesh.clone();
                            m.vertices.iter_mut().for_each(|v| {
                                v.pos += egui::vec2(lift, lift);
                                v.color = shade;
                            });
                            shadows.push(Shape::mesh(m));
                        }
                        shapes.push(Shape::mesh(mesh));
                        // A mesh has hard edges; a hairline smooths them.
                        if stroke == Stroke::NONE {
                            shapes.push(Shape::closed_line(pts.clone(), Stroke::new(1.0_f32, f)));
                        }
                    }
                    if sh.dashed {
                        let mut closed = pts.clone();
                        closed.push(pts[0]);
                        shapes.extend(Shape::dashed_line(
                            &closed,
                            stroke,
                            (40.0 * view.scale).max(3.0),
                            (25.0 * view.scale).max(2.0),
                        ));
                    } else if stroke != Stroke::NONE {
                        shapes.push(Shape::closed_line(pts, stroke));
                    }
                }
                SchGeom::Rect { min, max, r } => {
                    let rr = Rect::from_two_pos(to(min), to(max));
                    let round = (r[0].max(r[1]) as f32 * view.scale).min(rr.height() / 2.0);
                    if let Some(f) = fill {
                        if body {
                            shadows.push(Shape::rect_filled(
                                rr.translate(egui::vec2(lift, lift)),
                                round,
                                shade,
                            ));
                        }
                        shapes.push(Shape::rect_filled(rr, round, f));
                    }
                    if stroke != Stroke::NONE {
                        shapes.push(Shape::rect_stroke(rr, round, stroke));
                    }
                }
                SchGeom::Arc { c, r, start, end }
                    if end - start >= 359.99 && (r[0] - r[1]).abs() < 1e-6 =>
                {
                    // A circle: smooth, and a junction dot never vanishes.
                    let mut rad = r[0] as f32 * view.scale;
                    if fill.is_some() && sh.part.is_none() && sh.wire.is_none() && sh.tag.is_none()
                    {
                        rad = rad.max(1.6);
                    }
                    if let Some(f) = fill {
                        shapes.push(Shape::circle_filled(to(c), rad, f));
                    }
                    if stroke != Stroke::NONE {
                        shapes.push(Shape::circle_stroke(to(c), rad, stroke));
                    }
                }
                SchGeom::Arc { c, r, start, end } => {
                    let full = end - start >= 359.99;
                    let pts: Vec<Pos2> = arc_points(*c, *r, *start, *end).iter().map(to).collect();
                    if let Some(f) = fill {
                        let mut fan = pts.clone();
                        if !full {
                            fan.insert(0, to(c));
                        }
                        let mut mesh = egui::epaint::Mesh::default();
                        let center = to(c);
                        mesh.colored_vertex(center, f);
                        for &p in &fan {
                            mesh.colored_vertex(p, f);
                        }
                        for i in 1..fan.len() as u32 {
                            mesh.add_triangle(0, i, i + 1);
                        }
                        mesh.indices.truncate(mesh.indices.len().saturating_sub(3));
                        shapes.push(Shape::mesh(mesh));
                    }
                    if stroke != Stroke::NONE {
                        if full {
                            shapes.push(Shape::closed_line(pts, stroke));
                        } else {
                            shapes.push(Shape::line(pts, stroke));
                        }
                    }
                }
            }
        }
        // Junction dots Altium draws without storing them, in the wire colour.
        let dot = (20.0 * view.scale).max(1.6);
        let wire_c: HashMap<u32, Color32> = d
            .shapes
            .iter()
            .filter_map(|sh| Some((sh.wire?, rgb(sh.stroke?))))
            .collect();
        for p in &slot.auto.1 {
            let at = view.to_screen(p[0] as f32, p[1] as f32);
            if !rect.expand(dot).contains(at) {
                continue;
            }
            // The colour of a wire ending here, lit with its net.
            let near = |q: &Pt| (q[0] - p[0]).hypot(q[1] - p[1]) < 1.0;
            let w = d
                .wires
                .iter()
                .position(|w| w.first().is_some_and(near) || w.last().is_some_and(near));
            let c = match w {
                Some(w) if net_of_wire.get(&(w as u32)).is_some_and(|&ni| lit(ni)) => HIGHLIGHT,
                Some(w) => wire_c.get(&(w as u32)).copied().unwrap_or(rgb(WIRE_COLOR)),
                None => rgb(WIRE_COLOR),
            };
            shapes.push(Shape::circle_filled(at, dot, c));
        }
        // Text; too small to read, it shows as a faint stroke where it lies.
        for t in d.texts.iter().chain(xt.iter()) {
            let size = t.size as f32 * view.scale;
            if size < 1.2 {
                continue;
            }
            let reach = (t.size * (t.text.len() as f64 + 2.0)) as f32;
            let (ax, ay) = (t.at[0] as f32, t.at[1] as f32);
            if !overlaps([ax - reach, ay - reach, ax + reach, ay + reach], vis) {
                continue;
            }
            if size < 3.5 {
                let w = size * 0.55 * t.text.chars().count() as f32;
                let h = size * 0.7;
                let fx = [0.0, 0.5, 1.0][(t.just % 3) as usize];
                let fy = [1.0, 0.5, 0.0][(t.just / 3).min(2) as usize];
                let rr = Rect::from_min_size(Pos2::new(-w * fx, -h * fy), egui::vec2(w, h));
                let angle = -(t.rot as f32) * std::f32::consts::FRAC_PI_2;
                let (sn, cs) = angle.sin_cos();
                let anchor = view.to_screen(ax, ay);
                let turn = |p: Pos2| anchor + egui::vec2(p.x * cs - p.y * sn, p.x * sn + p.y * cs);
                let mid = rr.center().y;
                shapes.push(Shape::line_segment(
                    [
                        turn(Pos2::new(rr.min.x, mid)),
                        turn(Pos2::new(rr.max.x, mid)),
                    ],
                    Stroke::new(h * 0.55, rgb(t.color).gamma_multiply(0.3)),
                ));
                continue;
            }
            let font = FontId::proportional(size * 0.92);
            let wrap = t.wrap.map_or(f32::INFINITY, |w| w as f32 * view.scale);
            let galley = painter.layout_job(egui::text::LayoutJob {
                wrap: egui::text::TextWrapping::wrap_at_width(wrap),
                ..egui::text::LayoutJob::single_section(
                    t.text.clone(),
                    egui::TextFormat {
                        italics: t.italic,
                        ..egui::TextFormat::simple(font, rgb(t.color))
                    },
                )
            });
            let (w, h) = (galley.size().x, galley.size().y);
            let fx = [0.0, 0.5, 1.0][(t.just % 3) as usize];
            let fy = [1.0, 0.5, 0.0][(t.just / 3).min(2) as usize];
            let (ox, oy) = (-w * fx, -h * fy);
            let angle = -(t.rot as f32) * std::f32::consts::FRAC_PI_2;
            let (s, c) = angle.sin_cos();
            let anchor = view.to_screen(ax, ay);
            let pos = anchor + egui::vec2(ox * c - oy * s, ox * s + oy * c);
            // No bold face is loaded: the text drawn again a hair aside.
            if t.bold {
                let d = size * 0.035;
                shapes.push(Shape::Text(
                    egui::epaint::TextShape::new(
                        pos + egui::vec2(d * c, d * s),
                        galley.clone(),
                        rgb(t.color),
                    )
                    .with_angle(angle),
                ));
            }
            shapes.push(Shape::Text(
                egui::epaint::TextShape::new(pos, galley, rgb(t.color)).with_angle(angle),
            ));
        }
        painter.extend(shadows);
        painter.extend(shapes);

        // Selected wire and label, the wire being drawn.
        let sel_stroke = Stroke::new((30.0 * view.scale).max(4.0), HIGHLIGHT.gamma_multiply(0.5));
        for w in self.sel.wires.iter().filter_map(|&w| d.wires.get(w)) {
            let pts: Vec<Pos2> = w
                .iter()
                .map(|p| view.to_screen(p[0] as f32, p[1] as f32))
                .collect();
            painter.add(Shape::line(pts, sel_stroke));
        }
        let ring = |a: &[f64; 2]| {
            painter.circle_stroke(
                view.to_screen(a[0] as f32, a[1] as f32),
                (40.0 * view.scale).max(6.0),
                sel_stroke,
            );
        };
        for t in self.sel.tags.iter().filter_map(|&t| d.tags.get(t)) {
            t.at.iter().for_each(ring);
        }
        self.sel
            .junctions
            .iter()
            .filter_map(|&j| d.junctions.get(j))
            .for_each(ring);
        self.sel
            .no_erc
            .iter()
            .filter_map(|&j| d.no_erc.get(j))
            .for_each(ring);
        let sel_line = |pts: &[[f64; 2]]| {
            let pts: Vec<Pos2> = pts
                .iter()
                .map(|p| view.to_screen(p[0] as f32, p[1] as f32))
                .collect();
            painter.add(Shape::line(pts, sel_stroke));
        };
        for b in self.sel.buses.iter().filter_map(|&b| d.buses.get(b)) {
            sel_line(b);
        }
        for l in self.sel.links.iter().filter_map(|&l| d.links.get(l)) {
            let (a, b) = (l.min, l.max);
            sel_line(&[a, [b[0], a[1]], b, [a[0], b[1]], a]);
        }
        let square = |h: Pt| {
            let at = view.to_screen(h[0] as f32, h[1] as f32);
            let r = Rect::from_center_size(at, egui::vec2(8.0, 8.0));
            painter.rect(r, 0.0, Color32::WHITE, Stroke::new(1.5_f32, HIGHLIGHT));
        };
        for g in self.sel.shapes.iter().filter_map(|&i| d.shapes.get(i)) {
            let mut pts = trace_core::sch_select::geom_points(&g.geom);
            if let (SchGeom::Poly(_), Some(&p)) = (&g.geom, pts.first()) {
                pts.push(p);
            }
            sel_line(&pts);
            if self.sel.len() == 1 {
                trace_core::sch_graphic::handles(&g.geom)
                    .into_iter()
                    .for_each(square);
            }
        }
        for t in self.sel.texts.iter().filter_map(|&i| d.texts.get(i)) {
            let (a, b) = trace_core::sch_select::text_box(t);
            sel_line(&[a, [b[0], a[1]], b, [a[0], b[1]], a]);
        }
        for e in self
            .sel
            .bus_entries
            .iter()
            .filter_map(|&b| d.bus_entries.get(b))
        {
            sel_line(e);
        }
        for b in self
            .sel
            .signal_harnesses
            .iter()
            .filter_map(|&b| d.signal_harnesses.get(b))
        {
            sel_line(b);
        }
        for h in self
            .sel
            .harnesses
            .iter()
            .filter_map(|&h| d.harnesses.get(h))
        {
            let r = Rect::from_two_pos(
                view.to_screen(h.min[0] as f32 - 30.0, h.min[1] as f32 - 30.0),
                view.to_screen(h.max[0] as f32 + 30.0, h.max[1] as f32 + 30.0),
            );
            painter.rect_filled(r, 2.0, HIGHLIGHT.gamma_multiply(0.25));
        }
        if self.sel.len() == 1 {
            let bus = self.sel.buses.first().and_then(|&b| d.buses.get(b));
            let signal = self.sel.signal_harnesses.first();
            let signal = signal.and_then(|&b| d.signal_harnesses.get(b));
            for &p in bus.or(signal).into_iter().flatten() {
                square(p);
            }
        }
        // The selection box being drawn.
        if let (Some(a), Some(b)) = (
            self.boxing,
            resp.hover_pos().or(ui.input(|i| i.pointer.latest_pos())),
        ) {
            let pa = view.to_screen(a[0] as f32, a[1] as f32);
            let r = Rect::from_two_pos(pa, b);
            let touching = b.x < pa.x;
            let c = if touching {
                Color32::from_rgb(90, 200, 120)
            } else {
                Color32::from_rgb(90, 150, 255)
            };
            painter.rect_filled(r, 0.0, c.gamma_multiply(0.12));
            if touching {
                let pts = [
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                    r.left_top(),
                ];
                painter.extend(Shape::dashed_line(&pts, Stroke::new(1.0_f32, c), 6.0, 4.0));
            } else {
                painter.rect_stroke(r, 0.0, Stroke::new(1.0_f32, c));
            }
        }
        let pointer = resp.hover_pos().map(|p| view.to_board(p));
        // Pin ends and wire ends close to the pointer win over the grid, so a
        // wire lands on them even when they sit off the grid.
        let catch = (10.0 / view.scale as f64).max(1.0);
        let snapped = pointer.map(|p| {
            let p = [p[0] as f64, p[1] as f64];
            d.pins
                .iter()
                .map(|pin| pin.at)
                .chain(d.wires.iter().flat_map(|w| [w[0], w[w.len() - 1]]))
                .chain(d.harnesses.iter().flat_map(|h| {
                    h.entries
                        .iter()
                        .map(|e| h.entry_at(e))
                        .chain([h.bundle_at()])
                        .collect::<Vec<_>>()
                }))
                .chain(
                    d.signal_harnesses
                        .iter()
                        .flat_map(|w| [w[0], w[w.len() - 1]]),
                )
                .chain(d.bus_entries.iter().flat_map(|e| [e[0], e[1]]))
                .map(|q| (q, (q[0] - p[0]).hypot(q[1] - p[1])))
                .filter(|(_, dist)| *dist < catch)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(q, _)| q)
                .or_else(|| {
                    if matches!(self.tool, SchTool::BusEntry | SchTool::Bus | SchTool::Label) {
                        on_line_near(&d.buses, p, catch.max(30.0))
                    } else {
                        None
                    }
                })
                .or_else(|| on_wire_near(d, p, catch))
                .or_else(|| on_line_near(&d.signal_harnesses, p, catch))
                // On a pin's line: its free end, where things connect.
                .or_else(|| {
                    d.pins
                        .iter()
                        .find(|pin| seg_dist(p, pin.at, pin.base) < catch)
                        .map(|pin| pin.at)
                })
                .unwrap_or_else(|| snap(p, GRID))
        });
        let on_pin = snapped.is_some_and(|c| d.pins.iter().any(|pin| pin.at == c));
        let wire_color = rgb(WIRE_COLOR);
        if matches!(
            self.tool,
            SchTool::Wire | SchTool::Bus | SchTool::SignalHarness
        ) {
            let (w, col) = match self.tool {
                SchTool::Bus => (30.0, wire_color),
                SchTool::SignalHarness => (40.0, rgb(HARNESS_LINE)),
                _ => (10.0, wire_color),
            };
            if let (Some(&last), Some(c)) = (self.wire_pts.last(), snapped) {
                let mut pts = self.wire_pts.clone();
                pts.push([c[0], last[1]]);
                pts.push(c);
                let pts: Vec<Pos2> = pts
                    .iter()
                    .map(|p| view.to_screen(p[0] as f32, p[1] as f32))
                    .collect();
                painter.add(Shape::line(pts, Stroke::new(px(w).max(2.0), col)));
            }
        }
        if matches!(
            self.tool,
            SchTool::Line | SchTool::Rect | SchTool::Ellipse | SchTool::SheetSymbol
        ) {
            if let (Some(&last), Some(c)) = (self.wire_pts.last(), snapped) {
                let geom = if self.tool == SchTool::Line {
                    let mut pts = self.wire_pts.clone();
                    if c != last {
                        pts.push(c);
                    }
                    SchGeom::Line(pts)
                } else {
                    two_click_geom(self.tool, self.wire_pts[0], c)
                };
                let g = Drawing {
                    shapes: vec![trace_core::schematic::SchShape {
                        geom,
                        width: 10.0,
                        stroke: Some([0, 0, 255]),
                        fill: None,
                        dashed: false,
                        part: None,
                        wire: None,
                        tag: None,
                    }],
                    ..Default::default()
                };
                paint_ghost(&painter, view, &g, Color32::from_rgb(90, 140, 255));
            }
        }
        if self.tool == SchTool::BusEntry {
            if let Some(c) = snapped {
                let (dx, dy) = [
                    (100.0, 100.0),
                    (-100.0, 100.0),
                    (-100.0, -100.0),
                    (100.0, -100.0),
                ][self.entry_turn as usize % 4];
                painter.line_segment(
                    [
                        view.to_screen(c[0] as f32, c[1] as f32),
                        view.to_screen((c[0] + dx) as f32, (c[1] + dy) as f32),
                    ],
                    Stroke::new(px(10.0).max(2.0), wire_color.gamma_multiply(0.7)),
                );
            }
        }
        if self.tool == SchTool::Harness {
            if let Some(c) = snapped {
                let names: Vec<String> = self
                    .harness_entries
                    .split([',', ';'])
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect();
                let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                let mut g = Drawing::default();
                g.harnesses.push(trace_core::Harness::new(
                    c,
                    &self.harness_kind,
                    &refs,
                    self.harness_left,
                ));
                let (sh, _) = g.bus_harness_graphics();
                paint_ghost(
                    &painter,
                    view,
                    &Drawing {
                        shapes: sh,
                        ..Default::default()
                    },
                    rgb(HARNESS_LINE),
                );
            }
        }
        if self.tool == SchTool::Port {
            if let Some(c) = snapped {
                let g = trace_altium::port_drawing(c, self.port_name.trim(), 500.0);
                paint_ghost(&painter, view, &g, rgb([128, 0, 0]));
            }
        }
        if self.tool == SchTool::Power {
            if let Some(c) = snapped {
                let g = trace_altium::power_port_drawing(
                    c,
                    &self.power_net,
                    self.power_style,
                    self.power_orient,
                );
                paint_ghost(&painter, view, &g, rgb([128, 0, 0]));
            }
        }
        if self.tool == SchTool::NoErc {
            if let Some(c) = snapped {
                let g = trace_core::sch_select::no_erc_drawing(c);
                paint_ghost(&painter, view, &g, Color32::RED);
            }
        }
        if self.tool != SchTool::Select {
            if let Some(c) = snapped {
                let at = view.to_screen(c[0] as f32, c[1] as f32);
                let r = 6.0;
                if on_pin {
                    painter.circle_stroke(at, 5.0, Stroke::new(1.5_f32, HIGHLIGHT));
                }
                painter.line_segment(
                    [at - egui::vec2(r, 0.0), at + egui::vec2(r, 0.0)],
                    Stroke::new(1.0_f32, wire_color),
                );
                painter.line_segment(
                    [at - egui::vec2(0.0, r), at + egui::vec2(0.0, r)],
                    Stroke::new(1.0_f32, wire_color),
                );
            }
        }

        // Hover and pick.
        if self.drag.is_none() {
            self.move_from = None;
        }
        self.hover = None;
        let mut pick = None;
        let mut act: Option<Act> = None;
        if let Some(p) = pointer {
            let p = [p[0] as f64, p[1] as f64];
            let tol = (5.0 / view.scale as f64).max(8.0);
            let hit_pin = d
                .pins
                .iter()
                .position(|pin| seg_dist(p, pin.at, pin.base) < tol);
            let hit_wire = d
                .wires
                .iter()
                .position(|w| w.windows(2).any(|s| seg_dist(p, s[0], s[1]) < tol));
            // A port is hit anywhere along its body, between its two ends.
            let hit_tag = d.tags.iter().position(|t| {
                t.at.iter()
                    .any(|&a| ((a[0] - p[0]).powi(2) + (a[1] - p[1]).powi(2)).sqrt() < tol * 2.0)
                    || (t.kind == TagKind::Port
                        && t.at.len() == 2
                        && seg_dist(p, t.at[0], t.at[1]) < tol * 2.0)
            });
            let net_of = |kind: u8, i: u32| {
                d.nets.iter().position(|n| match kind {
                    0 => n.pins.contains(&i),
                    1 => n.wires.contains(&i),
                    _ => n.tags.contains(&i),
                })
            };
            let hit_net = hit_pin
                .and_then(|i| net_of(0, i as u32))
                .or_else(|| hit_wire.and_then(|i| net_of(1, i as u32)))
                .or_else(|| hit_tag.and_then(|i| net_of(2, i as u32)));
            let hit_part = part_at(d, p);
            let hit_link = d.links.iter().position(|l| {
                p[0] >= l.min[0] && p[0] <= l.max[0] && p[1] >= l.min[1] && p[1] <= l.max[1]
            });
            let net_name = |ni: usize| -> String {
                d.nets[ni]
                    .name
                    .clone()
                    .unwrap_or_else(|| "unnamed net".into())
            };
            self.hover = if let Some(i) = hit_pin {
                let pin = &d.pins[i];
                Some(format!(
                    "Pin {}.{} {}{}",
                    d.parts[pin.part as usize].designator,
                    pin.number,
                    pin.name.replace('\\', ""),
                    hit_net
                        .map(|n| format!(" · {}", net_name(n)))
                        .unwrap_or_default()
                ))
            } else if let Some(t) =
                hit_tag.filter(|&t| matches!(d.tags[t].kind, TagKind::Port | TagKind::SheetEntry))
            {
                Some(format!(
                    "{} {} (double-click for the other end)",
                    if d.tags[t].kind == TagKind::Port {
                        "Port"
                    } else {
                        "Sheet entry"
                    },
                    d.tags[t].text
                ))
            } else if let Some(n) = hit_net {
                Some(format!("Net {}", net_name(n)))
            } else if let Some(i) = hit_link {
                Some(format!("Sheet {} (double-click to open)", d.links[i].file))
            } else {
                hit_part.map(|i| {
                    let q = &d.parts[i];
                    let s = &sheet.symbols[q.symbol];
                    format!(
                        "{} {}",
                        q.designator,
                        s.value.clone().unwrap_or_else(|| s.library_ref.clone())
                    )
                })
            };
            let c = snapped.unwrap_or_else(|| snap(p, GRID));
            match self.tool {
                SchTool::Wire => {
                    // Ending on a pin or another wire finishes the wire.
                    let joins = d.pins.iter().any(|pin| pin.at == c)
                        || d.wires
                            .iter()
                            .any(|w| w.windows(2).any(|s| seg_dist(c, s[0], s[1]) < 0.6));
                    if resp.double_clicked() {
                        if self.wire_pts.len() >= 2 {
                            act = Some(Act::Wire(std::mem::take(&mut self.wire_pts)));
                        }
                    } else if resp.clicked() {
                        match self.wire_pts.last().copied() {
                            None => self.wire_pts.push(c),
                            Some(last) => {
                                let corner = [c[0], last[1]];
                                if corner != last && corner != c {
                                    self.wire_pts.push(corner);
                                }
                                if c != last {
                                    self.wire_pts.push(c);
                                }
                                if joins && self.wire_pts.len() >= 2 {
                                    act = Some(Act::Wire(std::mem::take(&mut self.wire_pts)));
                                }
                            }
                        }
                    }
                }
                SchTool::Bus | SchTool::SignalHarness => {
                    if resp.double_clicked() {
                        if self.wire_pts.len() >= 2 {
                            let pts = std::mem::take(&mut self.wire_pts);
                            act = Some(if self.tool == SchTool::Bus {
                                Act::Bus(pts)
                            } else {
                                Act::SignalHarness(pts)
                            });
                        }
                    } else if resp.clicked() {
                        match self.wire_pts.last().copied() {
                            None => self.wire_pts.push(c),
                            Some(last) => {
                                let corner = [c[0], last[1]];
                                if corner != last && corner != c {
                                    self.wire_pts.push(corner);
                                }
                                if c != last {
                                    self.wire_pts.push(c);
                                }
                            }
                        }
                    }
                }
                SchTool::BusEntry => {
                    if resp.clicked() {
                        let on_bus = d
                            .buses
                            .iter()
                            .any(|b| b.windows(2).any(|s| seg_dist(c, s[0], s[1]) < 0.6));
                        if on_bus {
                            act = Some(Act::BusEntry(c));
                        } else {
                            self.note = Some("Click on a bus to place an entry.".into());
                        }
                    }
                }
                SchTool::Harness => {
                    if resp.clicked() {
                        act = Some(Act::Harness(c));
                    }
                }
                SchTool::Port => {
                    if resp.clicked() {
                        act = Some(Act::Port(c));
                    }
                }
                SchTool::Text => {
                    if resp.clicked() {
                        self.text_at = Some(c);
                        self.label_text.clear();
                    }
                }
                SchTool::Line => {
                    if resp.double_clicked() {
                        if self.wire_pts.len() >= 2 {
                            let pts = std::mem::take(&mut self.wire_pts);
                            act = Some(Act::Graphic(SchGeom::Line(pts)));
                        }
                    } else if resp.clicked() && self.wire_pts.last() != Some(&c) {
                        self.wire_pts.push(c);
                    }
                }
                SchTool::Rect | SchTool::Ellipse | SchTool::SheetSymbol => {
                    if resp.clicked() {
                        match self.wire_pts.first().copied() {
                            None => self.wire_pts.push(c),
                            Some(a) if a != c => {
                                self.wire_pts.clear();
                                act = Some(if self.tool == SchTool::SheetSymbol {
                                    Act::SheetSymbol(a, c)
                                } else {
                                    Act::Graphic(two_click_geom(self.tool, a, c))
                                });
                            }
                            _ => {}
                        }
                    }
                }
                SchTool::Label => {
                    if resp.clicked() {
                        self.label_at = Some(c);
                        self.label_text.clear();
                    }
                }
                SchTool::Directive => {
                    if resp.clicked() {
                        self.directive_at = Some(c);
                    }
                }
                SchTool::Power => {
                    if resp.clicked() {
                        act = Some(Act::Power(c));
                    }
                }
                SchTool::NoErc => {
                    if resp.clicked() {
                        act = Some(Act::NoErc(c));
                    }
                }
                SchTool::Select => {
                    if let Some((i, k, from)) = &self.handle_drag {
                        let g = snap(p, GRID);
                        if Some(g) != self.drag {
                            act = trace_core::sch_graphic::drag_handle(from, *k, g)
                                .map(|geom| Act::Reshape(*i, geom));
                            self.drag = Some(g);
                        }
                    } else if let Some(l) = self.wire_drag {
                        let g = snap(p, GRID);
                        if Some(g) != self.drag {
                            act = Some(Act::DragWire(l, [g[0] - l.from[0], g[1] - l.from[1]]));
                            self.drag = Some(g);
                        }
                    } else if let Some(last) = self.drag {
                        let g = snap(p, GRID);
                        if g != last {
                            act = Some(Act::Move([g[0] - last[0], g[1] - last[1]]));
                            self.drag = Some(g);
                        }
                    }
                    if self.boxing.is_some() && !resp.dragged() {
                        let a = self.boxing.take().unwrap_or(p);
                        let touching = p[0] < a[0];
                        let mut found = d.select_box(a, p, touching);
                        let (shift, ctrl) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
                        if shift || ctrl {
                            let mut all = self.sel.clone();
                            all.add(&found);
                            found = all;
                        }
                        let n = found.len();
                        set_sel!(self, found);
                        self.sel_net = None;
                        if n > 1 {
                            self.note = Some(format!(
                                "{n} selected: drag to move, Space turns, X / Y mirror, Delete, Ctrl+C copies."
                            ));
                        }
                    }
                    if self.floating {
                        if resp.clicked() || resp.drag_started() {
                            self.floating = false;
                            self.drag = None;
                            self.note = Some(
                                "Placed. Wire it up, then Update PCB adds it to the board.".into(),
                            );
                        }
                    } else if resp.double_clicked() {
                        // A sheet entry leads down to its port, a port up
                        // to its sheet entry, a sheet symbol into its sheet.
                        let hop = hit_tag
                            .filter(|&t| {
                                matches!(d.tags[t].kind, TagKind::Port | TagKind::SheetEntry)
                            })
                            .and_then(|t| self.other_end(cur, t));
                        if let Some((s, at)) = hop {
                            self.go_to(s, at);
                            return None;
                        }
                        if let Some(i) = hit_link {
                            let want = hier::sheet_key(&d.links[i].file);
                            let target = self
                                .slots
                                .iter()
                                .position(|s| hier::sheet_key(&s.name) == want);
                            if let Some(t) = target {
                                self.select_sheet(t);
                                return None;
                            }
                            self.note = Some(format!(
                                "{} is not in the project: Make it, in the symbol's properties, adds it.",
                                d.links[i].file
                            ));
                        }
                        // A drawn line, box or text opens its properties.
                        let hit = hit_sel(d, &slot.boxes, p, tol);
                        if hit.len() == 1 && hit.shapes.len() + hit.texts.len() == 1 {
                            set_sel!(self, hit);
                            self.sel_net = None;
                            self.graphic.open = true;
                        } else if hit.len() == 1 && hit.tags.len() == 1 {
                            // A label, power port or port: its name and look.
                            set_sel!(self, hit);
                            self.sel_net = None;
                            self.tag_open = true;
                        }
                    } else if resp.clicked()
                        && ui.input(|i| i.modifiers.shift || i.modifiers.command)
                    {
                        // Shift or Ctrl+click adds to the selection or takes away.
                        let hit = hit_sel(d, &slot.boxes, p, tol);
                        let mut all = self.sel.clone();
                        all.toggle(&hit);
                        set_sel!(self, all);
                        self.sel_net = None;
                    } else if resp.clicked() {
                        let hit = hit_sel(d, &slot.boxes, p, tol);
                        let nothing = hit.is_empty();
                        set_sel!(self, hit);
                        if let Some(n) = hit_net {
                            self.sel_net = Some(n);
                            self.sel_part = None;
                            if let Some(scene) = scene {
                                if let Some(bn) = self.board_net(cur, n, scene) {
                                    self.picked = Some(bn);
                                    pick = Some(Pick::BoardNet(bn));
                                }
                            }
                        } else if let Some(i) = hit_part {
                            set_sel!(self, SchSel::part(i));
                            self.sel_net = None;
                            let des = self.slots[cur].sheet.as_ref().unwrap().drawing.parts[i]
                                .designator
                                .clone();
                            pick = Some(Pick::Part(des));
                        } else {
                            self.sel_net = None;
                            if nothing {
                                set_sel!(self, SchSel::default());
                            }
                        }
                    }
                }
            }
        }

        // Keys, while the pointer is over the sheet and no text is typed.
        let typing = ui.ctx().wants_keyboard_input();
        if resp.hovered() && !typing && act.is_none() {
            let dup = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::D));
            if dup && self.tool == SchTool::Select {
                act = match self.sel_part {
                    Some(i) if self.sel.len() == 1 => Some(Act::CopyPart(i)),
                    _ if !self.sel.is_empty() => Some(Act::Duplicate),
                    _ => None,
                };
            }
            // Ctrl+C, X and V come as clipboard events on most systems.
            let (copy, cut, paste, all, mx, my, g) = ui.input_mut(|i| {
                let mut out = (false, false, false);
                i.events.retain(|e| match e {
                    egui::Event::Copy => {
                        out.0 = true;
                        false
                    }
                    egui::Event::Cut => {
                        out.1 = true;
                        false
                    }
                    egui::Event::Paste(_) => {
                        out.2 = true;
                        false
                    }
                    _ => true,
                });
                (
                    out.0 || i.consume_key(egui::Modifiers::COMMAND, egui::Key::C),
                    out.1 || i.consume_key(egui::Modifiers::COMMAND, egui::Key::X),
                    out.2 || i.consume_key(egui::Modifiers::COMMAND, egui::Key::V),
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::A),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::X),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Y),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::G),
                )
            });
            let has = !self.sel.is_empty();
            if copy && has {
                act = Some(Act::Copy);
            }
            if cut && has && !self.floating {
                act = Some(Act::Cut);
            }
            if paste && !self.floating {
                act = Some(Act::Paste);
            }
            if all && !self.floating {
                act = Some(Act::SelectAll);
            }
            if mx && has {
                act = Some(Act::Xf(XfKind::MirrorX));
            }
            if my && has {
                act = Some(Act::Xf(XfKind::MirrorY));
            }
            if g {
                self.tool = SchTool::Power;
                self.wire_pts.clear();
            }
            let (w, n, esc, space, del, undo, redo, save) = ui.input_mut(|i| {
                (
                    i.key_pressed(egui::Key::W),
                    i.key_pressed(egui::Key::N),
                    i.key_pressed(egui::Key::Escape),
                    i.key_pressed(egui::Key::Space),
                    i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z),
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)
                        || i.consume_key(
                            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                            egui::Key::Z,
                        ),
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::S),
                )
            });
            if w {
                self.tool = SchTool::Wire;
                self.wire_pts.clear();
            }
            if n {
                self.tool = SchTool::Label;
            }
            if ui.input(|i| i.key_pressed(egui::Key::B)) {
                self.tool = SchTool::Bus;
                self.wire_pts.clear();
            }
            if ui.input(|i| i.key_pressed(egui::Key::P)) {
                self.libs.open = true;
            }
            if esc && self.floating {
                act = Some(Act::CancelPlace);
            } else if esc && self.tool == SchTool::Select && self.boxing.is_none() {
                set_sel!(self, SchSel::default());
                self.sel_net = None;
            } else if esc {
                self.boxing = None;
                if self.wire_pts.len() >= 2 {
                    let pts = std::mem::take(&mut self.wire_pts);
                    act = Some(match self.tool {
                        SchTool::Bus => Act::Bus(pts),
                        SchTool::SignalHarness => Act::SignalHarness(pts),
                        SchTool::Line => Act::Graphic(SchGeom::Line(pts)),
                        _ => Act::Wire(pts),
                    });
                } else {
                    self.wire_pts.clear();
                    self.tool = SchTool::Select;
                }
            }
            if space {
                if self.tool == SchTool::BusEntry {
                    self.entry_turn = (self.entry_turn + 1) % 4;
                } else if self.tool == SchTool::Power {
                    self.power_orient = (self.power_orient + 1).rem_euclid(4);
                } else if !self.sel.is_empty() {
                    act = Some(Act::Xf(XfKind::Turn));
                }
            }
            if del && self.tool == SchTool::Select && !self.sel.is_empty() && !self.floating {
                act = Some(Act::Delete);
            }
            if undo {
                act = Some(Act::Undo);
            }
            if redo {
                act = Some(Act::Redo);
            }
            if save {
                act = Some(Act::Save);
            }
        }

        self.draw_erc(&painter, view);
        // Find Text: the hit being shown, and the window.
        self.find
            .paint(&painter, self.current, |x, y| view.to_screen(x, y));
        {
            let sheets: Vec<(String, Option<&Drawing>)> = self
                .slots
                .iter()
                .map(|s| (s.name.clone(), s.sheet.as_ref().map(|x| &x.drawing)))
                .collect();
            let current = self.current;
            let ctx = ui.ctx().clone();
            if let Some(crate::schfind::Go::To(h)) = self.find.window(&ctx, current, &sheets) {
                find_go = Some(h);
            }
        }
        if let Some(h) = find_go {
            self.select_sheet(h.sheet);
            // Frame it with some room round it.
            let (cx, cy) = ((h.b[0] + h.b[2]) / 2.0, (h.b[1] + h.b[3]) / 2.0);
            let w = (h.b[2] - h.b[0]).max(3000.0) / 2.0;
            let hh = (h.b[3] - h.b[1]).max(2000.0) / 2.0;
            self.focus_on([cx - w, cy - hh, cx + w, cy + hh]);
            self.pick_sel(match h.part {
                Some(p) => SchSel::part(p),
                None => SchSel::default(),
            });
            ui.ctx().request_repaint();
        }
        // The name for a new net label.
        if let Some(at) = self.label_at {
            let mut open = true;
            let mut done = false;
            egui::Window::new("Net label")
                .collapsible(false)
                .resizable(false)
                .open(&mut open)
                .fixed_pos(view.to_screen(at[0] as f32, at[1] as f32) + egui::vec2(16.0, 16.0))
                .show(ui.ctx(), |ui| {
                    let r = ui.text_edit_singleline(&mut self.label_text);
                    // Asked after reading the response: focusing first would
                    // hide the Enter that just let go of it.
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        done = true;
                    } else {
                        r.request_focus();
                    }
                    ui.label(
                        RichText::new("Enter places it, Esc cancels.")
                            .weak()
                            .small(),
                    );
                });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                open = false;
            }
            if done && !self.label_text.trim().is_empty() {
                act = Some(Act::Label(at, self.label_text.trim().to_string()));
                self.label_at = None;
            } else if !open {
                self.label_at = None;
            }
        }

        // The words of new free text.
        if let Some(at) = self.text_at {
            let mut open = true;
            let mut done = false;
            egui::Window::new("Text")
                .collapsible(false)
                .resizable(false)
                .open(&mut open)
                .fixed_pos(view.to_screen(at[0] as f32, at[1] as f32) + egui::vec2(16.0, 16.0))
                .show(ui.ctx(), |ui| {
                    let r = ui.text_edit_singleline(&mut self.label_text);
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        done = true;
                    } else {
                        r.request_focus();
                    }
                    ui.label(
                        RichText::new("Enter places it, Esc cancels.")
                            .weak()
                            .small(),
                    );
                });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                open = false;
            }
            if done && !self.label_text.trim().is_empty() {
                act = Some(Act::Text(at, self.label_text.trim().to_string()));
                self.text_at = None;
            } else if !open {
                self.text_at = None;
            }
        }

        // The class and rules of a new directive.
        if let Some(at) = self.directive_at {
            let mut open = true;
            let mut done = false;
            egui::Window::new("Directive")
                .collapsible(false)
                .resizable(false)
                .open(&mut open)
                .fixed_pos(view.to_screen(at[0] as f32, at[1] as f32) + egui::vec2(16.0, 16.0))
                .show(ui.ctx(), |ui| {
                    directive_fields(ui, &mut self.directive_fields);
                    if ui.button("Place").clicked() {
                        done = true;
                    }
                });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                open = false;
            }
            if done {
                let (class, params) = directive_params(&self.directive_fields, &[]);
                act = Some(Act::Directive(at, class, params));
                self.directive_at = None;
            } else if !open {
                self.directive_at = None;
            }
        }

        // Changes waiting to go to the board.
        if let Some(plan) = &self.eco {
            let mut open = true;
            let mut apply = false;
            let mut cancel = false;
            egui::Window::new("Update PCB from schematic")
                .collapsible(false)
                .default_width(460.0)
                .open(&mut open)
                .show(ui.ctx(), |ui| {
                    ui.label(match plan.changes.len() {
                        1 => "1 change:".to_string(),
                        n => format!("{n} changes:"),
                    });
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        for c in &plan.changes {
                            let text = c.describe();
                            match c {
                                Change::NotOnBoard { .. }
                                | Change::Removed { .. }
                                | Change::Split { .. } => {
                                    ui.label(RichText::new(text).color(Color32::from_rgb(240, 180, 90)))
                                }
                                Change::AddPart { .. } => {
                                    ui.label(RichText::new(text).color(Color32::from_rgb(120, 200, 120)))
                                }
                                _ => ui.label(text),
                            };
                        }
                    });
                    ui.separator();
                    ui.label(
                        RichText::new(
                            "Tracks and vias follow their pads to a new net; copper joining pads that now \
                             differ stays, and the DRC shows what to reroute.",
                        )
                        .weak()
                        .small(),
                    );
                    if plan.changes.iter().any(|c| matches!(c, Change::Removed { .. }))
                        && ui
                            .checkbox(&mut self.keep_removed, "Keep parts removed from the sheets on the board")
                            .changed()
                    {
                        self.eco_stale = true;
                    }
                    if plan.changes.iter().any(|c| matches!(c, Change::AddPart { .. })) {
                        ui.label(
                            RichText::new(
                                "New parts go to the right of the board with their nets: drag them into place.",
                            )
                            .weak()
                            .small(),
                        );
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!plan.edits.is_empty(), egui::Button::new("Apply to board"))
                            .clicked()
                        {
                            apply = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
            if apply {
                let edits = self.eco.take().map(|p| p.edits).unwrap_or_default();
                if !edits.is_empty() {
                    pick = Some(Pick::Eco(edits));
                    self.synced_now();
                    self.note = Some("Board updated. Ctrl+Z on the board takes it back.".into());
                }
            } else if !open || cancel {
                self.eco = None;
            }
        }

        // Make the edit, now the drawing is no longer borrowed.
        if act.is_none() {
            act = self.bar_act.take();
        }
        match act {
            Some(Act::Move(dv)) => {
                // One undo step covers the whole drag.
                let sel = self.sel.clone();
                let keep = self.drag_keeps || self.floating;
                // Worked again from the sheet as the drag (or its last
                // turn) found it: step by step, every step left a corner
                // in the wires that follow.
                if let Some(s) = self.slots.get_mut(cur).and_then(|s| s.sheet.as_mut()) {
                    let (start, by) = (self.move_from.take())
                        .unwrap_or_else(|| (Box::new(s.clone()), [0.0, 0.0]));
                    let by = [by[0] + dv[0], by[1] + dv[1]];
                    *s = (*start).clone();
                    s.drawing.xf_sel_mode(&sel, Xf::Shift(by), keep);
                    self.after_edit(cur);
                    self.move_from = Some((start, by));
                }
            }
            Some(Act::DragWire(l, dv)) => {
                // Worked again from the sheet as the drag found it, so a
                // leg added on the way is not added twice.
                let start = self
                    .undo
                    .last()
                    .and_then(|g| g.iter().find(|(i, _)| *i == cur))
                    .map(|(_, s)| s.clone());
                if let (Some(mut s), Some(slot)) = (start, self.slots.get_mut(cur)) {
                    let d = &mut s.drawing;
                    match (l.thick, l.corner) {
                        (None, true) => d.drag_vertex(l.line, l.k, dv),
                        (None, false) => d.drag_segment(l.line, l.k, dv),
                        (Some(of), true) => d.drag_thick_corner(of, l.line, l.k, dv),
                        (Some(of), false) => d.drag_thick_segment(of, l.line, l.k, dv),
                    }
                    slot.sheet = Some(s);
                }
                self.after_edit(cur);
            }
            Some(Act::Reshape(i, geom)) => {
                // Part of the undo step the drag began with.
                if let Some(s) = self
                    .slots
                    .get_mut(cur)
                    .and_then(|s| s.sheet.as_mut())
                    .and_then(|s| s.drawing.shapes.get_mut(i))
                {
                    s.geom = geom;
                }
                self.after_edit(cur);
            }
            Some(Act::Bus(pts)) => {
                self.edit(|s| {
                    s.drawing.add_bus(pts);
                });
            }
            Some(Act::SignalHarness(pts)) => {
                self.edit(|s| {
                    s.drawing.add_signal_harness(pts);
                });
            }
            Some(Act::BusEntry(at)) => {
                let (dx, dy) = [
                    (100.0, 100.0),
                    (-100.0, 100.0),
                    (-100.0, -100.0),
                    (100.0, -100.0),
                ][self.entry_turn as usize % 4];
                self.edit(|s| {
                    s.drawing.add_bus_entry(at, [at[0] + dx, at[1] + dy]);
                });
            }
            Some(Act::Harness(at)) => {
                let names: Vec<String> = self
                    .harness_entries
                    .split([',', ';'])
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect();
                let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                let h = trace_core::Harness::new(
                    at,
                    self.harness_kind.trim(),
                    &refs,
                    self.harness_left,
                );
                self.edit(|s| {
                    s.drawing.add_harness(h);
                });
                self.note = Some(
                    "Placed. Draw a signal harness from its open side to a port or sheet entry."
                        .into(),
                );
            }
            Some(Act::Port(at)) => {
                let name = self.port_name.trim().to_string();
                if !name.is_empty() {
                    let g = trace_altium::port_drawing(at, &name, 500.0);
                    self.edit(|s| {
                        s.drawing.add_drawn_tag(&g);
                    });
                }
            }
            Some(Act::Xf(kind)) => {
                let sel = self.sel.clone();
                let centre = self
                    .slots
                    .get(cur)
                    .and_then(|s| s.sheet.as_ref())
                    .and_then(|s| s.drawing.sel_centre(&sel));
                if let Some(c) = centre {
                    let xf = match kind {
                        XfKind::Turn => Xf::Turn(c),
                        XfKind::MirrorX => Xf::MirrorX(c[0]),
                        XfKind::MirrorY => Xf::MirrorY(c[1]),
                    };
                    if self.drag.is_some() {
                        // Part of the drag's undo step.
                        if let Some(s) = self.slots.get_mut(cur).and_then(|s| s.sheet.as_mut()) {
                            s.drawing.xf_sel(&sel, xf);
                        }
                        self.after_edit(cur);
                    } else {
                        self.edit(|s| s.drawing.xf_sel(&sel, xf));
                    }
                }
            }
            Some(Act::Delete) => {
                let sel = self.sel.clone();
                let n = sel.len();
                self.edit(|s| s.drawing.delete_sel(&sel));
                set_sel!(self, SchSel::default());
                if n > 1 {
                    self.note = Some(format!("Deleted {n} objects. Ctrl+Z puts them back."));
                }
            }
            Some(Act::CopyPart(i)) => self.copy_part(i, scene),
            Some(Act::Copy) | Some(Act::Cut) | Some(Act::Duplicate) => {
                let sel = self.sel.clone();
                let clip = self
                    .slots
                    .get(cur)
                    .and_then(|s| s.sheet.as_ref())
                    .map(|s| s.clip(&sel));
                if let Some(clip) = clip {
                    let n = sel.len();
                    self.clip = Some(clip);
                    match act {
                        Some(Act::Cut) => {
                            self.edit(|s| s.drawing.delete_sel(&sel));
                            set_sel!(self, SchSel::default());
                            self.note = Some(format!("Cut {n} objects: Ctrl+V pastes them."));
                        }
                        Some(Act::Duplicate) => {
                            let at = pointer
                                .map(|p| [p[0] as f64, p[1] as f64])
                                .unwrap_or([0.0, 0.0]);
                            self.paste(at, scene);
                        }
                        _ => {
                            self.note = Some(format!(
                                "Copied {n} objects: Ctrl+V pastes them here or on another sheet."
                            ));
                        }
                    }
                }
            }
            Some(Act::Paste) => {
                let at = pointer
                    .map(|p| [p[0] as f64, p[1] as f64])
                    .unwrap_or_else(|| {
                        let c = self.view.to_board(self.view.rect.center());
                        [c[0] as f64, c[1] as f64]
                    });
                self.paste(at, scene);
            }
            Some(Act::SelectAll) => {
                let all = self
                    .slots
                    .get(cur)
                    .and_then(|s| s.sheet.as_ref())
                    .map(|s| s.drawing.select_all())
                    .unwrap_or_default();
                set_sel!(self, all);
                self.tool = SchTool::Select;
            }
            Some(Act::Power(at)) => {
                if self.power_net.trim().is_empty() {
                    self.power_net = "GND".into();
                }
                let g = trace_altium::power_port_drawing(
                    at,
                    self.power_net.trim(),
                    self.power_style,
                    self.power_orient,
                );
                let mut made = None;
                self.edit(|s| made = s.drawing.add_drawn_tag(&g));
                if let Some(t) = made {
                    set_sel!(self, SchSel::tag(t));
                }
            }
            Some(Act::NoErc(at)) => {
                self.edit(|s| {
                    s.drawing.add_no_erc(at);
                });
            }
            Some(Act::Wire(pts)) => {
                self.edit(|s| {
                    s.drawing.add_wire(pts);
                });
            }
            Some(Act::Label(at, text)) => {
                self.edit(|s| {
                    s.drawing.add_label(at, &text);
                });
            }
            Some(Act::Directive(at, class, params)) => {
                self.edit(|s| {
                    s.drawing.add_directive(at, &class, &params);
                });
                self.note = Some(
                    "Directive placed. Update PCB makes its class and rules on the board.".into(),
                );
            }
            Some(Act::Text(at, text)) => {
                self.edit(|s| s.drawing.add_free_text(at, &text));
            }
            Some(Act::SheetSymbol(a, b)) => {
                if (a[0] - b[0]).abs() < 200.0 || (a[1] - b[1]).abs() < 200.0 {
                    self.note = Some("Too small for a sheet symbol: at least 200 mil.".into());
                } else {
                    self.place_symbol(a, b);
                }
            }
            Some(Act::Graphic(geom)) => {
                self.edit(|s| s.drawing.add_graphic(geom));
            }
            Some(Act::Align(how)) => {
                let sel = self.sel.clone();
                self.edit(|s| s.drawing.align_sel(&sel, how));
            }

            Some(Act::CancelPlace) => {
                self.floating = false;
                self.drag = None;
                self.step(true);
                self.redo.pop();
                self.sel_part = None;
                self.note = Some("Placing cancelled.".into());
            }
            Some(Act::Undo) => self.step(true),
            Some(Act::Redo) => self.step(false),
            Some(Act::Save) => {
                pick = Some(match self.save() {
                    Ok(p) => Pick::Message(format!("Saved {}", p.display()), false),
                    Err(e) => Pick::Message(e, true),
                });
            }
            None => {}
        }
        if let Some(at) = self.libs.window(ui.ctx()) {
            self.start_place(at, scene);
        }
        if let Some((path, name)) = self.libs.edit_request.take() {
            if let Err(e) = self.symedit.open_path(&path, Some(&name)) {
                self.note = Some(format!("Could not open {}: {e}", path.display()));
            }
        }
        self.erc_window(ui.ctx());
        self.annotate_window(ui.ctx());
        self.params_window(ui.ctx());
        self.template_window(ui.ctx());
        self.spice_window(ui.ctx());
        self.graphic_window(ui.ctx());
        self.tag_window(ui.ctx());
        pick
    }
}

/// The directive form: class, then each rule parameter, with an example
/// as the hint.
fn directive_fields(ui: &mut egui::Ui, f: &mut Vec<String>) {
    let params = trace_core::directive::PARAMS;
    f.resize(params.len() + 1, String::new());
    egui::Grid::new("directive_fields")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("Net class");
            ui.add(
                egui::TextEdit::singleline(&mut f[0])
                    .hint_text("RF50")
                    .desired_width(110.0),
            );
            ui.end_row();
            for (i, (_, what, eg)) in params.iter().enumerate() {
                ui.label(*what);
                ui.add(
                    egui::TextEdit::singleline(&mut f[i + 1])
                        .hint_text(*eg)
                        .desired_width(110.0),
                );
                ui.end_row();
            }
        });
    ui.label(
        RichText::new("Leave empty what it should not set. Lengths take mil or mm (8mil, 0.2mm).")
            .weak()
            .small(),
    );
}

/// The form's fields from a directive's class and parameters.
fn fields_of(class: &str, params: &[(String, String)]) -> Vec<String> {
    let mut f = vec![class.to_string()];
    for (name, _, _) in trace_core::directive::PARAMS {
        f.push(
            params
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.clone())
                .unwrap_or_default(),
        );
    }
    f
}

/// Class and parameters from the form; parameters it does not show (read
/// from Altium) stay as they were.
fn directive_params(f: &[String], old: &[(String, String)]) -> (String, Vec<(String, String)>) {
    let known = trace_core::directive::PARAMS;
    let mut out: Vec<(String, String)> = old
        .iter()
        .filter(|(n, _)| !known.iter().any(|(k, _, _)| k.eq_ignore_ascii_case(n)))
        .cloned()
        .collect();
    for (i, (name, _, _)) in known.iter().enumerate() {
        if let Some(v) = f.get(i + 1).map(|v| v.trim()).filter(|v| !v.is_empty()) {
            out.push((name.to_string(), v.to_string()));
        }
    }
    (
        f.first().map(|c| c.trim().to_string()).unwrap_or_default(),
        out,
    )
}

/// The rectangle or ellipse drawn from two clicks.
fn two_click_geom(tool: SchTool, a: [f64; 2], c: [f64; 2]) -> SchGeom {
    if tool == SchTool::Ellipse {
        SchGeom::Arc {
            c: a,
            r: [(c[0] - a[0]).abs().max(10.0), (c[1] - a[1]).abs().max(10.0)],
            start: 0.0,
            end: 360.0,
        }
    } else {
        SchGeom::Rect {
            min: [a[0].min(c[0]), a[1].min(c[1])],
            max: [a[0].max(c[0]), a[1].max(c[1])],
            r: [0.0, 0.0],
        }
    }
}

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn altium_sheets_save_with_a_project_that_lists_them() {
        let dir = std::env::temp_dir().join(format!("trace-altium-save-{}", std::process::id()));
        let src = dir.join("src");
        let out = dir.join("out");
        std::fs::create_dir_all(&src).unwrap();
        let prj = src.join("Demo.PrjPcb");
        std::fs::write(
            &prj,
            "[Design]\r\nVersion=1.0\r\n[Document1]\r\nDocumentPath=Main.SchDoc\r\n[Document2]\r\nDocumentPath=Board.PcbDoc\r\n",
        )
        .unwrap();
        let mut sheet = Sheet::default();
        sheet.drawing.size = [11000.0, 8500.0];
        sheet.drawing.add_wire(vec![[100.0, 100.0], [500.0, 100.0]]);
        sheet.drawing.add_label([500.0, 100.0], "SDA");
        let mut s = Schematics {
            project: Some(prj.clone()),
            ..Default::default()
        };
        s.slots.push(Slot {
            path: src.join("Main.SchDoc"),
            name: "Main".into(),
            sheet: Some(sheet),
            error: None,
            boxes: Vec::new(),
            auto: Default::default(),
        });
        assert_eq!(s.save_altium(&out), Ok(1));
        let back = trace_altium::read_schdoc(out.join("Main.SchDoc")).unwrap();
        assert_eq!(back.net_labels, ["SDA"]);
        assert_eq!(back.wires, 1);
        let p = std::fs::read_to_string(out.join("Demo.PrjPcb")).unwrap();
        assert!(p.contains("DocumentPath=Main.SchDoc\r\n"));
        let board = src.join("Board.PcbDoc").display().to_string();
        assert!(p.contains(&format!("DocumentPath={board}\r\n")));
        // Saving again keeps the first file as a backup.
        assert_eq!(s.save_altium(&out), Ok(1));
        assert!(out.join("Main.SchDoc.bak").exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
