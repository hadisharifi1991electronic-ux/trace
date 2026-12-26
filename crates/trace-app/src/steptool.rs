//! The Board step tool: areas of the board where its upper or lower layers
//! stop, drawn as a line across it, a box, or a strip along one edge of a
//! typed width. What is left is shown as a small cut beside the drawing.

use crate::canvas::View;
use eframe::egui::{self, pos2, vec2, Color32, Pos2, Rect, RichText, Shape, Stroke};
use trace_core::edit::Edit;
use trace_core::flex::{self, Zone};
use trace_core::step::{self, Depth};
use trace_core::{Board, LayerKind, Point};

type P = [f64; 2];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Way {
    #[default]
    Line,
    Box,
    Edge,
}

impl Way {
    const ALL: [Way; 3] = [Way::Line, Way::Box, Way::Edge];

    fn label(self) -> &'static str {
        match self {
            Way::Line => "Line",
            Way::Box => "Box",
            Way::Edge => "Along an edge",
        }
    }
}

const SIDES: [&str; 4] = ["Left", "Right", "Bottom", "Top"];
const EDGE: Color32 = Color32::from_rgb(255, 150, 60);

pub struct StepTool {
    pub way: Way,
    /// How deep the next step goes; none yet: half way down.
    depth: Option<Depth>,
    /// The line's or box's first point.
    pub from: Option<P>,
    /// The parts a drawn line cuts the board into, to pick one of.
    pub parts: Vec<Vec<P>>,
    side: usize,
    /// The strip's width, mil.
    width: f64,
    /// The step being looked at (`Board::zones`).
    pub picked: Option<usize>,
    /// Copper on layers a step lacks, for this state of the board.
    lost: Option<(u64, Vec<step::Lost>)>,
}

impl Default for StepTool {
    fn default() -> Self {
        StepTool {
            way: Way::Line,
            depth: None,
            from: None,
            parts: Vec::new(),
            side: 1,
            width: 5.0 / 0.0254,
            picked: None,
            lost: None,
        }
    }
}

pub enum StepAct {
    Edit(String, Vec<Edit>),
    Show(P, String),
    Solid(bool),
}

/// The zones changed by `f`, as one undoable edit.
fn change(board: &Board, f: impl FnOnce(&mut Vec<Zone>)) -> Vec<Edit> {
    let before = (board.zones.clone(), board.bends.clone());
    let mut after = before.clone();
    f(&mut after.0);
    vec![Edit::Flex {
        before: Box::new(before),
        after: Box::new(after),
    }]
}

fn inside(ring: &[P], p: P) -> bool {
    let r: Vec<Point> = ring.iter().map(|q| Point::mil(q[0], q[1])).collect();
    flex::inside(&r, p)
}

fn copper(board: &Board) -> Vec<&str> {
    (board.stackup.copper_layers())
        .map(|l| l.name.as_str())
        .collect()
}

fn len(mil: f64, mm: bool) -> String {
    if mm {
        format!("{:.3} mm", mil * 0.0254)
    } else {
        format!("{mil:.1} mil")
    }
}

/// The steps of a board: its rigid zones that lack an outer copper layer.
fn steps(board: &Board) -> impl Iterator<Item = (usize, &Zone)> {
    (board.zones.iter().enumerate())
        .filter(|(_, z)| !z.flex && z.outline.len() >= 3 && step::depth(board, z).is_some())
}

impl StepTool {
    /// Drops what is being drawn. False when there was nothing.
    pub fn reset(&mut self) -> bool {
        let had = self.from.is_some() || !self.parts.is_empty();
        self.from = None;
        self.parts.clear();
        had
    }

    fn depth(&self, board: &Board) -> Depth {
        let n = copper(board).len().clamp(1, 255) as u8;
        self.depth.filter(|d| d.open < n).unwrap_or(Depth {
            open: n / 2,
            from_below: false,
        })
    }

    fn add(&mut self, board: &Board, ring: &[P]) -> Result<(String, Vec<Edit>), String> {
        let z = step::zone(board, ring, self.depth(board))?;
        self.reset();
        self.picked = Some(board.zones.len());
        let label = format!("Made {}", z.name);
        Ok((label, change(board, |v| v.push(z))))
    }

    /// Where a line or box from the first point goes for a pointer at `p`.
    fn end(&self, p: P) -> P {
        match (self.way, self.from) {
            (Way::Line, Some(a)) => trace_core::shape::snap45(a, p),
            _ => p,
        }
    }

    /// A click at `at` (snapped; `raw` as pointed). An edit once a step is
    /// made, or why it could not be.
    pub fn click(
        &mut self,
        board: &Board,
        at: P,
        raw: P,
    ) -> Option<Result<(String, Vec<Edit>), String>> {
        if board.geometry.outline.len() < 3 {
            return Some(Err("The board has no outline to cut a step in.".into()));
        }
        if !self.parts.is_empty() {
            let ring = self.parts.iter().find(|r| inside(r, raw))?.clone();
            return Some(self.add(board, &ring));
        }
        if self.way == Way::Edge {
            self.pick(board, raw);
            return None;
        }
        let Some(a) = self.from else {
            self.from = Some(at);
            self.picked = None;
            return None;
        };
        let b = self.end(at);
        if (a[0] - b[0]).hypot(a[1] - b[1]) < 1.0 {
            return None;
        }
        self.from = None;
        if self.way == Way::Box {
            let ring = trace_core::shape::rect_ring(a, b);
            return Some(match step::clip(&board.geometry.outline, &ring) {
                Some(r) => self.add(board, &r),
                None => Err("That box is not on the board.".into()),
            });
        }
        self.parts = step::split(&board.geometry.outline, &[a, b], true);
        (self.parts.is_empty()).then(|| Err("That line does not cross the board.".into()))
    }

    /// `:SIDE,MIL,OPEN` (`TRACE_OPEN=step:right,200,2`): that strip made.
    pub fn open_spec(&mut self, board: &Board, spec: &str) -> Option<(String, Vec<Edit>)> {
        let v: Vec<&str> = spec.trim_start_matches(':').split(',').collect();
        let [side, width, open, ..] = v[..] else {
            return None;
        };
        self.way = Way::Edge;
        self.side = SIDES.iter().position(|s| s.eq_ignore_ascii_case(side))?;
        self.width = width.parse().ok()?;
        self.depth = Some(Depth {
            open: open.parse().ok()?,
            from_below: false,
        });
        let r = step::strip(&board.geometry.outline, self.side, self.width)?;
        self.add(board, &r).ok()
    }

    /// Picks the step at a point.
    pub fn pick(&mut self, board: &Board, p: P) {
        self.picked = (steps(board).filter(|(_, z)| flex::inside(&z.outline, p)))
            .last()
            .map(|s| s.0);
    }

    /// What is being drawn, for a pointer at `at` (snapped; `raw` as it is).
    pub fn draw(
        &self,
        out: &mut Vec<Shape>,
        view: &View,
        board: &Board,
        at: Option<P>,
        raw: Option<P>,
    ) {
        let line = Stroke::new(2.0_f32, EDGE);
        let ring = |r: &[P]| -> Vec<Pos2> {
            (r.iter().chain(r.first()))
                .map(|q| view.to_screen(q[0] as f32, q[1] as f32))
                .collect()
        };
        let mut show = |r: &[P], lit: bool| {
            let c = EDGE.gamma_multiply(if lit { 0.35 } else { 0.10 });
            fill(out, r, view, c);
            out.push(Shape::line(ring(r), line));
        };
        if !self.parts.is_empty() {
            for r in &self.parts {
                show(r, raw.is_some_and(|p| inside(r, p)));
            }
            return;
        }
        if self.way == Way::Edge && self.picked.is_none() {
            if let Some(r) = step::strip(&board.geometry.outline, self.side, self.width) {
                show(&r, true);
            }
            return;
        }
        let (Some(a), Some(p)) = (self.from, at) else {
            return;
        };
        let b = self.end(p);
        if self.way == Way::Box {
            show(&trace_core::shape::rect_ring(a, b), true);
            return;
        }
        // The whole cut, right across the board.
        let parts = step::split(&board.geometry.outline, &[a, b], true);
        for r in &parts {
            show(r, false);
        }
        let s = [a, b].map(|q| view.to_screen(q[0] as f32, q[1] as f32));
        out.push(Shape::line_segment(s, line));
        out.push(Shape::circle_filled(s[0], 3.5, EDGE));
    }

    /// The tool's card: how to draw, how deep, and the steps there are.
    pub fn card(
        &mut self,
        ctx: &egui::Context,
        board: &Board,
        stamp: u64,
        mm: bool,
        solid: bool,
    ) -> Option<StepAct> {
        if self.picked.is_some_and(|i| !steps(board).any(|s| s.0 == i)) {
            self.picked = None;
        }
        if self.lost.as_ref().is_none_or(|l| l.0 != stamp) {
            self.lost = Some((stamp, step::lost_copper(board)));
        }
        let mut act = None;
        egui::Window::new("Board step")
            .default_width(300.0)
            .resizable(false)
            .default_pos(ctx.available_rect().right_top() + vec2(-330.0, 125.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for w in Way::ALL {
                        if ui.selectable_label(self.way == w, w.label()).clicked() {
                            self.way = w;
                            self.reset();
                            self.picked = None;
                            if solid {
                                act = Some(StepAct::Solid(false));
                            }
                        }
                    }
                });
                if self.way == Way::Edge && self.picked.is_none() {
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("step_side")
                            .width(80.0)
                            .selected_text(SIDES[self.side])
                            .show_ui(ui, |ui| {
                                for (i, s) in SIDES.iter().enumerate() {
                                    ui.selectable_value(&mut self.side, i, *s);
                                }
                            });
                        let k = if mm { 0.0254 } else { 1.0 };
                        let mut v = self.width * k;
                        let d = egui::DragValue::new(&mut v)
                            .speed(if mm { 0.05 } else { 2.0 })
                            .range(0.1 * k..=100_000.0 * k)
                            .suffix(if mm { " mm" } else { " mil" });
                        if ui.add(d).changed() {
                            self.width = v / k;
                        }
                        ui.label("wide");
                        let r = step::strip(&board.geometry.outline, self.side, self.width);
                        if ui
                            .add_enabled(r.is_some(), egui::Button::new("Make the step"))
                            .clicked()
                        {
                            if let Some(Ok((l, e))) = r.map(|r| self.add(board, &r)) {
                                act = Some(StepAct::Edit(l, e));
                            }
                        }
                    });
                }
                if self.picked.is_none() {
                    let hint = match (self.way, self.from, self.parts.is_empty()) {
                        (_, _, false) => "Click the side that gets the step.",
                        (Way::Line, None, _) => "Click two points of a line; it runs on to the board's edges.",
                        (Way::Line, Some(_), _) => "Click the line's second point.",
                        (Way::Box, None, _) => "Click one corner. A box over the edge stops at the edge; one inside makes a pocket.",
                        (Way::Box, Some(_), _) => "Click the opposite corner.",
                        (Way::Edge, ..) => "The strip is drawn on the board as you set it.",
                    };
                    ui.label(RichText::new(hint).weak());
                }
                ui.separator();

                // How deep: the picked step's, or the next one's.
                let picked = self.picked.and_then(|i| Some((i, board.zones.get(i)?)));
                let was = (picked.and_then(|(_, z)| step::depth(board, z)))
                    .unwrap_or_else(|| self.depth(board));
                let mut d = was;
                let names = copper(board);
                match picked {
                    Some((_, z)) => ui.strong(&z.name),
                    None => ui.strong("Next step"),
                };
                ui.horizontal(|ui| {
                    ui.label("Take away from the");
                    let last = names.len().saturating_sub(1) as u8;
                    for (below, name) in [(false, "top"), (true, "bottom")] {
                        if ui.selectable_label(d.from_below == below, name).clicked() {
                            d.from_below = below;
                            // The layer laid open must be further in.
                            d.open = if below {
                                d.open.min(last.saturating_sub(1))
                            } else {
                                d.open.max(1.min(last))
                            };
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Layer laid open");
                    egui::ComboBox::from_id_salt("step_open")
                        .selected_text(names.get(d.open as usize).copied().unwrap_or("?"))
                        .show_ui(ui, |ui| {
                            for (i, n) in names.iter().enumerate() {
                                let to = Depth { open: i as u8, ..d };
                                if step::layers(board, to).is_ok() {
                                    ui.selectable_value(&mut d.open, i as u8, *n);
                                }
                            }
                        });
                });
                if let Some(open) = cut(ui, board, d) {
                    d.open = open;
                }
                match step::layers(board, d) {
                    Ok(layers) => {
                        let (left, gone) = step::thickness(board, d);
                        ui.label(format!(
                            "{} left, {} taken away",
                            len(left.mil(), mm),
                            len(gone.mil(), mm)
                        ));
                        if d != was {
                            self.depth = Some(d);
                            if let Some((i, z)) = picked {
                                act = Some(StepAct::Edit(
                                    format!("Changed {}", z.name),
                                    change(board, |v| v[i].layers = layers),
                                ));
                            }
                        }
                    }
                    Err(why) => {
                        ui.colored_label(Color32::from_rgb(240, 120, 90), why);
                    }
                }
                ui.horizontal(|ui| {
                    let name = if solid { "Back to 2D" } else { "Show in 3D" };
                    if ui.button(name).clicked() {
                        act = Some(StepAct::Solid(!solid));
                    }
                    if let Some((i, z)) = picked {
                        if ui.button("Remove the step").clicked() {
                            act = Some(StepAct::Edit(
                                format!("Removed {}", z.name),
                                change(board, |v| {
                                    v.remove(i);
                                }),
                            ));
                            self.picked = None;
                        }
                        if ui.button("Draw another").clicked() {
                            self.picked = None;
                            if solid {
                                act = Some(StepAct::Solid(false));
                            }
                        }
                    }
                });
                let lost: Vec<&step::Lost> = (self.lost.iter().flat_map(|l| &l.1))
                    .filter(|l| self.picked.is_none_or(|p| p == l.zone))
                    .collect();
                if !lost.is_empty() {
                    ui.separator();
                    ui.colored_label(
                        Color32::from_rgb(250, 190, 90),
                        format!("{} pieces of copper on layers taken away:", lost.len()),
                    );
                    egui::ScrollArea::vertical()
                        .max_height(110.0)
                        .show(ui, |ui| {
                            for l in lost.iter().take(100) {
                                let net = (l.net.and_then(|n| board.nets.get(n as usize)))
                                    .map_or("no net", |n| n.name.as_str());
                                let on = names.get(l.layer as usize).copied().unwrap_or("?");
                                let text = format!("{net}: {} on {on}", l.what);
                                if ui.link(&text).clicked() {
                                    act = Some(StepAct::Show(l.at, text));
                                }
                            }
                        });
                }
                let all: Vec<(usize, &Zone)> = steps(board).collect();
                if !all.is_empty() {
                    ui.separator();
                    ui.label(RichText::new("On this board (Ctrl+click picks one)").weak());
                    for (i, z) in all {
                        let open = step::depth(board, z)
                            .and_then(|d| names.get(d.open as usize).copied())
                            .unwrap_or("?");
                        let text = format!("{}: {open} open", z.name);
                        if ui.selectable_label(self.picked == Some(i), text).clicked() {
                            self.reset();
                            self.picked = (self.picked != Some(i)).then_some(i);
                        }
                    }
                }
            });
        act
    }
}

/// The board cut across a step, not to scale: whole on the left, what the
/// step leaves on the right. A click on a copper layer lays it open.
fn cut(ui: &mut egui::Ui, board: &Board, d: Depth) -> Option<u8> {
    let body = flex::body_layers(board);
    if body.is_empty() {
        return None;
    }
    let kept = step::layers(board, d).unwrap_or_default();
    let most = (body.iter().map(|l| l.thickness.mil())).fold(1.0, f64::max);
    let tall = |l: &trace_core::StackLayer| match l.kind {
        LayerKind::Copper => 7.0_f32,
        _ => 8.0 + 16.0 * (l.thickness.mil() / most).sqrt() as f32,
    };
    let total: f32 = body.iter().map(|l| tall(l)).sum();
    let size = vec2(ui.available_width().min(290.0), total + 8.0);
    let (area, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let paint = ui.painter_at(area);
    let (x0, x1) = (area.left(), area.left() + area.width() * 0.66);
    let mid = x0 + (x1 - x0) * 0.5;
    let mut y = area.top() + 4.0;
    let mut cu = 0_u8;
    let mut hit = None;
    for l in &body {
        let h = tall(l);
        let here = kept.contains(&l.name);
        let metal = l.kind == LayerKind::Copper;
        let color = if metal {
            Color32::from_rgb(214, 150, 70)
        } else {
            Color32::from_rgb(70, 110, 88)
        };
        let row = Rect::from_min_max(pos2(x0, y), pos2(if here { x1 } else { mid }, y + h));
        paint.rect_filled(row, 0.0, color);
        if metal {
            let open = cu == d.open;
            let c = if open {
                EDGE
            } else {
                ui.visuals().weak_text_color()
            };
            paint.text(
                pos2(x1 + 8.0, y + h / 2.0),
                egui::Align2::LEFT_CENTER,
                &l.name,
                egui::FontId::proportional(11.5),
                c,
            );
            let wide = Rect::from_min_max(pos2(x0, y - 3.0), pos2(area.right(), y + h + 3.0));
            let to = Depth { open: cu, ..d };
            if resp.hover_pos().is_some_and(|p| wide.contains(p)) && step::layers(board, to).is_ok()
            {
                paint.rect_stroke(wide, 2.0, Stroke::new(1.0_f32, EDGE));
                if resp.clicked() {
                    hit = Some(cu);
                }
            }
            cu += 1;
        }
        y += h;
    }
    resp.on_hover_text("Click a copper layer to lay it open");
    hit
}

/// Every step's edge on the 2D board, with its name; the picked one lit.
pub fn marks(
    out: &mut Vec<Shape>,
    ui: &egui::Ui,
    view: &View,
    board: &Board,
    picked: Option<usize>,
    tool: bool,
) {
    for (i, z) in steps(board) {
        let lit = picked == Some(i);
        let ring: Vec<P> = (z.outline.iter()).map(|q| [q.x.mil(), q.y.mil()]).collect();
        if lit {
            fill(out, &ring, view, EDGE.gamma_multiply(0.2));
        }
        let pts: Vec<Pos2> = (ring.iter().chain(ring.first()))
            .map(|q| view.to_screen(q[0] as f32, q[1] as f32))
            .collect();
        let c = EDGE.gamma_multiply(if tool { 1.0 } else { 0.55 });
        let w = if lit { 2.0_f32 } else { 1.2 };
        out.extend(Shape::dashed_line(&pts, Stroke::new(w, c), 8.0, 4.0));
        if tool {
            let at = (pts.iter()).fold(Pos2::new(f32::MAX, f32::MAX), |a, p| a.min(*p));
            out.push(Shape::text(
                &ui.fonts(|f| f.clone()),
                at + vec2(4.0, 3.0),
                egui::Align2::LEFT_TOP,
                &z.name,
                egui::FontId::proportional(12.0),
                c,
            ));
        }
    }
}

/// A filled ring of any shape.
fn fill(out: &mut Vec<Shape>, ring: &[P], view: &View, color: Color32) {
    use lyon_tessellation::geometry_builder::{BuffersBuilder, VertexBuffers};
    use lyon_tessellation::math::{point, Point as At};
    use lyon_tessellation::path::Path;
    use lyon_tessellation::{FillOptions, FillTessellator, FillVertex};
    let mut pts = ring.iter().map(|q| {
        let p = view.to_screen(q[0] as f32, q[1] as f32);
        point(p.x, p.y)
    });
    let Some(first) = pts.next() else { return };
    let mut path = Path::builder();
    path.begin(first);
    for p in pts {
        path.line_to(p);
    }
    path.end(true);
    let mut buf: VertexBuffers<At, u32> = VertexBuffers::new();
    let made = FillTessellator::new().tessellate_path(
        &path.build(),
        &FillOptions::tolerance(0.2),
        &mut BuffersBuilder::new(&mut buf, |v: FillVertex| v.position()),
    );
    if made.is_err() {
        return;
    }
    let mut mesh = egui::Mesh::default();
    for p in buf.vertices {
        mesh.colored_vertex(pos2(p.x, p.y), color);
    }
    mesh.indices = buf.indices;
    out.push(Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Board {
        let mut b = Board {
            stackup: trace_core::newdoc::stackup(4, 1.6),
            ..Default::default()
        };
        b.geometry.outline = flex::rect(0.0, 0.0, 4000.0, 2000.0);
        b
    }

    fn apply(b: &mut Board, e: &[Edit]) {
        trace_core::edit::apply_all(b, e);
    }

    #[test]
    fn a_line_then_a_side_makes_a_step() {
        let mut b = board();
        let mut t = StepTool::default();
        let c = |t: &mut StepTool, b: &Board, p: P| t.click(b, p, p);
        assert!(c(&mut t, &b, [3000.0, 300.0]).is_none());
        // Nearly upright comes out upright, and runs on to both edges.
        assert!(c(&mut t, &b, [3010.0, 900.0]).is_none());
        assert_eq!(t.parts.len(), 2);
        let (label, e) = c(&mut t, &b, [3500.0, 1000.0]).unwrap().unwrap();
        assert_eq!(label, "Made Step 1");
        apply(&mut b, &e);
        assert_eq!(t.picked, Some(0));
        assert!(flex::inside(&b.zones[0].outline, [3500.0, 100.0]));
        assert!(!flex::inside(&b.zones[0].outline, [2900.0, 100.0]));
        assert_eq!(step::depth(&b, &b.zones[0]).unwrap().open, 2);
        // Off the board: nothing, and the reason.
        t.way = Way::Box;
        assert!(c(&mut t, &b, [5000.0, 0.0]).is_none());
        assert!(c(&mut t, &b, [6000.0, 900.0]).unwrap().is_err());
        t.pick(&b, [3500.0, 1000.0]);
        assert_eq!(t.picked, Some(0));
        t.pick(&b, [100.0, 1000.0]);
        assert_eq!(t.picked, None);
    }
}
