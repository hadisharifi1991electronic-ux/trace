//! The board canvas: draws the scene and handles zoom, pan and picking.

use crate::scene::{Geom, Prim, Scene, Slot, Source};
use crate::{App, Measure, Tool, MEASURE};
use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke};
use trace_core::{Board, LayerRef};

/// Maps board mil (y up) to screen points.
#[derive(Clone, Copy)]
pub struct View {
    pub scale: f32,
    pub tx: f32,
    pub ty: f32,
    pub flip: bool,
    pub rect: Rect,
}

impl Default for View {
    fn default() -> Self {
        View {
            scale: 0.1,
            tx: 0.0,
            ty: 0.0,
            flip: false,
            rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0)),
        }
    }
}

impl View {
    pub fn to_screen(self, x: f32, y: f32) -> Pos2 {
        Pos2::new(
            self.rect.min.x + self.tx + if self.flip { -x } else { x } * self.scale,
            self.rect.min.y + self.ty - y * self.scale,
        )
    }
    pub fn to_board(self, p: Pos2) -> [f32; 2] {
        let x = (p.x - self.rect.min.x - self.tx) / self.scale;
        [
            if self.flip { -x } else { x },
            -(p.y - self.rect.min.y - self.ty) / self.scale,
        ]
    }
    pub fn fit_rect(&mut self, b: [f32; 4], fill: f32) {
        let (w, h) = ((b[2] - b[0]).max(50.0), (b[3] - b[1]).max(50.0));
        self.scale = (self.rect.width() / w).min(self.rect.height() / h) * fill;
        self.center_on([(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0], self.scale);
    }
    pub fn center_on(&mut self, [x, y]: [f32; 2], scale: f32) {
        self.scale = scale;
        self.tx = self.rect.width() / 2.0 - if self.flip { -x } else { x } * scale;
        self.ty = self.rect.height() / 2.0 + y * scale;
    }
    /// Visible area in board coordinates.
    pub fn visible(&self) -> [f32; 4] {
        let a = self.to_board(self.rect.min);
        let b = self.to_board(self.rect.max);
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[0].max(b[0]),
            a[1].max(b[1]),
        ]
    }
}

pub fn rgba(c: [u8; 3], a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], (a * 255.0) as u8)
}

pub(crate) fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

pub(crate) fn draw(shapes: &mut Vec<Shape>, view: &View, g: &Geom, color: Color32) {
    match *g {
        Geom::Seg { x1, y1, x2, y2, w } => {
            let (a, b) = (view.to_screen(x1, y1), view.to_screen(x2, y2));
            let px = (w * view.scale).max(1.0);
            shapes.push(Shape::line_segment([a, b], Stroke::new(px, color)));
            if px > 3.0 {
                // Round ends, as copper is drawn by a round aperture. On
                // thinner lines they would show as beads.
                shapes.push(Shape::circle_filled(a, px / 2.0, color));
                shapes.push(Shape::circle_filled(b, px / 2.0, color));
            }
        }
        Geom::Circle { x, y, r } => shapes.push(Shape::circle_filled(
            view.to_screen(x, y),
            (r * view.scale).max(0.75),
            color,
        )),
        Geom::Rect { x, y, sx, sy, rot } => {
            let (s, c) = rot.to_radians().sin_cos();
            let pts = [(-sx, -sy), (sx, -sy), (sx, sy), (-sx, sy)].map(|(u, v)| {
                let (u, v) = (u / 2.0, v / 2.0);
                view.to_screen(x + u * c - v * s, y + u * s + v * c)
            });
            shapes.push(Shape::convex_polygon(pts.to_vec(), color, Stroke::NONE));
        }
    }
}

/// The board's laminate, seen through the solder mask.
const LAMINATE: [u8; 3] = [26, 38, 32];

/// `a` blended towards `b` by the fraction `k`.
fn mix(a: [u8; 3], b: [u8; 3], k: f32) -> [u8; 3] {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * k) as u8)
}

/// `c` made lighter (k > 0) or darker (k < 0) by the fraction |k|.
fn tint(c: [u8; 3], k: f32) -> [u8; 3] {
    c.map(|v| {
        let v = v as f32;
        (if k >= 0.0 {
            v + (255.0 - v) * k
        } else {
            v * (1.0 + k)
        }) as u8
    })
}

/// The narrowest width of a shape, in mil.
fn thickness(g: &Geom) -> f32 {
    match *g {
        Geom::Seg { w, .. } => w,
        Geom::Circle { r, .. } => 2.0 * r,
        Geom::Rect { sx, sy, .. } => sx.min(sy),
    }
}

/// Copper drawn as metal once a shape is a few pixels across: a dark edge
/// under every shape first (so joined tracks show no seams), then the
/// copper, then a soft highlight down the middle of each.
fn draw_metal(shapes: &mut Vec<Shape>, view: &View, items: &[(&Geom, [u8; 3], f32)]) {
    let big = |g: &Geom| thickness(g) * view.scale > 4.0;
    let edge = 0.9 / view.scale;
    // Opaque when not dimmed, so that joints between segments do not
    // show as brighter spots where their round ends overlap.
    let paint = |c: [u8; 3], a: f32| if a > 0.9 { rgba(c, 1.0) } else { rgba(c, a) };
    for (g, c, a) in items.iter().filter(|(g, ..)| big(g)) {
        draw(shapes, view, &grow(g, edge), paint(tint(*c, -0.6), *a));
    }
    for (g, c, a) in items {
        draw(shapes, view, g, paint(*c, *a));
    }
    for (g, c, a) in items.iter().filter(|(g, ..)| big(g)) {
        let t = thickness(g);
        draw(shapes, view, &grow(g, -0.3 * t), paint(tint(*c, 0.14), *a));
    }
}

/// A shape made larger by `e` on every side.
pub(crate) fn grow(g: &Geom, e: f32) -> Geom {
    match *g {
        Geom::Seg { x1, y1, x2, y2, w } => Geom::Seg {
            x1,
            y1,
            x2,
            y2,
            w: w + 2.0 * e,
        },
        Geom::Circle { x, y, r } => Geom::Circle { x, y, r: r + e },
        Geom::Rect { x, y, sx, sy, rot } => Geom::Rect {
            x,
            y,
            sx: sx + 2.0 * e,
            sy: sy + 2.0 * e,
            rot,
        },
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    // The pane not worked in, in a split view: looked at, and no more.
    let idle = app.split.idle;
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
    let resp = if idle {
        ui.interact(Rect::NOTHING, ui.id().with("idle"), egui::Sense::hover())
    } else {
        resp
    };
    app.view.rect = rect;
    // The Find panel and the look's colours reach the scene.
    let allegro = app.studio.allegro;
    if let Some(s) = app.scene.as_mut() {
        s.find = app.find;
        s.vis = app.vis.clone();
        let n = s.copper_count;
        for l in &mut s.layers {
            l.color = app.studio.color(l.slot, n);
        }
    }
    // A point typed on the command line is a click there.
    let typed = app.cmd.pick.take();
    let Some(scene) = &app.scene else { return };
    // A new place to look at: glided to, but for a board just opened.
    let mut there = None;
    if app.needs_fit {
        let mut v = app.view;
        v.fit_rect(scene.fit_box(), 0.92);
        there = Some(v);
        app.needs_fit = false;
    }
    if let Some(f) = app.focus.take() {
        let mut v = app.view;
        match f {
            crate::Focus::Point(p, s) => v.center_on(p, s),
            crate::Focus::Area(b) => v.fit_rect(b, 0.7),
        }
        there = Some(v);
    }
    let now = ui.input(|i| i.time);
    if let Some(v) = there {
        let shown = app.glided == Some((scene.path.clone(), app.view.flip));
        app.glide = if shown {
            crate::mapview::Glide::new(&app.view, &v, now)
        } else {
            None
        };
        if app.glide.is_none() {
            app.view = v;
        }
    }
    app.glided = Some((scene.path.clone(), app.view.flip));
    // The hand on the wheel or the mouse has the say.
    let hand = ui.input(|i| i.pointer.any_pressed() || i.smooth_scroll_delta.y != 0.0);
    if let Some(g) = app.glide {
        if hand || g.step(&mut app.view, now) {
            app.glide = None;
        } else {
            ui.ctx().request_repaint();
        }
    }

    // Zoom about the cursor, pan by dragging.
    if resp.hovered() {
        let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        let k = zoom * (scroll * 0.0025).exp();
        if (k - 1.0).abs() > 1e-4 {
            if let Some(p) = resp.hover_pos() {
                let (px, py) = (p.x - rect.min.x, p.y - rect.min.y);
                app.view.tx = px - (px - app.view.tx) * k;
                app.view.ty = py - (py - app.view.ty) * k;
                app.view.scale *= k;
            }
        }
    }
    // Pressing on a part and dragging moves it, as in Altium; anywhere
    // else (or with the right button) dragging pans.
    // The Shape tool: pressing on a corner, an edge's middle or inside the
    // picked shape drags it.
    if resp.drag_started_by(egui::PointerButton::Primary)
        && app.tool == Tool::Shape
        && app.shape.mode == crate::shapetool::Mode::Edit
    {
        if let Some(o) = ui.input(|i| i.pointer.press_origin()) {
            let [x, y] = app.view.to_board(o);
            let p = [x as f64, y as f64];
            let layer = crate::shapetool::layer_of(app.active);
            let tol = 6.0 / app.view.scale as f64;
            app.shape.at_corner(&scene.board, p, tol, layer);
            if let Some(g) = app.shape.grab_at(&scene.board, p, tol, layer) {
                app.shape.grab = Some((g, p));
            }
        }
    }
    // Drawing: a drag from bare board pulls out a rectangle.
    if resp.drag_started_by(egui::PointerButton::Primary)
        && app.tool == Tool::Shape
        && app.shape.mode == crate::shapetool::Mode::Draw
        && app.shape.pts.is_empty()
    {
        if let Some(o) = ui.input(|i| i.pointer.press_origin()) {
            let [x, y] = app.view.to_board(o);
            let p = scene
                .snap(x, y, 8.0 / app.view.scale, None)
                .map(|(p, _)| [p[0] as f64, p[1] as f64])
                .unwrap_or_else(|| app.on_grid([x, y]));
            app.shape.pts = vec![p];
            app.shape.pulling = true;
        }
    }
    // Shift+drag draws a box to select with; pressing on a selection of
    // more than one part drags all of it.
    if resp.drag_started_by(egui::PointerButton::Primary)
        && app.tool == Tool::Select
        && app.router.active.is_none()
        && app.moving.is_none()
    {
        if let Some(o) = ui.input(|i| i.pointer.press_origin()) {
            let [x, y] = app.view.to_board(o);
            let tol = 3.0 / app.view.scale;
            let hit = scene.pick_for_edit(x, y, tol, app.active, &app.edit.sel.tracks);
            let item = hit.map(|i| crate::editing::pick_of(scene, &app.edit.sel, i, [x, y]));
            let in_sel = item.as_ref().is_some_and(|s| {
                !s.is_empty() && {
                    let mut both = app.edit.sel.clone();
                    both.add(s);
                    both == app.edit.sel
                }
            });
            let single_part = app.edit.sel.parts.len() == 1 && app.edit.sel.len() == 1;
            if app.box3d || ui.input(|i| i.modifiers.shift) {
                app.edit.boxing = Some([x, y]);
            } else if in_sel && !single_part {
                app.edit.dragging = Some([x, y]);
                if !app.edit.sel.parts.is_empty() {
                    app.message = Some((crate::groupview::HINT.into(), false));
                }
            } else if let Some(t) = item.clone().filter(|s| s.parts.is_empty() && !s.is_empty()) {
                // Pressed and dragged: a track slides as Altium's drag of a
                // segment, a via takes its tracks along, text moves whole.
                app.edit.sel = t;
                app.edit.dragging = Some([x, y]);
            } else if let Some(u) = hit
                .and_then(|i| scene.prims[i].component)
                .filter(|_| app.find.comps)
                .and_then(|c| trace_core::union::of_part(&scene.board, c as usize))
            {
                // A part of a union: the whole union is picked and dragged.
                app.edit.sel = trace_core::union::select(&scene.board, u);
                app.picked = None;
                app.edit.dragging = Some([x, y]);
                app.message = Some((
                    format!(
                        "Moving {}. {} Edit > Break union to move its parts alone.",
                        scene.board.unions[u].name,
                        crate::groupview::HINT
                    ),
                    false,
                ));
            } else if let Some(c) = hit
                .and_then(|i| scene.prims[i].component)
                .filter(|_| app.find.comps)
            {
                if crate::selact::is_locked(&scene.board, c as usize) {
                    app.edit.sel = trace_core::select::Sel::default();
                    app.edit.sel.parts.insert(c as usize);
                    app.sel_todo = Some(crate::selact::SelAct::Say);
                } else {
                    app.moving = crate::placing::Moving::start(
                        &scene.board,
                        c as usize,
                        [x as f64, y as f64],
                    );
                }
                let moving = app.moving.is_some();
                if let Some(d) = scene.board.components.get(c as usize).filter(|_| moving) {
                    app.message = Some((
                        format!(
                            "Moving {}: Space turns it, L flips it to the other side, Ctrl drags its tracks along, Escape puts it back.",
                            d.designator
                        ),
                        false,
                    ));
                }
            }
        }
    }
    let mut placed: Option<(String, Vec<trace_core::edit::Edit>)> = None;
    // The click that drops a part does not also select what lies there.
    let dropping = app.moving.as_ref().is_some_and(|m| m.floating);
    if app.moving.is_some() {
        if let Some(p) = resp.interact_pointer_pos().or(resp.hover_pos()) {
            let [x, y] = app.view.to_board(p);
            let ctrl = ui.input(|i| i.modifiers.command);
            if let Some(m) = app.moving.as_mut() {
                m.follow([x as f64, y as f64]);
                // Alt lets go of the guides.
                let free = ui.input(|i| i.modifiers.alt) || !app.studio.guides;
                let tol = if free {
                    -1.0
                } else {
                    7.0 / app.view.scale as f64
                };
                m.line_up(app.grid_snap as f64, tol);
                // Ctrl drags the tracks along (Altium's Drag).
                m.stretch = ctrl;
            }
        }
        let floating = app.moving.as_ref().is_some_and(|m| m.floating);
        let done = if floating {
            resp.clicked() || resp.drag_stopped()
        } else {
            resp.drag_stopped() || !ui.input(|i| i.pointer.primary_down())
        };
        if done {
            if let Some(m) = app.moving.take() {
                if floating {
                    app.message = None;
                    if let Some(a) = &mut app.parts.again {
                        (a.turn, a.side) = (m.to.rotation_deg, m.to.side);
                        app.parts.next = true;
                    }
                }
                if m.moved() {
                    let name = scene
                        .board
                        .components
                        .get(m.index)
                        .map(|c| c.designator.clone())
                        .unwrap_or_default();
                    let edits = m.edits(&scene.board);
                    let key = crate::asideview::key(scene.stamp, &m.carry(), m.flips(), m.stretch);
                    let (edits, also) = match app.studio.aside {
                        true => app.aside.take(&scene.board, key, edits),
                        false => (edits, String::new()),
                    };
                    // One undo takes back placing and moving alike.
                    app.join_next = floating && !edits.is_empty();
                    let verb = if floating { "Placed" } else { "Moved" };
                    placed = Some((format!("{verb} {name}{also}"), edits));
                }
                app.moving = None;
            }
        }
    } else if app.shape.grab.is_some() {
        if resp.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
            let end = resp
                .interact_pointer_pos()
                .or(resp.hover_pos())
                .map(|p| app.view.to_board(p));
            match end {
                Some([x, y]) => placed = app.shape.drop_at(&scene.board, [x as f64, y as f64]),
                None => app.shape.grab = None,
            }
        }
    } else if app.edit.boxing.is_some() || app.edit.dragging.is_some() {
        if resp.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
            let end = resp
                .interact_pointer_pos()
                .or(resp.hover_pos())
                .map(|p| app.view.to_board(p));
            if let (Some(a), Some(b)) = (app.edit.boxing.take(), end) {
                let bx = [
                    a[0].min(b[0]) as f64,
                    a[1].min(b[1]) as f64,
                    a[0].max(b[0]) as f64,
                    a[1].max(b[1]) as f64,
                ];
                app.last_box = Some(bx);
                if app.box3d {
                    // View > 3D model of an area: the box is the cut-out.
                    app.box3d = false;
                    app.message = Some(app.model3d.open_cutout(&scene.board, bx, None));
                    app.edit.boxing = None;
                    app.edit.dragging = None;
                    return;
                }
                let found = trace_core::select::Sel::in_box(&scene.board, bx, b[0] < a[0]);
                if ui.input(|i| i.modifiers.command) {
                    app.edit.sel.add(&found);
                } else {
                    app.edit.sel = found;
                }
                app.picked = None;
                app.message = Some((select_hint(&scene.board, &app.edit.sel), false));
            }
            if let (Some(a), Some(b)) = (app.edit.dragging.take(), end) {
                let (a, by) = app.edit.pull(a, b, app.grid_snap);
                let (dx, dy) = (by[0] as f64, by[1] as f64);
                let mut also = String::new();
                // Tracks alone: Altium's drag, joined tracks stretch along.
                let edits = if dx.abs() < 1e-9 && dy.abs() < 1e-9 && app.edit.turned == 0.0 {
                    Vec::new()
                } else {
                    trace_core::track_drag::edits(&scene.board, &app.edit.sel, dx, dy)
                        .or_else(|| {
                            trace_core::track_drag::vias(&scene.board, &app.edit.sel, dx, dy)
                        })
                        .unwrap_or_else(|| {
                            let c = app.edit.carry(a, by);
                            if app.edit.sel.parts.is_empty() {
                                return trace_core::select::carry(&scene.board, &app.edit.sel, c);
                            }
                            let tracks = ui.input(|i| i.modifiers.command);
                            let edits = app.carrying.edits(scene, &app.edit.sel, &c, tracks);
                            if !app.studio.aside {
                                return edits;
                            }
                            let key = crate::asideview::key(scene.stamp, &c, false, tracks);
                            let (edits, text) = app.aside.take(&scene.board, key, edits);
                            also = text;
                            edits
                        })
                };
                if !edits.is_empty() {
                    placed = Some((
                        format!(
                            "Moved {}{also}",
                            trace_core::note::describe(&scene.board, &app.edit.sel)
                        ),
                        edits,
                    ));
                } else if dx != 0.0 || dy != 0.0 {
                    app.sel_todo = Some(crate::selact::SelAct::Say);
                }
            }
            app.edit.boxing = None;
            app.edit.dragging = None;
        }
    } else if resp.dragged_by(egui::PointerButton::Secondary)
        && (app.stroke.is_some() || ui.input(|i| i.modifiers.command))
    {
        // Ctrl + right drag draws a stroke (Allegro's), not a pan.
        if let Some(p) = resp.interact_pointer_pos() {
            app.stroke.get_or_insert_with(Vec::new).push([p.x, p.y]);
        }
    } else if app.tool == Tool::Cut && resp.dragged_by(egui::PointerButton::Primary) {
        let from = ui.input(|i| i.pointer.press_origin());
        if let (Some(a), Some(b)) = (from, resp.interact_pointer_pos()) {
            let [a, b] = [a, b].map(|p| app.view.to_board(p).map(|v| v as f64));
            let square = ui.input(|i| i.modifiers.shift);
            app.cut.drag(a, b, square);
        }
    } else if resp.dragged() && !app.shape.pulling {
        let d = resp.drag_delta();
        app.view.tx += d.x;
        app.view.ty += d.y;
    }

    if app.stroke.is_some() && !resp.dragged_by(egui::PointerButton::Secondary) {
        app.stroke_done = app.stroke.take();
    }
    if let Some(pts) = &app.stroke {
        let line: Vec<egui::Pos2> = pts.iter().map(|p| egui::pos2(p[0], p[1])).collect();
        ui.painter().add(egui::Shape::line(
            line,
            egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(255, 255, 255)),
        ));
    }
    // Right click: a 3D model of the via under the pointer, of the box
    // last drawn, or of a box to draw.
    if resp.secondary_clicked() {
        app.menu_at = resp.interact_pointer_pos().map(|p| app.view.to_board(p));
        // What is under the pointer is picked, unless it is already.
        if let (Some([x, y]), Tool::Select) = (app.menu_at, app.tool) {
            let tol = 3.0 / app.view.scale;
            if let Some(i) = scene.pick_for_edit(x, y, tol, app.active, &app.edit.sel.tracks) {
                let item = crate::editing::pick_of(scene, &app.edit.sel, i, [x, y]);
                let mut both = app.edit.sel.clone();
                both.add(&item);
                if both != app.edit.sel {
                    app.edit.sel = item;
                    app.picked = None;
                }
            }
        }
    }
    let mut sel_act = None;
    let mut want: Option<Want3d> = None;
    let via_here = app.menu_at.and_then(|[x, y]| {
        let tol = 4.0 / app.view.scale as f64;
        via_at(&scene.board, [x as f64, y as f64], tol)
    });
    let pad_here = app.menu_at.and_then(|[x, y]| {
        let active = match app.active {
            Slot::Copper(l) => Some(l),
            _ => None,
        };
        crate::padwin::pad_at(&scene.board, [x as f64, y as f64], active)
    });
    let routing = app.router.active.is_some();
    let mut route_act: Option<u8> = None;
    resp.context_menu(|ui| {
        if routing {
            for (k, name, tip) in [
                (0u8, "Done", "Finish the route here (F6, Enter)"),
                (1, "Oops", "Take back the last segment (Backspace)"),
                (2, "Cancel", "Drop the route (F9, Escape)"),
                (
                    3,
                    "Go on to the pin",
                    "Take the way ahead that is shown (G)",
                ),
            ] {
                if ui.button(name).on_hover_text(tip).clicked() {
                    route_act = Some(k);
                    ui.close_menu();
                }
            }
            ui.separator();
        } else {
            let clip = app.edit.clip.is_some();
            sel_act = crate::selact::menu(ui, &scene.board, &app.edit.sel, clip);
            ui.separator();
        }
        if ui
            .add_enabled(
                via_here.is_some(),
                egui::Button::new("3D model of this via"),
            )
            .on_hover_text("A cut-out about the via (and its pair partner) through every layer")
            .clicked()
        {
            want = via_here.map(Want3d::Via);
            ui.close_menu();
        }
        if ui
            .add_enabled(pad_here.is_some(), egui::Button::new("Optimise this pad…"))
            .on_hover_text(
                "A connector's signal pad: its size, the ground cut-out under it and its \
                 ground vias, solved in 3D against an S11 goal",
            )
            .clicked()
        {
            want = pad_here.map(Want3d::Pad);
            ui.close_menu();
        }
        if ui
            .add_enabled(
                app.last_box.is_some(),
                egui::Button::new("3D model of the box drawn"),
            )
            .on_hover_text("The last box you drew with Shift+drag, through every layer")
            .clicked()
        {
            want = app.last_box.map(Want3d::Box);
            ui.close_menu();
        }
        if ui
            .button("3D model of an area…")
            .on_hover_text("Drag a box on the board; it opens as a 3D cut-out")
            .clicked()
        {
            want = Some(Want3d::Arm);
            ui.close_menu();
        }
    });
    if sel_act.is_some() {
        app.sel_todo = sel_act;
    }
    match want {
        Some(Want3d::Via(v)) => app.message = Some(app.model3d.open_via(&scene.board, v)),
        Some(Want3d::Pad(p)) => {
            app.message = Some(app.padopt.open_pad(&scene.board, p, app.generation))
        }
        Some(Want3d::Box(b)) => app.message = Some(app.model3d.open_cutout(&scene.board, b, None)),
        Some(Want3d::Arm) => {
            app.box3d = true;
            app.message = Some((
                "Drag a box over the area to see in 3D (Escape cancels).".into(),
                false,
            ));
        }
        None => {}
    }

    let view = app.view;
    if let Some(layer) = app.router.active.as_ref().map(|a| a.layer()) {
        app.active = Slot::Copper(layer);
    }
    let pointer = typed.or_else(|| resp.hover_pos().map(|p| view.to_board(p)));
    app.cursor = pointer;
    app.hover = None;
    let tol = 3.0 / view.scale;
    // The net under the pointer, as drawn: the active layer first.
    let net_at = |x: f32, y: f32| scene.net_at(x, y, tol, app.active);
    if let Some([x, y]) = pointer {
        let (net, component) = net_at(x, y);
        app.hover = net
            .and_then(|n| scene.board.nets.get(n as usize))
            .map(|n| n.name.clone());
        if let Some(c) = component.and_then(|c| scene.board.components.get(c as usize)) {
            app.hover = Some(format!(
                "{}  ·  {}",
                app.hover.clone().unwrap_or_else(|| "no net".into()),
                c.designator
            ));
        }
    }
    // Measuring snaps to pad and via centres and track ends within 8 px.
    let snapped = pointer.map(|[x, y]| {
        scene
            .snap(x, y, 8.0 / view.scale, None)
            .map(|(p, _)| p)
            .unwrap_or_else(|| {
                let g = crate::placing::on_grid([x as f64, y as f64], app.grid_snap as f64);
                [g[0] as f32, g[1] as f32]
            })
    });
    // Where a placed via or pad lands, and the net of the copper there.
    let drop_at = |p: [f32; 2], snapped: [f32; 2]| {
        let hit = (scene.pick(p[0], p[1], tol, app.active, true))
            .or_else(|| scene.pick(p[0], p[1], tol, app.active, false));
        let at = crate::dropping::Dropping::place(scene, p, snapped, hit);
        (at, net_at(at[0] as f32, at[1] as f32).0)
    };
    // The bottom copper layer, when it is the current one.
    let last = scene.copper_count.saturating_sub(1);
    let bottom = (app.active == Slot::Copper(last) && last > 0).then_some(last);
    // Routing follows the cursor, landing on copper of its own net.
    let route_snap = |x: f32, y: f32, layer: u8| -> Option<([f64; 2], Option<u32>)> {
        let slot = Slot::Copper(layer);
        scene
            .snap(x, y, 8.0 / view.scale, Some(slot))
            .map(|(p, n)| ([p[0] as f64, p[1] as f64], n))
            .or_else(|| {
                scene
                    .pick(x, y, tol, slot, true)
                    .map(|i| ([x as f64, y as f64], scene.prims[i].net))
            })
    };
    if let (Some(layer), Some([x, y])) = (app.router.active.as_ref().map(|a| a.layer()), pointer) {
        let snap = route_snap(x, y, layer);
        let board = &scene.board;
        // A bus's far pads can spread wider than a pair's.
        let reach = if app.router.active.as_ref().is_some_and(|a| a.is_bus()) {
            2000.0
        } else {
            400.0
        };
        // Free points (no pad or track under the cursor) on the snap grid.
        let at = crate::placing::on_grid([x as f64, y as f64], app.grid_snap as f64);
        app.router.update(board, at, snap, |p, net| {
            partner_pad(board, p, net, layer, reach)
        });
    }
    let mut pending: Option<Vec<trace_core::edit::Edit>> = None;
    // A shape drawn to its end, to put on the board.
    let mut shape_ring: Option<Vec<[f64; 2]>> = None;
    let mut want_text = false;
    let mut pending_label = "Routed a track".to_string();
    // Done, Oops and Cancel from the right-click menu.
    match route_act {
        Some(0) => pending = app.router.finish(&scene.board),
        Some(1) => app.router.back(),
        Some(2) => app.router.cancel(),
        Some(3) => {
            if let Some(way) = app.ahead.take(&app.router) {
                pending = app.router.go_on(&scene.board, &way);
            }
        }
        _ => {}
    }
    if let Some((label, edits)) = placed {
        pending_label = label;
        pending = Some(edits);
    }
    // Length tuning: meanders on the straight track under the cursor.
    if app.tool == Tool::Tune {
        app.router.tune.preview = None;
        if let Some([x, y]) = pointer {
            let picked = scene
                .pick(x, y, tol, app.active, true)
                .map(|i| &scene.prims[i])
                .and_then(|p| match (p.source, p.slot) {
                    (Source::Track(t), Slot::Copper(_)) => Some(trace_core::bus::Old::Track(t)),
                    (Source::Arc(a), Slot::Copper(_)) => Some(trace_core::bus::Old::Arc(a)),
                    _ => None,
                });
            if let Some(ti) = picked {
                tune_preview(
                    &mut app.router,
                    &mut app.cm,
                    scene,
                    ti,
                    [x as f64, y as f64],
                );
            }
        }
    }
    if (resp.clicked() && !dropping) || typed.is_some() {
        if let (Some([x, y]), Some(at)) = (pointer, snapped) {
            match app.tool {
                Tool::Tune => {
                    if let Some(p) = &app.router.tune.preview {
                        if p.hit.is_none() && p.added > 0.0 {
                            let name = scene.board.nets[p.net as usize].name.clone();
                            pending_label = format!("Tuned {name} (+{:.1} mil)", p.added);
                            pending = Some(p.edits(&scene.board));
                        }
                    }
                }
                Tool::Route => {
                    let ctrl = ui.input(|i| i.modifiers.command);
                    if app.router.active.is_some() {
                        pending = app.router.click(&scene.board);
                    } else if let (true, Slot::Copper(layer)) = (ctrl, app.active) {
                        // Ctrl+click gathers a bus.
                        match route_snap(x, y, layer) {
                            Some((p, Some(net))) => {
                                let n = app.router.pick_bus(p, net);
                                app.router.message = None;
                                app.message = Some((format!("Bus: {n} nets"), false));
                            }
                            _ => {
                                app.router.message = Some(
                                    "Ctrl+click a pad or track end of a net to add it to the bus."
                                        .into(),
                                )
                            }
                        }
                    } else if let (true, Slot::Copper(layer)) =
                        (app.router.bus.len() >= 2, app.active)
                    {
                        let n = app.router.bus.len();
                        if app.router.start_bus(layer) {
                            app.message = Some((format!("Routing a bus of {n} nets"), false));
                        }
                    } else if let Slot::Copper(layer) = app.active {
                        match route_snap(x, y, layer) {
                            Some((p, Some(net))) => {
                                app.router.take_rules(&scene.board, net, layer, p);
                                let pair = if app.router.pairs {
                                    pair_start(&app.router, &mut app.imp, scene, p, net, layer)
                                } else {
                                    None
                                };
                                if let Some((info, _)) = &pair {
                                    app.message = Some((
                                        format!("Routing pair {} together", info.name),
                                        false,
                                    ));
                                }
                                app.router.start(p, Some(net), layer, pair);
                                app.selected = Some(net);
                            }
                            Some((_, None)) => {
                                app.router.message = Some("That copper has no net to route.".into())
                            }
                            None => {
                                app.router.message = Some(
                                    "Start on a pad, via or track of the layer you route on."
                                        .into(),
                                )
                            }
                        }
                    } else {
                        app.router.message = Some("Choose a copper layer to route on.".into());
                    }
                }
                Tool::Bond => {
                    // Snap to the nearest pad centre within 12 px.
                    let b = &scene.board;
                    let reach = 12.0 / view.scale as f64;
                    let near = b
                        .geometry
                        .pads
                        .iter()
                        .map(|p| (p, (p.at.x.mil() - x as f64).hypot(p.at.y.mil() - y as f64)))
                        .filter(|(_, d)| *d <= reach)
                        .min_by(|a, b| a.1.total_cmp(&b.1));
                    let (pt, net) = near.map_or(
                        (trace_core::Point::mil(x as f64, y as f64), None),
                        |(p, _)| (p.at, p.net),
                    );
                    match app.bond_from.take() {
                        None => app.bond_from = Some((pt, net)),
                        Some((from, fnet)) if from != pt => {
                            let before = trace_core::edit::Mechanical::of(b);
                            let mut after = before.clone();
                            let w = trace_core::WireBond::new(from, pt, net.or(fnet));
                            let msg = format!(
                                "Bond wire {:.2} mm, {:.2} nH, {:.0} mOhm",
                                w.length_mm(),
                                w.inductance_nh(),
                                w.resistance_mohm()
                            );
                            after.bonds.push(w);
                            pending_label = "Placed a bond wire".into();
                            pending = Some(vec![trace_core::edit::Edit::Mechanical {
                                before: Box::new(before),
                                after: Box::new(after),
                            }]);
                            app.message = Some((msg, false));
                        }
                        Some(f) => app.bond_from = Some(f),
                    }
                }
                Tool::Step => {
                    let raw = [x as f64, y as f64];
                    if ui.input(|i| i.modifiers.command) {
                        app.steps.reset();
                        app.steps.pick(&scene.board, raw);
                    } else {
                        match app.steps.click(&scene.board, at.map(|v| v as f64), raw) {
                            Some(Ok((l, e))) => {
                                pending_label = l;
                                pending = Some(e);
                            }
                            Some(Err(why)) => app.message = Some((why, true)),
                            None => {}
                        }
                    }
                }
                Tool::Cut => app.cut.click(),
                Tool::Measure => {
                    app.measure = match app.measure {
                        Some(Measure { a, b: None }) => Some(Measure { a, b: Some(at) }),
                        _ => Some(Measure { a: at, b: None }),
                    };
                }
                Tool::Shape => {
                    let layer = crate::shapetool::layer_of(app.active);
                    let tol = 6.0 / view.scale as f64;
                    let p = [x as f64, y as f64];
                    if app.shape.mode == crate::shapetool::Mode::Draw {
                        if app.shape.kind != trace_core::shape::Kind::Keepout
                            && app.shape.kind != trace_core::shape::Kind::Outline
                            && app.shape.kind != trace_core::shape::Kind::BoardCutout
                            && layer.is_none()
                        {
                            app.message = Some(("Choose a copper layer to draw on.".into(), true));
                        } else if let Some(ring) =
                            app.shape.draw_click([at[0] as f64, at[1] as f64], tol)
                        {
                            shape_ring = Some(ring);
                        }
                    } else if ui.input(|i| i.modifiers.command) {
                        if let Some((l, e)) = app.shape.remove_corner(&scene.board, p, tol) {
                            pending_label = l;
                            pending = Some(e);
                        }
                    } else if !app.shape.at_corner(&scene.board, p, tol, layer) {
                        app.shape.corner = 0;
                        app.shape.picked = trace_core::shape::pick(&scene.board, p, tol, layer);
                        app.message = app.shape.picked.map(|r| (r.describe(&scene.board), false));
                    }
                }
                Tool::Text => {
                    let t = app
                        .edit
                        .text_note(app.on_grid([x, y]), app.active, scene.copper_count);
                    if let Some(t) = t {
                        pending_label =
                            format!("Placed text \u{201c}{}\u{201d}", app.edit.text.trim());
                        pending = Some(trace_core::note::add(&scene.board, vec![t]).0);
                    }
                }
                Tool::Line => {
                    let at = at.map(|v| v as f64);
                    if let Some((l, e)) = app.lines.click(&scene.board, at) {
                        pending_label = l;
                        pending = Some(e);
                        app.show_slots
                            .push(crate::linetool::slot_of(&app.lines.layer));
                    }
                }
                Tool::Via | Tool::Pad => {
                    let (at, found) = drop_at([x, y], at);
                    let made = app
                        .drop
                        .net_for(scene, found.or(app.selected))
                        .and_then(|net| {
                            let named = net
                                .and_then(|n| scene.board.nets.get(n as usize))
                                .map_or("no net", |n| n.name.as_str());
                            if app.tool == Tool::Via {
                                let (d, h) = (app.router.via_d, app.router.via_hole);
                                let e = app.drop.via(scene, at, net, d, h)?;
                                return Ok((format!("Placed a via on {named}"), e));
                            }
                            let pad = app.drop.pad(at, net, bottom)?;
                            let index = scene.board.geometry.pads.len();
                            let kind = app.drop.kind.label().to_lowercase();
                            let said = match app.drop.kind {
                                crate::dropping::PadKind::Hole => format!("Placed a {kind}"),
                                _ => format!("Placed a {kind} on {named}"),
                            };
                            Ok((said, trace_core::edit::Edit::InsertPad { index, pad }))
                        });
                    match made {
                        Ok((l, e)) => {
                            if app.tool == Tool::Pad {
                                app.drop.placed_pad();
                            }
                            pending_label = l;
                            pending = Some(vec![e]);
                        }
                        Err(e) => app.message = Some((e, true)),
                    }
                }
                Tool::Dimension => {
                    use trace_core::gauge::Gauge;
                    // A circle clicked gives its centre and edge at once.
                    let round = matches!(app.edit.dim_kind, Some(Gauge::Radius | Gauge::Diameter))
                        && app.edit.dim.is_empty();
                    let round = round
                        .then(|| {
                            let tol = 6.0 / view.scale as f64;
                            let p = [x as f64, y as f64];
                            trace_core::gauge::round_at(&scene.board, p, tol)
                        })
                        .flatten();
                    if let Some((c, r)) = round {
                        app.edit.dim = vec![c, [c[0] + r, c[1]]];
                    } else if let Some(t) = app.edit.dim_click(
                        [at[0] as f64, at[1] as f64],
                        app.active,
                        scene.copper_count,
                    ) {
                        pending_label = "Placed a dimension".into();
                        pending = Some(trace_core::note::add(&scene.board, vec![t]).0);
                        app.show_mechanical = true;
                    }
                }
                Tool::Select => {
                    app.marker = None;
                    let hit = scene.pick_for_edit(x, y, tol, app.active, &app.edit.sel.tracks);
                    let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
                    // Ctrl+click on a track or via lights its whole net.
                    let trace = (hit.map(|i| &scene.prims[i]))
                        .filter(|p| {
                            let copper = matches!(p.slot, Slot::Copper(_) | Slot::Vias);
                            let kind = matches!(
                                p.source,
                                Source::Track(_) | Source::Arc(_) | Source::Via(_)
                            );
                            ctrl && !shift && copper && kind && p.component.is_none()
                        })
                        .and_then(|p| p.net);
                    // Nothing else there: the board's edge or a board
                    // cutout opens for editing (drag corners, Delete).
                    let edge = if hit.is_none() && !ctrl && !shift {
                        use trace_core::shape::{pick, ShapeRef};
                        match pick(&scene.board, [x as f64, y as f64], 2.0 * tol as f64, None) {
                            Some(r @ (ShapeRef::Outline | ShapeRef::Slot(_))) => Some(r),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some(n) = trace {
                        app.edit.sel = Default::default();
                        app.picked = None;
                        let lit = app.whole_net == Some(n) && app.selected == Some(n);
                        app.whole_net = (!lit).then_some(n);
                        app.selected = app.whole_net;
                        app.message = app.selected.map(|n| (whole_net(&scene.board, n), false));
                    } else if let Some(r) = edge {
                        let what = r.describe(&scene.board);
                        app.shape.mode = crate::shapetool::Mode::Edit;
                        // As set_tool does (it would borrow the whole app).
                        app.tool = Tool::Shape;
                        app.measure = None;
                        app.shape.reset();
                        app.router.cancel();
                        app.shape.picked = Some(r);
                        app.edit.sel = Default::default();
                        app.message = Some((
                            format!("{what} picked: drag a corner, drag an edge's middle to add a corner, Ctrl+click a corner to remove it. Esc goes back to Select."),
                            false,
                        ));
                    } else {
                        let item = hit
                            .map(|i| crate::editing::pick_of(scene, &app.edit.sel, i, [x, y]))
                            .unwrap_or_default();
                        app.whole_net = None;
                        if ctrl || shift {
                            // Shift+click (Ctrl+click on a part) adds to the selection or takes away.
                            app.edit.sel.toggle(&item);
                            app.message = Some((select_hint(&scene.board, &app.edit.sel), false));
                            app.picked = None;
                            app.edit.boxing = None;
                        } else {
                            app.edit.sel = item;
                        }
                        app.picked = hit.map(|i| scene.prims[i].source);
                        // A part's drawing means the part, not the pour or
                        // track that happens to lie under it.
                        let mine = |c: u32| app.edit.sel.parts.contains(&(c as usize));
                        let body =
                            !app.edit.sel.parts.is_empty() && !net_at(x, y).1.is_some_and(mine);
                        let what = body || trace_core::note::is_text(&scene.board, &app.edit.sel);
                        if what {
                            app.picked = None;
                        }
                        // Text over a pour is not on the pour's net.
                        match net_at(x, y).0.filter(|_| !what) {
                            Some(n) => {
                                app.selected = Some(n);
                                app.message = matches!(
                                app.picked,
                                Some(Source::Track(_) | Source::Arc(_) | Source::Via(_))
                            )
                            .then(|| {
                                (
                                    "Delete removes just the segment in yellow; Shift+Delete unroutes the whole net.".to_string(),
                                    false,
                                )
                            });
                            }
                            None => app.selected = None,
                        }
                        if what {
                            app.message = Some((select_hint(&scene.board, &app.edit.sel), false));
                        }
                    }
                }
            }
        }
    }

    let painter = ui.painter_at(rect);
    let visible = view.visible();
    let mut shapes: Vec<Shape> = Vec::with_capacity(60_000);

    // Board body: laminate with a soft shadow under it, so the copper sits
    // on a board instead of floating on the background.
    // The Allegro look: no laminate, the outline alone, grid dots.
    let base = if allegro {
        crate::allegro::BOARD
    } else {
        LAMINATE
    };
    let look = app.studio.mode.look();
    if allegro && !scene.body_tris.is_empty() {
        let mut mesh = egui::Mesh::default();
        let c = Color32::from_rgb(base[0], base[1], base[2]);
        for v in &scene.body_verts {
            mesh.colored_vertex(view.to_screen(v[0], v[1]), c);
        }
        mesh.indices.extend_from_slice(&scene.body_tris);
        shapes.push(Shape::mesh(mesh));
    }
    if allegro && app.grid_dots {
        let step = if app.grid_snap > 0.0 {
            app.grid_snap
        } else {
            25.0
        };
        crate::allegro::draw_grid(&mut shapes, &view, rect, step);
    }
    // Off the board: white, so the board's edge and cutouts stand out.
    if allegro && app.off_board && !scene.off_tris.is_empty() {
        let mut mesh = egui::Mesh::default();
        for v in &scene.off_verts {
            mesh.colored_vertex(view.to_screen(v[0], v[1]), OFF_BOARD);
        }
        mesh.indices.extend_from_slice(&scene.off_tris);
        shapes.push(Shape::mesh(mesh));
    }
    if !scene.body_tris.is_empty() && !allegro {
        for (off, color) in [
            (5.0, Color32::from_black_alpha(90)),
            (
                0.0,
                Color32::from_rgb(LAMINATE[0], LAMINATE[1], LAMINATE[2]),
            ),
        ] {
            let mut mesh = egui::Mesh::default();
            for v in &scene.body_verts {
                mesh.colored_vertex(view.to_screen(v[0], v[1]) + egui::vec2(off, off), color);
            }
            mesh.indices.extend_from_slice(&scene.body_tris);
            shapes.push(Shape::mesh(mesh));
        }
    }
    draw_edge_plating(&mut shapes, &view, &scene.board, &scene.outline);
    if scene.outline.len() >= 3 {
        let pts: Vec<Pos2> = scene
            .outline
            .iter()
            .map(|p| view.to_screen(p[0], p[1]))
            .collect();
        shapes.push(Shape::closed_line(
            pts,
            Stroke::new(
                1.5_f32,
                if allegro {
                    Color32::from_rgb(214, 190, 118)
                } else {
                    Color32::from_rgb(217, 194, 122)
                },
            ),
        ));
    }
    for slot in scene.slots.iter().filter(|s| s.len() >= 3) {
        let pts: Vec<Pos2> = slot.iter().map(|p| view.to_screen(p[0], p[1])).collect();
        shapes.push(Shape::closed_line(
            pts,
            Stroke::new(1.0_f32, Color32::from_rgb(217, 194, 122)),
        ));
    }

    // Layers back to front: bottom copper first unless viewing from below.
    let mut order: Vec<(Slot, [u8; 3])> = scene
        .layers
        .iter()
        .filter(|l| l.visible)
        .map(|l| (l.slot, l.color))
        .collect();
    let rank = |s: Slot| -> i32 {
        match s {
            // The current layer over the other copper.
            s if allegro && s == app.active => 40 * if view.flip { -1 } else { 1 },
            // Silkscreen and drawings under it, but for placing and review.
            Slot::TopSilk | Slot::BottomSilk | Slot::Mechanical if allegro && look.silk < 0.5 => {
                39 * if view.flip { -1 } else { 1 }
            }
            Slot::Copper(i) => -(i as i32),
            // Over the copper from either side.
            Slot::Vias => 50 * if view.flip { -1 } else { 1 },
            Slot::TopSilk => 100,
            Slot::Mechanical => 120,
            Slot::Keepout => 110,
            Slot::TopMask => 90,
            Slot::BottomMask => -90,
            Slot::BottomSilk => -100,
            Slot::Pours | Slot::Other => -1000,
        }
    };
    order.sort_by_key(|(s, _)| if view.flip { -rank(*s) } else { rank(*s) });
    let dim = match app.selected {
        Some(_) if allegro => 0.3,
        Some(_) => 0.2,
        None => 1.0,
    };
    // Tracks the route is pushing aside are drawn where they will go.
    // So are those that step aside for parts being dragged.
    let hand = ui.input(|i| i.modifiers.command);
    let held = match &app.moving {
        Some(m) if m.moved() => Some((m.carry(), m.flips(), m.stretch)),
        Some(_) => None,
        None => (app.edit.dragging.zip(pointer))
            .filter(|_| !app.edit.sel.parts.is_empty())
            .map(|(a, b)| {
                let (from, by) = app.edit.pull(a, b, app.grid_snap);
                (app.edit.carry(from, by), false, hand)
            }),
    };
    match held.filter(|_| app.studio.aside) {
        Some((c, flips, tracks)) => {
            let key = crate::asideview::key(scene.stamp, &c, flips, tracks);
            let (carrying, moving) = (&mut app.carrying, &app.moving);
            let sel = match moving {
                Some(_) => app.moving_with.as_ref(),
                None => Some(&app.edit.sel),
            };
            app.aside
                .keep(ui.ctx(), &scene.board, key, || match (sel, moving) {
                    (Some(sel), _) => carrying.edits(scene, sel, &c, tracks),
                    (None, Some(m)) => m.edits(&scene.board),
                    _ => Vec::new(),
                });
        }
        None => app.aside.stop(),
    }
    let shove = (app.router.active.as_ref().and_then(|a| a.shove.as_ref()))
        .or_else(|| app.aside.shown(scene.stamp));
    let shoved_away: Vec<usize> = shove.map(|s| s.remove.clone()).unwrap_or_default();
    let vias_away: Vec<usize> = shove
        .map(|s| s.vias.iter().map(|v| v.0).collect())
        .unwrap_or_default();
    let arcs_away: Vec<usize> = shove
        .map(|s| s.arcs.iter().map(|a| a.0).collect())
        .unwrap_or_default();
    // A part being dragged, and the tracks stretching to it, are drawn
    // where they go instead.
    let moving = app.moving.as_ref();
    let lifted = |p: &Prim| match moving {
        Some(m) => {
            p.component == Some(m.index as u32)
                || m.stretch
                    && matches!(p.source, Source::Track(t) if m.ends.iter().any(|e| e.0 == t))
        }
        None => false,
    };
    let tiny = 0.6 / view.scale; // skip shapes smaller than a fraction of a pixel
    let any_copper = scene
        .layers
        .iter()
        .any(|l| matches!(l.slot, Slot::Copper(_)) && l.visible);
    // A pour's colour: strength `k`, or `lit` for the selected net's own.
    let fill_tint = |color: [u8; 3], k: f32, lit: f32| {
        let of = |k| {
            let [r, g, b] = mix(base, color, k);
            Color32::from_rgb(r, g, b)
        };
        let (plain, own) = (of(k), of(lit.max(k)));
        let selected = app.selected.filter(|_| allegro);
        move |net: Option<u32>| {
            if selected.is_some() && net == selected {
                own
            } else {
                plain
            }
        }
    };
    // Planes on the other layers go first, all of them, as solid copper
    // seen through the laminate: drawn opaque so that overlapping pours
    // do not pile up into a pale wash, and under every track so inner
    // routing still shows.
    for (slot, color) in order
        .iter()
        .filter(|(s, _)| matches!(s, Slot::Copper(_)) && *s != app.active)
    {
        let k = if allegro { look.pour } else { 0.2 } * dim;
        let c = fill_tint(*color, k, 0.16);
        draw_fills(&mut shapes, scene, &view, visible, |f| {
            (f.slot == *slot).then(|| c(f.net))
        });
    }
    for (slot, color) in &order {
        // Allegro draws every visible layer solid, the active one on top.
        let alpha = match slot {
            _ if allegro => 1.0,
            Slot::Copper(_) if *slot == app.active => 0.95,
            Slot::Copper(_) => 0.6,
            _ => 0.9,
        } * dim;
        if *slot == app.active {
            // The active layer's pours: solid copper under its tracks.
            let k = if allegro { look.pour_active } else { 0.45 };
            let c = fill_tint(*color, k * dim, 0.42);
            draw_fills(&mut shapes, scene, &view, visible, |f| {
                (f.slot == *slot).then(|| c(f.net))
            });
        }
        // The active layer and the vias are drawn as solid metal: a dark
        // edge, the copper, and a lighter sheen down the middle.
        let relief = !allegro && (*slot == app.active || *slot == Slot::Vias);
        let mut metal: Vec<(&Geom, [u8; 3], f32)> = Vec::new();
        for p in scene
            .prims
            .iter()
            .filter(|p| p.slot == *slot && !(p.all_layers && p.slot != Slot::Vias))
            .filter(|p| p.slot == Slot::Vias || scene.shows(p))
            .filter(|p| !matches!(p.source, Source::Track(t) if shoved_away.contains(&t)))
            .filter(|p| !matches!(p.source, Source::Via(v) if vias_away.contains(&v)))
            .filter(|p| !matches!(p.source, Source::Arc(a) if arcs_away.contains(&a)))
            .filter(|p| !lifted(p))
        {
            let b = p.geom.bbox();
            if !overlaps(b, visible) || (b[2] - b[0] < tiny && b[3] - b[1] < tiny) {
                continue;
            }
            let (c, a) = match p.source {
                _ if allegro => {
                    let on = *slot == app.active;
                    let k = match p.source {
                        Source::Pad(_) if on => look.pins.max(look.active),
                        // Pads recede less than tracks: they are the parts.
                        Source::Pad(_) => look.copper * 1.3,
                        _ => crate::modes::strength(&look, *slot, on),
                    };
                    let c = match p.source {
                        Source::Via(vi) => via_color(scene, vi),
                        _ => *color,
                    };
                    (mix(base, c, k.min(1.0) * dim), 1.0)
                }
                Source::Via(vi) => (via_color(scene, vi), 0.95 * dim),
                _ => (*color, alpha),
            };
            if relief {
                metal.push((&p.geom, c, a));
            } else {
                draw(&mut shapes, &view, &p.geom, rgba(c, a));
            }
        }
        draw_metal(&mut shapes, &view, &metal);
        // Through-hole pads sit with the outermost visible copper, drawn once.
        let last_copper = order
            .iter()
            .rev()
            .find(|(s, _)| matches!(s, Slot::Copper(_)))
            .map(|(s, _)| *s);
        if Some(*slot) == last_copper {
            let th_color = if allegro {
                mix(base, [206, 186, 128], look.pins * dim)
            } else {
                [201, 180, 88]
            };
            let th: Vec<(&Geom, [u8; 3], f32)> = scene
                .prims
                .iter()
                .filter(|p: &&Prim| p.all_layers && p.slot != Slot::Vias && any_copper)
                .filter(|p| scene.shows(p))
                .filter(|p| !lifted(p) && overlaps(p.geom.bbox(), visible))
                .map(|p| (&p.geom, th_color, if allegro { 1.0 } else { 0.95 * dim }))
                .collect();
            if allegro {
                for (g, c, a) in &th {
                    draw(&mut shapes, &view, g, rgba(*c, *a));
                }
            } else {
                draw_metal(&mut shapes, &view, &th);
            }
        }
    }

    draw_bonds(
        &mut shapes,
        &view,
        &scene.board,
        app.bond_from.map(|f| f.0),
        app.cursor,
    );
    if let Some(s) = app.aside.shown(scene.stamp) {
        draw_pushed(&mut shapes, &view, &scene.board, s);
    }
    if let Some(m) = moving {
        match &app.moving_with {
            Some(g) => {
                let (c, fonts) = (m.carry(), ui.fonts(|f| f.clone()));
                let over = (app.carrying).draw(&mut shapes, scene, &view, g, &c, m.stretch, &fonts);
                draw_group(&mut shapes, scene, &view, g, &c);
                shapes.extend(over);
            }
            None => draw_moving(&mut shapes, scene, &view, m, &ui.fonts(|f| f.clone())),
        }
    }

    // The selected net in its layers' own colours, bright, over the rest
    // faded: its pours a tint with the tracks on them still plain (white
    // pours blanked the whole board on a click on ground).
    if let Some(n) = app.selected.filter(|_| allegro) {
        let copper = order.iter().filter(|(s, _)| matches!(s, Slot::Copper(_)));
        let (mut under, mut on): (Vec<_>, Vec<_>) = copper.partition(|(s, _)| *s != app.active);
        under.append(&mut on);
        let list = scene.by_net.get(&n).map_or(&[][..], |l| &l[..]);
        let edge = 1.5 / view.scale;
        let mut paint = |keep: &dyn Fn(&Prim) -> bool, color: [u8; 3]| {
            let own = || {
                (list.iter().map(|&i| &scene.prims[i]))
                    .filter(|p| keep(p) && (scene.shows(p) || p.slot == Slot::Vias))
                    .filter(|p| overlaps(p.geom.bbox(), visible))
            };
            for p in own() {
                let dark = rgba([8, 10, 13], 1.0);
                draw(&mut shapes, &view, &grow(&p.geom, edge), dark);
            }
            for p in own() {
                draw(&mut shapes, &view, &p.geom, rgba(color, 1.0));
            }
        };
        let through = |p: &Prim| p.all_layers || p.slot == Slot::Vias;
        for (slot, color) in &under {
            let light = tint(*color, if *slot == app.active { 0.35 } else { 0.1 });
            paint(&|p| p.slot == *slot && !through(p), light);
        }
        paint(&|p| through(p), [246, 226, 160]);
    }
    // Selected net on top, in white with a dark edge, over a veil that
    // darkens the rest; stacked pours on many-layer boards can make the
    // board so pale that white alone would not show.
    if let Some(n) = app.selected.filter(|_| !allegro) {
        shapes.push(Shape::rect_filled(
            rect,
            0.0,
            Color32::from_black_alpha(150),
        ));
        draw_fills(&mut shapes, scene, &view, visible, |f| {
            (f.net == Some(n)).then_some(Color32::from_rgba_unmultiplied(255, 255, 255, 110))
        });
        if let Some(list) = scene.by_net.get(&n) {
            let shown: Vec<&Geom> = list
                .iter()
                .map(|&i| &scene.prims[i])
                .filter(|p| scene.shows(p) || p.slot == Slot::Vias)
                .map(|p| &p.geom)
                .collect();
            let edge = 1.5 / view.scale;
            for g in &shown {
                draw(
                    &mut shapes,
                    &view,
                    &grow(g, edge),
                    Color32::from_rgb(20, 20, 28),
                );
            }
            for g in &shown {
                draw(&mut shapes, &view, g, Color32::WHITE);
            }
        }
    }
    // The clicked segment, arc or via: what Delete removes. Drawn apart
    // from its net, with handles at segment ends, as Altium shows it.
    if let Some(src @ (Source::Track(_) | Source::Arc(_) | Source::Via(_))) = app.picked {
        let pick = Color32::from_rgb(255, 196, 40);
        for p in scene.prims.iter().filter(|p| p.source == src) {
            draw(
                &mut shapes,
                &view,
                &grow(&p.geom, 1.5 / view.scale),
                Color32::from_rgb(20, 20, 28),
            );
            draw(&mut shapes, &view, &p.geom, pick);
            if let (Source::Track(_), Geom::Seg { x1, y1, x2, y2, .. }) = (src, &p.geom) {
                for (x, y) in [(*x1, *y1), (*x2, *y2)] {
                    let c = view.to_screen(x, y);
                    shapes.push(Shape::rect_filled(
                        Rect::from_center_size(c, egui::vec2(7.0, 7.0)),
                        0.0,
                        Color32::WHITE,
                    ));
                    shapes.push(Shape::rect_stroke(
                        Rect::from_center_size(c, egui::vec2(7.0, 7.0)),
                        0.0,
                        Stroke::new(1.0f32, Color32::from_rgb(20, 20, 28)),
                    ));
                }
            }
        }
    }

    // The selection, where it is or where it is being dragged.
    let drag = (app.edit.dragging.zip(pointer)).map(|(a, b)| app.edit.pull(a, b, app.grid_snap));
    let mut over = Vec::new();
    if let Some((from, by)) = drag.filter(|_| !app.edit.sel.parts.is_empty()) {
        let c = app.edit.carry(from, by);
        let tracks = ui.input(|i| i.modifiers.command);
        let fonts = ui.fonts(|f| f.clone());
        let sel = &app.edit.sel;
        over = (app.carrying).draw(&mut shapes, scene, &view, sel, &c, tracks, &fonts);
    }
    app.edit
        .draw(&mut shapes, scene, &view, drag, app.picked.is_some());
    shapes.extend(over);
    if let Some(p) = pointer {
        app.edit.draw_box(&mut shapes, &view, p);
    }
    match app.tool {
        Tool::Text => {
            if let Some([x, y]) = pointer {
                let t = app
                    .edit
                    .text_note(app.on_grid([x, y]), app.active, scene.copper_count)
                    .map(|n| n.strokes())
                    .unwrap_or_default();
                crate::editing::Editing::draw_preview(&mut shapes, &view, &t);
            }
        }
        Tool::Line => {
            if let Some(s) = snapped {
                let gold = Color32::from_rgb(255, 220, 120);
                let w = (app.lines.width as f32 * view.scale).max(1.2);
                for i in app.lines.shown(s.map(|v| v as f64)) {
                    let pts = i.points(0.3 / view.scale as f64);
                    let pts = pts
                        .iter()
                        .map(|q| view.to_screen(q[0] as f32, q[1] as f32))
                        .collect();
                    shapes.push(Shape::line(pts, Stroke::new(w, gold)));
                }
            }
        }
        Tool::Via | Tool::Pad => {
            if let Some((p, s)) = pointer.zip(snapped) {
                let [x, y] = drop_at(p, s).0.map(|v| v as f32);
                let gold = Color32::from_rgb(255, 220, 120);
                let round = |d: f64| Geom::Circle {
                    x,
                    y,
                    r: d as f32 / 2.0,
                };
                let (g, hole) = if app.tool == Tool::Via {
                    (round(app.router.via_d), app.router.via_hole)
                } else {
                    use crate::dropping::PadKind;
                    let d = &app.drop;
                    let [w, h] = d.size;
                    let g = match d.kind {
                        PadKind::Hole => round(d.mount),
                        _ if w == h && d.shape == trace_core::PadShape::Round => round(w),
                        _ => Geom::Rect {
                            x,
                            y,
                            sx: w as f32,
                            sy: h as f32,
                            rot: d.rotation as f32,
                        },
                    };
                    let hole = match d.kind {
                        PadKind::Hole => d.mount * 0.9,
                        PadKind::Through => d.hole,
                        PadKind::Surface => 0.0,
                    };
                    (g, hole)
                };
                draw(&mut shapes, &view, &g, gold.gamma_multiply(0.8));
                if hole > 0.0 {
                    draw(&mut shapes, &view, &round(hole), Color32::from_gray(20));
                }
            }
        }
        Tool::Dimension => {
            let t = app
                .edit
                .dim_note(
                    snapped.map(|p| [p[0] as f64, p[1] as f64]),
                    app.active,
                    scene.copper_count,
                )
                .map(|n| n.strokes())
                .unwrap_or_default();
            crate::editing::Editing::draw_preview(&mut shapes, &view, &t);
            app.edit.draw_dim_points(&mut shapes, &view);
        }
        _ => {}
    }

    // Part designators once zoomed in far enough to read them.
    let mut taken = crate::names::Taken::default();
    if view.scale > 0.35 {
        let font = egui::FontId::proportional((view.scale * 22.0).clamp(10.0, 14.0));
        let show_top = scene.layer_visible(Slot::Copper(0));
        let show_bottom = scene.layer_visible(Slot::Copper(scene.copper_count.saturating_sub(1)));
        // Drawings kept as parts (logos, notes) have no pads to name.
        let mut real: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
        for c in scene.board.geometry.pads.iter().filter_map(|p| p.component) {
            *real.entry(c).or_default() += 1;
        }
        for (i, c) in scene.board.components.iter().enumerate() {
            let Some(pads) = real.get(&(i as u32)) else {
                continue;
            };
            let top = c.side == trace_core::Side::Top;
            if (top && !show_top) || (!top && !show_bottom) {
                continue;
            }
            let (x, y) = match moving.filter(|m| std::ptr::eq(&scene.board.components[m.index], c))
            {
                Some(m) => (m.to.x.mil(), m.to.y.mil()),
                None => (c.x.mil(), c.y.mil()),
            };
            let mut p = view.to_screen(x as f32, y as f32);
            if *pads == 1 {
                // Clear of the net's name on its one pad.
                p.y -= 13.0;
            }
            if !rect.expand(40.0).contains(p) {
                continue;
            }
            taken.take(p, &c.designator, font.size, 0.0);
            let color = if top {
                Color32::from_gray(if allegro && look.silk < 0.5 { 205 } else { 255 })
            } else {
                Color32::from_rgb(199, 184, 255)
            };
            shapes.push(Shape::text(
                &ui.fonts(|f| f.clone()),
                p + egui::vec2(1.0, 1.0),
                egui::Align2::CENTER_CENTER,
                &c.designator,
                font.clone(),
                Color32::BLACK,
            ));
            shapes.push(Shape::text(
                &ui.fonts(|f| f.clone()),
                p,
                egui::Align2::CENTER_CENTER,
                &c.designator,
                font.clone(),
                color,
            ));
        }
    }

    let lifted_part = moving.map(|m| m.index as u32);
    let mut holes = Vec::new();
    let white_holes = allegro && app.off_board;
    draw_holes(
        &mut holes,
        scene,
        &view,
        visible,
        lifted_part,
        allegro,
        white_holes,
    );
    if let Some(m) = moving {
        // The moving part's holes, where it goes.
        let t = m.transform(&scene.board);
        for p in scene.board.geometry.pads.iter() {
            if p.component != lifted_part || p.hole.0 <= 0 {
                continue;
            }
            let c = t.xy([p.at.x.mil(), p.at.y.mil()]);
            shapes.push(Shape::circle_filled(
                view.to_screen(c[0] as f32, c[1] as f32),
                (p.hole.mil() / 2.0) as f32 * view.scale,
                if white_holes {
                    OFF_BOARD
                } else {
                    Color32::from_rgb(24, 26, 31)
                },
            ));
        }
    }
    let mut labels = Vec::new();
    crate::names::draw(
        ui,
        &mut labels,
        &mut taken,
        scene,
        &view,
        visible,
        app.active,
        lifted_part,
    );

    if matches!(app.tool, Tool::Measure | Tool::Dimension | Tool::Line) || app.measure.is_some() {
        draw_measure(ui, &mut shapes, &view, app.measure, snapped);
    }
    // A double click on text edits its words; inside a pour, a region or a
    // keepout, it opens that for editing.
    if resp.double_clicked() && app.tool == Tool::Select {
        if let Some([x, y]) = pointer {
            let text = trace_core::note::only(&scene.board, &app.edit.sel);
            let layer = crate::shapetool::layer_of(app.active);
            if text.is_some() {
                want_text = true;
            } else if app.edit.sel.is_empty() && layer.is_some() {
                let tol = 6.0 / view.scale as f64;
                let p = [x as f64, y as f64];
                if let Some(r) = trace_core::shape::pick(&scene.board, p, tol, layer) {
                    app.tool = Tool::Shape;
                    app.measure = None;
                    app.shape.reset();
                    app.shape.mode = crate::shapetool::Mode::Edit;
                    app.shape.picked = Some(r);
                    app.message = Some((
                        format!(
                            "{} picked: drag it, a corner or an edge's middle; its settings are in the Shape window. Esc goes back to Select.",
                            r.describe(&scene.board)
                        ),
                        false,
                    ));
                }
            }
        }
    }
    if app.shape.pulling && !ui.input(|i| i.pointer.primary_down()) {
        let end = snapped.map(|p| [p[0] as f64, p[1] as f64]);
        let on_layer = crate::shapetool::layer_of(app.active).is_some()
            || !matches!(
                app.shape.kind,
                trace_core::shape::Kind::Pour
                    | trace_core::shape::Kind::Region
                    | trace_core::shape::Kind::Cutout
            );
        match end {
            Some(p) if on_layer => shape_ring = app.shape.let_go(p),
            _ => {
                app.shape.reset();
                if !on_layer {
                    app.message = Some(("Choose a copper layer to draw on.".into(), true));
                }
            }
        }
    }
    if resp.double_clicked() && app.tool == Tool::Shape && shape_ring.is_none() {
        shape_ring = app.shape.finish();
    }
    if app.tool == Tool::Step {
        let to = |p: [f32; 2]| p.map(|v| v as f64);
        (app.steps).draw(
            &mut shapes,
            &view,
            &scene.board,
            snapped.map(to),
            pointer.map(to),
        );
    }
    if app.tool == Tool::Shape {
        let layer = crate::shapetool::layer_of(app.active);
        let cursor = snapped.map(|p| [p[0] as f64, p[1] as f64]);
        app.shape
            .draw(&mut shapes, &scene.board, &view, layer, cursor);
    }
    if resp.double_clicked() && app.tool == Tool::Route && pending.is_none() {
        pending = app.router.finish(&scene.board);
    }
    app.air.draw(
        &mut shapes,
        &view,
        rect,
        &crate::airlines::Now {
            selected: app.selected,
            routing: (app.router.active.as_ref()).map(|a| crate::airlines::Routing {
                nets: &a.lanes,
                tip: a.tip(),
                from: a.first_point(),
            }),
            moving: app.moving.as_ref().map(|m| m.index as u32),
        },
    );
    if app.studio.ahead {
        let first = (app.router.active.as_ref()).map_or([0.0; 2], |a| a.first_point());
        let goal = |n| app.air.goal(n, first);
        if !idle {
            (app.ahead).tick(&mut app.router, &scene.board, goal, ui.ctx());
        }
        if let Some((way, now)) = app.ahead.shown(&app.router) {
            draw_ahead(&mut shapes, scene, &view, &app.router, way, now);
        }
    }
    if let Some(a) = &app.router.active {
        draw_route(&mut shapes, &view, &app.router, a, &scene.board);
    }
    // Pads gathered for a bus, ringed.
    for (p, _) in &app.router.bus {
        shapes.push(Shape::circle_stroke(
            view.to_screen(p[0] as f32, p[1] as f32),
            7.0,
            Stroke::new(2.0_f32, Color32::from_rgb(255, 220, 120)),
        ));
    }
    if let Some(p) = &app.router.tune.preview {
        let color = if p.hit.is_some() {
            Color32::from_rgb(240, 70, 70)
        } else {
            Color32::from_rgb(255, 220, 120)
        };
        for (a, b) in p.swaps.iter().flat_map(|s| &s.1).flat_map(|q| q.chords()) {
            draw(
                &mut shapes,
                &view,
                &Geom::Seg {
                    x1: a[0] as f32,
                    y1: a[1] as f32,
                    x2: b[0] as f32,
                    y2: b[1] as f32,
                    w: p.width as f32,
                },
                color,
            );
        }
        // The length gauge beside the cursor, as Altium shows while tuning.
        if let Some(at) = resp.hover_pos() {
            tune_gauge(&mut shapes, ui, rect, at, &p.gauge, p.hit.is_some());
        }
    }

    if app.since.on {
        let now = ui.input(|i| i.time);
        app.since.draw(&mut shapes, &view, scene, now);
        if app.tool != Tool::Cut && !idle {
            if let Some(b) = app.since.strip(ui, rect, scene) {
                app.focus = Some(crate::Focus::Area(b));
            }
        }
    }

    // The Cut tool: its line on the board, and the section under it.
    if app.tool == Tool::Cut {
        if resp.drag_stopped() {
            app.cut.drop();
        }
        if let Some([x, y]) = pointer {
            // As long as a third of the view, so zooming in cuts closer.
            let span = ((visible[2] - visible[0]) as f64 / 3.0).clamp(30.0, 4000.0);
            let near = 5.0 / view.scale as f64;
            app.cut
                .follow(scene, [x as f64, y as f64], app.active, near, span);
        }
        app.cut.draw(&mut shapes, &view);
        if !idle {
            let stack = app.imp.stackup();
            if let Some(n) = app.cut.strip(ui, rect, scene, stack, app.studio.mm) {
                app.selected = Some(n);
            }
        }
    }
    // The whole board in the corner while zoomed in.
    let (mut go, mut map) = (None, Vec::new());
    if app.studio.map && app.tool != Tool::Cut && !idle {
        go = app.map.show(ui, &mut map, rect, &view, scene, app.selected);
    }

    // The net lens: the pointer at rest over copper.
    if let (true, true, Some(at), Some(p)) = (
        app.studio.lens && view.scale > 0.1,
        app.tool == Tool::Select && app.moving.is_none(),
        // Not through a window or card lying over the board.
        (resp.hover_pos()).filter(|p| ui.ctx().layer_id_at(*p) == Some(ui.layer_id())),
        pointer,
    ) {
        let still = ui.input(|i| {
            if i.pointer.any_down() {
                0.0
            } else {
                i.pointer.time_since_last_movement()
            }
        });
        if still < 0.4 {
            let wait = std::time::Duration::from_millis(420);
            ui.ctx().request_repaint_after(wait);
        } else {
            let found =
                crate::modes::lens(scene, app.imp.stackup(), p, tol, app.active, app.studio.mm);
            let mut lines = crate::modes::lens_colours(found.unwrap_or_default());
            if app.drc.markers {
                lines.extend(crate::modes::faults(scene, &app.drc.list, p, tol));
            }
            // On a layer of its own, over the holes and marks.
            let mut card = Vec::new();
            if !lines.is_empty() {
                crate::modes::lens_card(ui, &mut card, rect, at, &lines);
            }
            let top = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("net_lens"));
            ui.ctx().layer_painter(top).extend(card);
        }
    }

    // The net lit by Ctrl+click: its card in the corner, and where it runs
    // with no plane next to it.
    let lit = (app.whole_net).filter(|n| app.selected == Some(*n) && app.router.active.is_none());
    if let (true, Some([x, y])) = (idle, app.split.cross) {
        let c = view.to_screen(x, y);
        for d in [egui::vec2(9.0, 0.0), egui::vec2(0.0, 9.0)] {
            for (w, k) in [(4.0_f32, Color32::BLACK), (1.6, Color32::WHITE)] {
                shapes.push(Shape::line_segment([c - d, c + d], Stroke::new(w, k)));
            }
        }
    }
    if idle {
        // The card is in the other pane.
    } else if let Some(n) = lit {
        let key = (n, scene.stamp, app.studio.mm);
        crate::netcard::keep(&mut app.net_card, key, &scene.board, app.imp.stackup());
    } else {
        app.net_card = None;
    }
    if let Some((_, c)) = app.net_card.as_ref().filter(|_| !idle) {
        let mut marks = Vec::new();
        for [a, b] in &c.gaps {
            let ends = [*a, *b].map(|p| view.to_screen(p[0] as f32, p[1] as f32));
            let mark = Color32::from_rgb(255, 230, 0);
            for (w, c) in [(11.0_f32, Color32::BLACK), (6.0, mark)] {
                marks.push(Shape::line_segment(ends, Stroke::new(w, c)));
            }
        }
        let mut lines = c.lines.clone();
        if let Some(n) = lit {
            if app.returns.on {
                app.returns.keep(ui.ctx(), &scene.board, scene.stamp, n);
                marks = app.returns.draw(ui, &view, (scene.stamp, n), app.studio.mm);
                if let Some(f) = app.returnlist.fix((scene.stamp, n)) {
                    crate::returnview::draw_fix(&mut marks, &view, f);
                }
                lines.retain(|l| l.0 != crate::netcard::GO);
            }
            lines.extend(app.returns.lines(scene.stamp, n, app.studio.mm));
        }
        crate::netcard::show(ui, rect, marks, &lines);
    }

    // A track under way: its length, what is left, and what is wrong here.
    if let (true, Some(a), Some(at)) = (app.studio.lens, &app.router.active, resp.hover_pos()) {
        let to =
            (a.lanes.first().copied().flatten()).and_then(|n| app.air.goal(n, a.first_point()));
        let mut lines = crate::routecard::lines(
            &scene.board,
            app.imp.stackup(),
            &app.cm.set,
            &app.router,
            a,
            to,
            app.studio.mm,
        );
        let mut on_to = to;
        if app.studio.ahead {
            if let Some((way, true)) = app.ahead.shown(&app.router) {
                lines.push((
                    crate::routecard::way_text(way, app.studio.mm),
                    crate::modes::GOOD,
                ));
                on_to = way.way[0].1.get(1).copied().or(to);
            } else if let Some(why) = app.ahead.stuck(&app.router) {
                let text = match why {
                    crate::ahead::Stuck::Blocked => "No clear way on found",
                    crate::ahead::Stuck::Swapped => {
                        "The far pads are the other way round, with no room found to swap P and N"
                    }
                };
                lines.push((text.into(), crate::modes::WARN));
            }
        }
        // Clear of the track behind the cursor and of the way ahead.
        let on = |p: [f64; 2]| view.to_screen(p[0] as f32, p[1] as f32) - at;
        let mut ways = vec![on(a.bend())];
        ways.extend(on_to.map(on));
        let mut card = Vec::new();
        crate::modes::card_at(ui, &mut card, rect, at, &ways, &lines);
        let top = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("net_lens"));
        ui.ctx()
            .layer_painter(top)
            .with_clip_rect(rect)
            .extend(card);
    }

    // A part in hand: how its place suits its connections, and which way
    // they pull it.
    if let (true, Some(m), Some(at)) = (allegro && app.studio.lens, &app.moving, resp.hover_pos()) {
        if let (Some(p), Some(c)) = (m.pull(), scene.board.components.get(m.index)) {
            let mut card = Vec::new();
            let from = view.to_screen(m.to.x.mil() as f32, m.to.y.mil() as f32);
            let to = view.to_screen(p.best[0] as f32, p.best[1] as f32);
            let way = to - from;
            if p.best_len < 0.97 * p.now && way.length() > 24.0 {
                let c = crate::modes::GOOD;
                let st = Stroke::new(2.0_f32, c);
                // Off the view, the arrow still points the way.
                let tip = from + way * (1.0f32).min(260.0 / way.length());
                card.push(Shape::line_segment([from, tip], st));
                let (u, n) = (way.normalized(), way.normalized().rot90());
                for s in [-1.0, 1.0] {
                    card.push(Shape::line_segment([tip, tip - u * 10.0 + n * 5.0 * s], st));
                }
                card.push(Shape::circle_stroke(to, 9.0, st));
                card.push(Shape::circle_filled(to, 2.5, c));
            }
            let lines = crate::modes::pull_lines(&c.designator, &p, app.studio.mm);
            crate::modes::lens_card(ui, &mut card, rect, at, &lines);
            let top = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("net_lens"));
            ui.ctx()
                .layer_painter(top)
                .with_clip_rect(rect)
                .extend(card);
        }
    }

    // Rooms: a dashed outline with the room's name at its top left.
    let room_color = Color32::from_rgba_unmultiplied(200, 160, 255, 170);
    for (name, ring) in &scene.rooms {
        let mut pts: Vec<Pos2> = ring.iter().map(|p| view.to_screen(p[0], p[1])).collect();
        if pts.len() < 3 {
            continue;
        }
        let (min, max) = pts.iter().fold(
            (Pos2::new(f32::MAX, f32::MAX), Pos2::new(f32::MIN, f32::MIN)),
            |(a, b), p| (a.min(*p), b.max(*p)),
        );
        if !rect.intersects(egui::Rect::from_min_max(min, max)) {
            continue;
        }
        pts.push(pts[0]);
        shapes.extend(Shape::dashed_line(
            &pts,
            Stroke::new(1.2_f32, room_color),
            8.0,
            5.0,
        ));
        shapes.push(Shape::text(
            &ui.fonts(|f| f.clone()),
            min + egui::vec2(4.0, 3.0),
            egui::Align2::LEFT_TOP,
            name,
            egui::FontId::proportional(12.0),
            room_color,
        ));
    }

    // Steps in the board, unless that window draws every zone.
    if !(app.flex.open && app.flex.overlay) {
        let on = app.tool == Tool::Step;
        crate::steptool::marks(&mut shapes, ui, &view, &scene.board, app.steps.picked, on);
    }

    // Rigid-flex zones (flex teal, rigid grey), bends (orange, with the
    // fold line) and the flex issues found, while that window is open.
    if app.flex.open && app.flex.overlay {
        let b = &scene.board;
        let ring_pts = |r: &[trace_core::Point]| -> Vec<Pos2> {
            let mut v: Vec<Pos2> = r
                .iter()
                .map(|p| view.to_screen(p.x.mil() as f32, p.y.mil() as f32))
                .collect();
            if let Some(&f) = v.first() {
                v.push(f);
            }
            v
        };
        for z in &b.zones {
            let c = if z.flex {
                Color32::from_rgba_unmultiplied(60, 210, 200, 200)
            } else {
                Color32::from_rgba_unmultiplied(170, 170, 170, 150)
            };
            let pts = ring_pts(&z.outline);
            if pts.len() < 4 {
                continue;
            }
            shapes.extend(Shape::dashed_line(&pts, Stroke::new(1.5_f32, c), 10.0, 4.0));
            let top = pts
                .iter()
                .fold(Pos2::new(f32::MAX, f32::MAX), |a, p| a.min(*p));
            shapes.push(Shape::text(
                &ui.fonts(|f| f.clone()),
                top + egui::vec2(4.0, 3.0),
                egui::Align2::LEFT_TOP,
                &z.name,
                egui::FontId::proportional(12.0),
                c,
            ));
        }
        let bend_c = Color32::from_rgba_unmultiplied(255, 150, 60, 220);
        for (k, bd) in b.bends.iter().enumerate() {
            let pts = ring_pts(&bd.area);
            if pts.len() < 4 {
                continue;
            }
            shapes.extend(Shape::dashed_line(
                &pts,
                Stroke::new(1.5_f32, bend_c),
                6.0,
                4.0,
            ));
            let c = trace_core::flex::centroid(&bd.area);
            if let Some(d) = app.flex.axes.get(k).copied().flatten() {
                let r = bd.area.iter().fold(0.0_f64, |m, p| {
                    m.max(((p.x.mil() - c[0]).powi(2) + (p.y.mil() - c[1]).powi(2)).sqrt())
                });
                let a = view.to_screen((c[0] - d[0] * r) as f32, (c[1] - d[1] * r) as f32);
                let e = view.to_screen((c[0] + d[0] * r) as f32, (c[1] + d[1] * r) as f32);
                shapes.push(Shape::line_segment([a, e], Stroke::new(1.0_f32, bend_c)));
            }
            shapes.push(Shape::text(
                &ui.fonts(|f| f.clone()),
                view.to_screen(c[0] as f32, c[1] as f32),
                egui::Align2::CENTER_CENTER,
                format!("{} R{:.0} {:.0}°", bd.name, bd.radius.mil(), bd.angle_deg),
                egui::FontId::proportional(12.0),
                bend_c,
            ));
        }
        let st = Stroke::new(1.6_f32, Color32::from_rgb(230, 180, 70));
        for i in &app.flex.issues {
            let p = view.to_screen(i.at[0] as f32, i.at[1] as f32);
            if !rect.expand(10.0).contains(p) {
                continue;
            }
            shapes.push(Shape::circle_stroke(p, 5.0, st));
        }
    }

    // Analysis results on the board: nets in their pass/fail colour,
    // heat maps and finding markers.
    let over_nets = app.overlays.net_colours();
    if !over_nets.is_empty() {
        let colour: std::collections::HashMap<u32, Color32> = over_nets.into_iter().collect();
        // Dim the rest of the board so the coloured nets stand out.
        shapes.push(Shape::rect_filled(
            rect,
            0.0,
            Color32::from_black_alpha(120),
        ));
        let mut segs = Vec::new();
        for t in &scene.board.geometry.tracks {
            let Some(c) = t.net.and_then(|n| colour.get(&n)) else {
                continue;
            };
            let a = view.to_screen(t.start.x.mil() as f32, t.start.y.mil() as f32);
            let b = view.to_screen(t.end.x.mil() as f32, t.end.y.mil() as f32);
            if !rect.expand(20.0).intersects(Rect::from_two_pos(a, b)) {
                continue;
            }
            let w = (t.width.mil() as f32 * view.scale).max(3.0) + 2.0;
            segs.push(([a, b], w, *c));
        }
        // Outlines first, so that no outline crosses a coloured track.
        for (ab, w, _) in &segs {
            shapes.push(Shape::line_segment(
                *ab,
                Stroke::new(w + 2.0, Color32::BLACK),
            ));
        }
        for (ab, w, c) in segs {
            shapes.push(Shape::line_segment(ab, Stroke::new(w, c)));
        }
    }
    app.overlays.draw(&mut shapes, &painter, view);

    // Design rule violations, as Altium shows them: the objects in
    // violation overlaid in green, and at each violation a detail ring with
    // what was found against what the rule asks, once zoomed in.
    if app.drc.markers && !app.since.on && !app.drc.list.is_empty() {
        use trace_core::drc::Item;
        let shown = |v: &trace_core::drc::Violation| {
            !v.layer
                .is_some_and(|l| !scene.layer_visible(Slot::Copper(l)))
        };
        let mut sources: std::collections::HashSet<Source> = Default::default();
        let mut parts: std::collections::HashSet<u32> = Default::default();
        for v in app.drc.list.iter().filter(|v| shown(v)) {
            for it in v.items.iter().flatten() {
                match *it {
                    Item::Track(i) => {
                        sources.insert(Source::Track(i));
                    }
                    Item::Arc(i) => {
                        sources.insert(Source::Arc(i));
                    }
                    Item::Via(i) => {
                        sources.insert(Source::Via(i));
                    }
                    Item::Pad(i) => {
                        sources.insert(Source::Pad(i));
                    }
                    Item::Part(c) => {
                        parts.insert(c as u32);
                    }
                    Item::Polygon(_) | Item::Area(_) | Item::Bond(_) => {}
                }
            }
        }
        // Strong on the layer worked on, faint on the others.
        let fill = |k: u8| Color32::from_rgba_unmultiplied(92, 226, 110, k);
        let edge = Stroke::new(1.0_f32, crate::drc::OVERLAY);
        for p in scene.prims.iter() {
            let hit =
                sources.contains(&p.source) || p.component.is_some_and(|c| parts.contains(&c));
            if !hit
                || !overlaps(p.geom.bbox(), visible)
                || !(scene.shows(p) || p.slot == Slot::Vias)
            {
                continue;
            }
            let near = p.slot == app.active || p.all_layers || p.slot == Slot::Vias;
            draw(
                &mut shapes,
                &view,
                &p.geom,
                fill(if near { 90 } else { 36 }),
            );
            if let Geom::Circle { x, y, r } = p.geom {
                shapes.push(Shape::circle_stroke(
                    view.to_screen(x, y),
                    r * view.scale,
                    edge,
                ));
            }
        }
        let font = egui::FontId::monospace(11.0);
        for (i, v) in app.drc.list.iter().enumerate() {
            if !shown(v) {
                continue;
            }
            let p = view.to_screen(v.at[0] as f32, v.at[1] as f32);
            if !rect.expand(10.0).contains(p) {
                continue;
            }
            let big = app.drc.current == Some(i);
            let c = crate::drc::color(v.kind);
            let has_items = v.items.iter().any(|it| {
                matches!(
                    it,
                    Some(
                        Item::Track(_) | Item::Arc(_) | Item::Via(_) | Item::Pad(_) | Item::Part(_)
                    )
                )
            });
            if has_items {
                // The gap: a ring at the closest point, with the numbers.
                let r = if big { 9.0 } else { 5.0 };
                shapes.push(Shape::circle_stroke(
                    p,
                    r,
                    Stroke::new(if big { 2.5_f32 } else { 1.5_f32 }, c),
                ));
                if (view.scale > 1.0 || big) && v.need > 0.0 {
                    shapes.push(Shape::text(
                        &ui.fonts(|f| f.clone()),
                        p + egui::vec2(r + 3.0, -r - 3.0),
                        egui::Align2::LEFT_BOTTOM,
                        format!(
                            "{:.2} {} {:.2} mil",
                            v.found,
                            if v.found > v.need { ">" } else { "<" },
                            v.need
                        ),
                        font.clone(),
                        c,
                    ));
                }
            } else {
                // Nothing to overlay (an unrouted net, a pour): an X.
                let r = if big { 9.0 } else { 5.0 };
                let st = Stroke::new(if big { 2.5_f32 } else { 1.8_f32 }, c);
                shapes.push(Shape::line_segment(
                    [p + egui::vec2(-r, -r), p + egui::vec2(r, r)],
                    st,
                ));
                shapes.push(Shape::line_segment(
                    [p + egui::vec2(-r, r), p + egui::vec2(r, -r)],
                    st,
                ));
            }
        }
    }
    // The Keep-Out layer: keepout regions, a light wash and a magenta edge.
    if scene.layer_visible(Slot::Keepout) {
        let ko = Color32::from_rgb(255, 0, 255);
        draw_fills(&mut shapes, scene, &view, visible, |f| {
            (f.slot == Slot::Keepout).then_some(Color32::from_rgba_unmultiplied(255, 0, 255, 28))
        });
        for p in scene
            .board
            .geometry
            .polygons
            .iter()
            .filter(|p| p.layer.keepout().is_some() && p.outline.len() >= 3)
        {
            let pts: Vec<Pos2> = p
                .outline
                .iter()
                .map(|q| view.to_screen(q.x.mil() as f32, q.y.mil() as f32))
                .collect();
            shapes.push(Shape::closed_line(pts, Stroke::new(1.2_f32, ko)));
        }
    }
    // Solder mask openings drawn as shapes: a light wash where the copper
    // is left bare, edged in the layer's colour.
    for (slot, id) in [(Slot::TopMask, 37u8), (Slot::BottomMask, 38)] {
        if !scene.layer_visible(slot) {
            continue;
        }
        let Some(c) = scene
            .layers
            .iter()
            .find(|l| l.slot == slot)
            .map(|l| l.color)
        else {
            continue;
        };
        let edge = Color32::from_rgb(c[0], c[1], c[2]);
        draw_fills(&mut shapes, scene, &view, visible, |f| {
            (f.slot == slot).then_some(Color32::from_rgba_unmultiplied(c[0], c[1], c[2], 40))
        });
        for p in scene
            .board
            .geometry
            .polygons
            .iter()
            .filter(|p| p.layer == trace_core::LayerRef::Other(id) && p.outline.len() >= 3)
        {
            let pts: Vec<Pos2> = p
                .outline
                .iter()
                .map(|q| view.to_screen(q.x.mil() as f32, q.y.mil() as f32))
                .collect();
            shapes.push(Shape::closed_line(pts, Stroke::new(1.2_f32, edge)));
        }
    }
    if let Some([x, y]) = app.marker {
        shapes.push(Shape::circle_stroke(
            view.to_screen(x, y),
            18.0,
            Stroke::new(2.0_f32, Color32::WHITE),
        ));
    }
    painter.extend(shapes);
    painter.extend(holes);
    painter.extend(labels);
    painter.extend(map);
    if !idle {
        app.overlays.legend(ui, rect);
    }
    if let Some(p) = go {
        let scale = app.view.scale;
        app.view.center_on(p, scale);
        app.glide = None;
    }
    if let Some(ring) = shape_ring {
        app.add_shape(ring);
    }
    if want_text {
        app.edit_text();
    }
    if let Some(edits) = pending {
        if app.tool == Tool::Route {
            app.selected = None;
        }
        app.router.tune.preview = None;
        app.router.shoved = None;
        app.apply_edits(&pending_label, edits);
        if std::mem::take(&mut app.join_next) {
            app.router.history.merge_last();
        }
        app.show_wanted();
        if std::mem::take(&mut app.show_mechanical) {
            if let Some(scene) = app.scene.as_mut() {
                for l in scene
                    .layers
                    .iter_mut()
                    .filter(|l| l.slot == Slot::Mechanical)
                {
                    l.visible = true;
                }
            }
        }
    } else if let Some(edits) = app.router.shoved.take() {
        use trace_core::edit::Edit;
        let n = edits
            .iter()
            .filter(|e| matches!(e, Edit::RemoveTrack { .. }))
            .count();
        let v = edits
            .iter()
            .filter(|e| matches!(e, Edit::InsertVia { .. }))
            .count();
        let plural = |k: usize, one: &str| {
            if k == 1 {
                format!("a {one}")
            } else {
                format!("{k} {one}s")
            }
        };
        let label = match (n, v) {
            (_, 0) => format!("Pushed {} aside", plural(n, "track")),
            (0, _) => format!("Pushed {} aside", plural(v, "via")),
            _ => format!(
                "Pushed {} and {} aside",
                plural(n, "track"),
                plural(v, "via")
            ),
        };
        app.apply_edits(&label, edits);
    }
}

/// The route being drawn: fixed corners in amber, the part following the
/// cursor lighter (red where it breaks clearance), with its clearance halo.
fn draw_route(
    shapes: &mut Vec<Shape>,
    view: &View,
    r: &crate::router::Router,
    a: &crate::router::Active,
    board: &trace_core::Board,
) {
    let amber = Color32::from_rgb(255, 196, 64);
    let seg = |shapes: &mut Vec<Shape>, p: [f64; 2], q: [f64; 2], w: f64, c: Color32| {
        draw(
            shapes,
            view,
            &Geom::Seg {
                x1: p[0] as f32,
                y1: p[1] as f32,
                x2: q[0] as f32,
                y2: q[1] as f32,
                w: w as f32,
            },
            c,
        );
    };
    let halo = Color32::from_white_alpha(28);
    let bad = a.hit.is_some();
    let live = if bad {
        Color32::from_rgb(240, 70, 70)
    } else {
        Color32::from_rgb(255, 220, 120)
    };
    let layout = a.layout(r.width);
    // Clearance halo around the part following the cursor, as joined lines
    // so overlaps do not show.
    for p in layout.iter().filter(|p| p.live) {
        let ch = p.piece.chords();
        let Some(first) = ch.first() else { continue };
        let mut pts = vec![view.to_screen(first.0[0] as f32, first.0[1] as f32)];
        pts.extend(
            ch.iter()
                .map(|(_, q)| view.to_screen(q[0] as f32, q[1] as f32)),
        );
        let w = ((p.width + 2.0 * r.clearance) as f32 * view.scale).max(1.0);
        shapes.push(Shape::line(pts, Stroke::new(w, halo)));
    }
    for p in &layout {
        for (x, y) in p.piece.chords() {
            seg(shapes, x, y, p.width, if p.live { live } else { amber });
        }
    }
    // Tracks and vias pushed aside, where they will go.
    if let Some(s) = &a.shove {
        draw_pushed(shapes, view, board, s);
    }
    for (v, d, hole) in a.via_shapes() {
        let c = view.to_screen(v[0] as f32, v[1] as f32);
        shapes.push(Shape::circle_filled(
            c,
            (d / 2.0) as f32 * view.scale,
            amber,
        ));
        shapes.push(Shape::circle_filled(
            c,
            (hole / 2.0) as f32 * view.scale,
            Color32::from_rgb(20, 20, 24),
        ));
    }
    if let Some(h) = &a.hit {
        shapes.push(Shape::circle_stroke(
            view.to_screen(h.near[0] as f32, h.near[1] as f32),
            14.0,
            Stroke::new(2.0_f32, Color32::from_rgb(240, 70, 70)),
        ));
    }
}

/// Adds the visible pours that `color_of` gives a colour to, as one mesh.
fn draw_fills(
    shapes: &mut Vec<Shape>,
    scene: &Scene,
    view: &View,
    visible: [f32; 4],
    color_of: impl Fn(&crate::scene::Fill) -> Option<Color32>,
) {
    let mut mesh = egui::Mesh::default();
    for f in &scene.fills {
        if !overlaps(f.bbox, visible) || !scene.fill_shows(f) {
            continue;
        }
        let Some(color) = color_of(f) else { continue };
        let base = mesh.vertices.len() as u32;
        for v in &scene.fill_verts[f.verts.clone()] {
            mesh.colored_vertex(view.to_screen(v[0], v[1]), color);
        }
        mesh.indices
            .extend(scene.fill_tris[f.tris.clone()].iter().map(|&i| base + i));
    }
    if !mesh.indices.is_empty() {
        shapes.push(Shape::mesh(mesh));
    }
}

/// The measurement line, its end markers and a label with the distance.
fn draw_measure(
    ui: &egui::Ui,
    shapes: &mut Vec<Shape>,
    view: &View,
    measure: Option<Measure>,
    cursor: Option<[f32; 2]>,
) {
    let stroke = Stroke::new(1.5_f32, MEASURE);
    let mark = |shapes: &mut Vec<Shape>, p: Pos2| {
        shapes.push(Shape::circle_stroke(p, 5.0, stroke));
        shapes.push(Shape::line_segment(
            [p - egui::vec2(8.0, 0.0), p + egui::vec2(8.0, 0.0)],
            stroke,
        ));
        shapes.push(Shape::line_segment(
            [p - egui::vec2(0.0, 8.0), p + egui::vec2(0.0, 8.0)],
            stroke,
        ));
    };
    let Some(m) = measure else {
        if let Some([x, y]) = cursor {
            mark(shapes, view.to_screen(x, y));
        }
        return;
    };
    let Some(b) = m.b.or(cursor) else { return };
    let (pa, pb) = (view.to_screen(m.a[0], m.a[1]), view.to_screen(b[0], b[1]));
    // Dashed guides for the x and y legs, then the direct line.
    let corner = view.to_screen(b[0], m.a[1]);
    let guide = Stroke::new(1.0_f32, MEASURE.gamma_multiply(0.5));
    shapes.extend(Shape::dashed_line(&[pa, corner, pb], guide, 5.0, 4.0));
    shapes.push(Shape::line_segment([pa, pb], stroke));
    mark(shapes, pa);
    mark(shapes, pb);
    let (dx, dy) = (b[0] - m.a[0], b[1] - m.a[1]);
    let d = dx.hypot(dy);
    let text = format!(
        "{d:.2} mil  ·  {:.4} mm\nΔx {:.2}   Δy {:.2} mil",
        d * 0.0254,
        dx.abs(),
        dy.abs()
    );
    let font = egui::FontId::proportional(13.0);
    let galley = ui.fonts(|f| f.layout_no_wrap(text, font, Color32::BLACK));
    let size = galley.size();
    // Beside the middle of the line, kept inside the canvas.
    let mid = pa + (pb - pa) / 2.0 + egui::vec2(12.0, -size.y - 12.0);
    let area = view.rect.shrink(8.0);
    let at = Pos2::new(
        mid.x
            .clamp(area.min.x, (area.max.x - size.x).max(area.min.x)),
        mid.y
            .clamp(area.min.y, (area.max.y - size.y).max(area.min.y)),
    );
    shapes.push(Shape::rect_filled(
        Rect::from_min_size(at, size).expand(5.0),
        4.0,
        MEASURE,
    ));
    shapes.push(Shape::galley(at, galley, Color32::BLACK));
}

/// Colour of a via: gold for through vias, and one colour per layer span
/// for blind and buried ones, so staggered vias are told apart at a glance.
fn via_color(scene: &Scene, vi: usize) -> [u8; 3] {
    const SPANS: [[u8; 3]; 8] = [
        [236, 112, 99],
        [93, 173, 226],
        [88, 214, 141],
        [245, 176, 65],
        [175, 122, 197],
        [72, 201, 176],
        [240, 98, 146],
        [149, 165, 166],
    ];
    let v = &scene.board.geometry.vias[vi];
    let (a, z) = (v.from_layer.min(v.to_layer), v.from_layer.max(v.to_layer));
    let last = scene.copper_count.saturating_sub(1);
    if a == 0 && z >= last {
        scene.color_of(Slot::Vias)
    } else {
        SPANS[(a as usize * 7 + z as usize * 3) % SPANS.len()]
    }
}

/// What is off the board (and through its holes) in the Allegro look.
const OFF_BOARD: Color32 = Color32::from_rgb(236, 236, 236);

/// Drill holes of vias and through-hole pads, once they are a few pixels across.
fn draw_holes(
    shapes: &mut Vec<Shape>,
    scene: &Scene,
    view: &View,
    visible: [f32; 4],
    lifted: Option<u32>,
    flat: bool,
    white: bool,
) {
    // A hole goes through the board: off-board white when that is shown.
    let hole_color = if white {
        OFF_BOARD
    } else if flat {
        Color32::BLACK
    } else {
        Color32::from_rgb(58, 54, 46)
    };
    let g = &scene.board.geometry;
    let vias_on = scene.layer_visible(Slot::Vias);
    for p in scene
        .prims
        .iter()
        .filter(|p| lifted.is_none() || p.component != lifted)
    {
        let (at, hole) = match p.source {
            Source::Via(vi) if vias_on => (g.vias[vi].at, g.vias[vi].hole),
            Source::Pad(pi) if p.all_layers && scene.shows(p) => (g.pads[pi].at, g.pads[pi].hole),
            _ => continue,
        };
        let r = hole.mil() as f32 / 2.0;
        if r * view.scale < 1.2 {
            continue;
        }
        let (x, y) = (at.x.mil() as f32, at.y.mil() as f32);
        if !overlaps([x - r, y - r, x + r, y + r], visible) {
            continue;
        }
        // A slot: a hole drawn as a capsule, its length along its turn.
        // (Holes are painted after the copper and overlays, as Altium
        // shows them, and the pad names over them.)
        if let Source::Pad(pi) = p.source {
            let f = &g.pads[pi].fab;
            if f.slot.0 > hole.0 {
                let half = (f.slot.mil() as f32 - 2.0 * r) / 2.0;
                let (s, c) = (f.slot_deg as f32).to_radians().sin_cos();
                // One convex outline: two half circles joined.
                let mut pts = Vec::with_capacity(34);
                for (end, from) in [(half, -90.0f32), (-half, 90.0)] {
                    let (ex, ey) = (x + end * c, y + end * s);
                    for k in 0..=16 {
                        let t = (from + 180.0 * k as f32 / 16.0).to_radians() + s.atan2(c);
                        pts.push(view.to_screen(ex + r * t.cos(), ey + r * t.sin()));
                    }
                }
                shapes.push(Shape::convex_polygon(pts, hole_color, Stroke::NONE));
                continue;
            }
        }
        // The plated wall catches the light round the rim; the bore gets
        // darker towards the bottom.
        let (c, rs) = (view.to_screen(x, y), r * view.scale);
        shapes.push(Shape::circle_filled(c, rs, hole_color));
        if rs > 2.5 && !flat {
            shapes.push(Shape::circle_filled(
                c,
                rs * 0.78,
                Color32::from_rgb(24, 24, 26),
            ));
            shapes.push(Shape::circle_filled(
                c,
                rs * 0.5,
                Color32::from_rgb(6, 6, 8),
            ));
        }
        // A backdrilled via: a ring the size of the backdrill.
        if let Source::Via(vi) = p.source {
            let f = &g.vias[vi].fab;
            if let Some(d) = f
                .back_top
                .or(f.back_bottom)
                .map(|b| b.diameter.mil() as f32)
            {
                shapes.push(Shape::circle_stroke(
                    view.to_screen(x, y),
                    d / 2.0 * view.scale,
                    Stroke::new(1.5_f32, BACKDRILL),
                ));
            }
        }
    }
}

/// Ring drawn round backdrilled vias.
const BACKDRILL: Color32 = Color32::from_rgb(150, 230, 150);

/// Text centred on `at`, turned by `angle` radians (screen).
pub(crate) fn label(
    ui: &egui::Ui,
    shapes: &mut Vec<Shape>,
    at: Pos2,
    text: &str,
    px: f32,
    angle: f32,
    color: Color32,
) {
    let galley =
        ui.fonts(|f| f.layout_no_wrap(text.to_string(), egui::FontId::proportional(px), color));
    let half = galley.size() / 2.0;
    let (s, c) = angle.sin_cos();
    let off = egui::vec2(-half.x * c + half.y * s, -half.x * s - half.y * c);
    shapes.push(Shape::Text(
        egui::epaint::TextShape::new(at + off, galley, color).with_angle(angle),
    ));
}

/// The partner's pad nearest a pad of a pair, on the routing layer.
fn partner_pad(
    board: &trace_core::Board,
    at: [f64; 2],
    net: Option<u32>,
    layer: u8,
    reach: f64,
) -> Option<[f64; 2]> {
    let net = net?;
    board
        .geometry
        .pads
        .iter()
        .filter(|p| {
            p.net == Some(net)
                && match p.layer {
                    trace_core::LayerRef::Copper(l) => l == layer,
                    trace_core::LayerRef::AllCopper => true,
                    _ => false,
                }
        })
        .map(|p| [p.at.x.mil(), p.at.y.mil()])
        .map(|p| ((p[0] - at[0]).hypot(p[1] - at[1]), p))
        .filter(|(d, _)| *d < reach)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, p)| p)
}

/// When `net` belongs to a differential pair whose partner has a pad next
/// to `at`, the pair's sizes per layer and where the partner starts.
fn pair_start(
    router: &crate::router::Router,
    imp: &mut crate::imp::Imp,
    scene: &Scene,
    at: [f64; 2],
    net: u32,
    layer: u8,
) -> Option<(crate::router::PairInfo, [f64; 2])> {
    let name = &scene.board.nets.get(net as usize)?.name;
    let (pair, partner) = scene.pair_of.get(name)?;
    let partner = *scene.net_by_name.get(partner)?;
    let b = partner_pad(&scene.board, at, Some(partner), layer, 400.0)?;
    let fallback = (router.width, router.width.max(router.clearance));
    // The pair's Differential Pairs Routing rule first, layer by layer;
    // then the width and gap the Impedance window works out.
    let rules = router
        .rule_sizes
        .then(|| trace_core::rules::Resolver::new(&scene.board));
    let sizes = imp
        .pair_sizes(name, scene.copper_count as usize)
        .into_iter()
        .enumerate()
        .map(|(l, s)| {
            rules
                .as_ref()
                .and_then(|r| r.pair(net, l as u8))
                .map(|(wg, _)| wg)
                .or(s)
                .unwrap_or(fallback)
        })
        .collect();
    Some((
        crate::router::PairInfo {
            name: pair.clone(),
            partner: Some(partner),
            sizes,
        },
        b,
    ))
}

/// The tuning gauge: a box beside the cursor with the length (or skew)
/// now, with the bumps placed, and the goal, over a bar that fills as
/// the goal is reached; green within tolerance, amber short, red when the
/// bumps would break clearance or overshoot.
fn tune_gauge(
    shapes: &mut Vec<Shape>,
    ui: &egui::Ui,
    area: egui::Rect,
    at: Pos2,
    g: &crate::router::Gauge,
    hit: bool,
) {
    let fonts = ui.fonts(|f| f.clone());
    let text = g.text();
    let galley = fonts.layout_no_wrap(text.clone(), egui::FontId::monospace(12.0), Color32::WHITE);
    let pad = 6.0;
    let w = galley.size().x + 2.0 * pad;
    let h = galley.size().y + 2.0 * pad + 8.0;
    let size = egui::vec2(w.max(160.0), h);
    // On the other side of the cursor where it would leave the canvas.
    let side = |at: f32, size: f32, end: f32| {
        if at + 18.0 + size > end {
            at - 18.0 - size
        } else {
            at + 18.0
        }
    };
    let min = egui::pos2(
        side(at.x, size.x, area.max.x),
        side(at.y, size.y, area.max.y),
    );
    let r = egui::Rect::from_min_size(min, size);
    let over = !g.phase && g.after > g.goal + g.tol.max(0.5);
    let color = if hit || over {
        Color32::from_rgb(240, 80, 70)
    } else if g.ok() {
        Color32::from_rgb(90, 210, 120)
    } else {
        Color32::from_rgb(255, 200, 80)
    };
    shapes.push(Shape::rect_filled(
        r,
        4.0,
        Color32::from_rgba_unmultiplied(20, 22, 28, 225),
    ));
    shapes.push(Shape::rect_stroke(r, 4.0, Stroke::new(1.0_f32, color)));
    shapes.push(Shape::galley(
        r.min + egui::vec2(pad, pad),
        galley,
        Color32::WHITE,
    ));
    let bar = egui::Rect::from_min_size(
        egui::pos2(r.min.x + pad, r.max.y - pad - 5.0),
        egui::vec2(r.width() - 2.0 * pad, 5.0),
    );
    shapes.push(Shape::rect_filled(bar, 2.0, Color32::from_gray(60)));
    let f = (g.progress().min(1.0)) as f32;
    let mut fill = bar;
    fill.set_width(bar.width() * f);
    shapes.push(Shape::rect_filled(fill, 2.0, color));
}

/// Works out the tuning bumps for track or arc `ti` in the tuning mode chosen:
/// meanders that bring its net (or its pair's mean) to the target, or
/// phase bumps that bring its pair's skew to zero.
fn tune_preview(
    router: &mut crate::router::Router,
    cm: &mut crate::cm::Cm,
    scene: &Scene,
    ti: trace_core::bus::Old,
    cursor: [f64; 2],
) {
    use crate::router::{Gauge, TuneMode, TunePreview};
    use trace_core::bus::{self, TuneOpts};
    let board = &scene.board;
    let Some(run) = bus::run_of(board, ti) else {
        return;
    };
    let layer = run.layer;
    let Some(net) = run.net else {
        router.message = Some("That track has no net.".into());
        return;
    };
    let name = |n: u32| board.nets[n as usize].name.clone();
    let len = |n: u32| board.net_length(n).mil();
    let length = len(net);
    let width = run.width;
    // The pair the net is a leg of: (pair name, positive, negative, partner).
    let pair = scene.pair_of.get(&name(net)).and_then(|(pname, _)| {
        let d = board.diff_pairs.iter().find(|d| &d.name == pname)?;
        let p = *scene.net_by_name.get(&d.positive)?;
        let n = *scene.net_by_name.get(&d.negative)?;
        Some((pname.clone(), p, n, if p == net { n } else { p }))
    });
    let (tol, max_skew) = cm.tune_limits(board, net);
    let mode = router.tune.mode;
    let space = if router.tune.space > 0.0 {
        router.tune.space
    } else {
        4.0 * width
    };
    let clearance = router.clearance;
    let opts = TuneOpts {
        amp: router.tune.amp,
        space: Some(space),
        clearance,
        shape: router.tune.style,
    };
    if mode != TuneMode::Single && pair.is_none() {
        router.message = Some(format!(
            "{} is not a leg of a differential pair; pick Net length to tune it alone.",
            name(net)
        ));
        return;
    }
    // The target length from the box or the Constraint Manager.
    let target_of = |cm: &mut crate::cm::Cm, n: u32, partner: bool| match router.tune.target {
        Some(v) => Some((v, "your target".to_string())),
        None => cm.tune_target(board, n, (layer, width), partner),
    };
    let preview = match (mode, &pair) {
        (TuneMode::Phase, Some((pname, p, n, partner))) => {
            let other = len(*partner);
            let need = other - length;
            if need <= 0.5 {
                router.message = Some(format!(
                    "{} is the longer leg of {pname} ({:.1} vs {:.1} mil); point at {} to phase tune it.",
                    name(net),
                    length,
                    other,
                    name(*partner)
                ));
                return;
            }
            let amp = if router.tune.phase_amp > 0.0 {
                router.tune.phase_amp
            } else {
                3.0 * width
            };
            let flip = bus::away_from(board, ti, *partner).unwrap_or(false) ^ router.tune.flip;
            let obstacles = router.obstacles(board);
            let Some((swaps, added, hit)) = bus::bumps_round(
                board,
                obstacles,
                (net, clearance),
                ti,
                cursor,
                need,
                (amp, space, flip, opts.shape),
            ) else {
                return;
            };
            let skew = len(*p) - len(*n);
            let after = skew + if net == *p { added } else { -added };
            TunePreview {
                layer,
                net,
                width,
                swaps,
                added,
                length,
                target: other,
                why: format!("partner {}", name(*partner)),
                hit,
                gauge: Gauge {
                    title: pname.clone(),
                    before: skew,
                    after,
                    goal: 0.0,
                    tol: max_skew.unwrap_or(0.5),
                    skew: Some((skew, after)),
                    max_skew,
                    phase: true,
                },
            }
        }
        (TuneMode::Pair, Some((pname, p, n, _))) => {
            let mean = (len(*p) + len(*n)) / 2.0;
            let best = [*p, *n]
                .into_iter()
                .filter_map(|x| target_of(cm, x, false))
                .max_by(|x, y| x.0.total_cmp(&y.0));
            let Some((target, why)) = best else {
                router.message = Some(format!(
                    "No Constraint Manager group gives {pname} a length; tick Target and type one."
                ));
                return;
            };
            let need = target - mean;
            if need <= 0.5 {
                router.message = Some(format!(
                    "{pname} is {mean:.1} mil (mean), already at its target of {target:.1} mil ({why})."
                ));
                return;
            }
            let flip = router.tune.flip;
            let obstacles = router.obstacles(board);
            let Some((swaps, (ap, an))) =
                bus::tune_pair_at(board, obstacles, (*p, *n), ti, need, flip, &opts)
            else {
                router.message = Some(format!(
                    "No room for {pname} meanders here on this side: Space tries the other side, \
                     or lower Height. The pair must run side by side along this track."
                ));
                return;
            };
            let skew = len(*p) - len(*n);
            let added = (ap + an) / 2.0;
            TunePreview {
                layer,
                net,
                width,
                swaps,
                added,
                length: mean,
                target,
                why,
                hit: None,
                gauge: Gauge {
                    title: pname.clone(),
                    before: mean,
                    after: mean + added,
                    goal: target,
                    tol: tol.unwrap_or(0.0),
                    skew: Some((skew, skew + ap - an)),
                    max_skew,
                    phase: false,
                },
            }
        }
        _ => {
            let found = target_of(cm, net, true).or_else(|| {
                // A pair net with no rule: match its partner.
                let (_, _, _, partner) = pair.as_ref()?;
                Some((len(*partner), format!("partner {}", name(*partner))))
            });
            let Some((target, why)) = found else {
                router.message = Some(format!(
                    "No Constraint Manager group gives {} a length; tick Target and type one.",
                    name(net)
                ));
                return;
            };
            let extra = target - length;
            if extra <= 0.5 {
                router.message = Some(format!(
                    "{} is {:.1} mil, already at its target of {:.1} mil ({why}).",
                    name(net),
                    length,
                    target
                ));
                return;
            }
            // A pair leg tuned alone bumps away from its partner first.
            let away = pair
                .as_ref()
                .and_then(|(_, _, _, q)| bus::away_from(board, ti, *q))
                .unwrap_or(false);
            let flip = away ^ router.tune.flip;
            let obstacles = router.obstacles(board);
            let Some((swaps, added, hit)) = bus::bumps_round(
                board,
                obstacles,
                (net, clearance),
                ti,
                cursor,
                extra,
                (opts.amp, space, flip, opts.shape),
            ) else {
                return;
            };
            let skew = pair.as_ref().map(|(_, p, n, _)| {
                let s = len(*p) - len(*n);
                (s, s + if net == *p { added } else { -added })
            });
            TunePreview {
                layer,
                net,
                width,
                swaps,
                added,
                length,
                target,
                why,
                hit,
                gauge: Gauge {
                    title: name(net),
                    before: length,
                    after: length + added,
                    goal: target,
                    tol: tol.unwrap_or(0.0),
                    skew,
                    max_skew,
                    phase: false,
                },
            }
        }
    };
    router.message = None;
    router.tune.preview = Some(preview);
}

/// A group moved in the 3D view where it will go.
fn draw_group(
    shapes: &mut Vec<Shape>,
    scene: &Scene,
    view: &View,
    group: &trace_core::select::Sel,
    c: &trace_core::select::Carry,
) {
    for p in (scene.prims.iter()).filter(|p| crate::editing::holds(group, p)) {
        let geom = crate::editing::carried(&p.geom, c);
        let on = scene.layers.iter().find(|l| l.slot == p.slot);
        let color = match on {
            _ if p.all_layers => [201, 180, 88],
            Some(l) if l.visible => l.color,
            _ => continue,
        };
        draw(shapes, view, &geom, rgba(color, 0.95));
    }
}

/// The part being dragged where it will go, the tracks that stretch to
/// it, and its ratsnest.
/// Tracks and vias that go aside, where they will be.
fn draw_pushed(shapes: &mut Vec<Shape>, view: &View, board: &Board, s: &trace_core::push::Pushed) {
    let seg = |shapes: &mut Vec<Shape>, p: [f64; 2], q: [f64; 2], w: f64, c: Color32| {
        draw(
            shapes,
            view,
            &Geom::Seg {
                x1: p[0] as f32,
                y1: p[1] as f32,
                x2: q[0] as f32,
                y2: q[1] as f32,
                w: w as f32,
            },
            c,
        );
    };
    let pushed = Color32::from_rgb(110, 200, 255);
    for t in &s.add {
        seg(
            shapes,
            [t.start.x.mil(), t.start.y.mil()],
            [t.end.x.mil(), t.end.y.mil()],
            t.width.mil(),
            pushed,
        );
    }
    for &(ai, _) in &s.arcs {
        let Some(arc) = s.arc(board, ai) else {
            continue;
        };
        let (c, r) = ([arc.center.x.mil(), arc.center.y.mil()], arc.radius.mil());
        let mut sweep = (arc.end_deg - arc.start_deg).rem_euclid(360.0);
        if sweep == 0.0 {
            sweep = 360.0;
        }
        let n = (sweep / 5.0).ceil().max(1.0) as usize;
        let at = |i: usize| {
            let t = (arc.start_deg + sweep * i as f64 / n as f64).to_radians();
            [c[0] + r * t.cos(), c[1] + r * t.sin()]
        };
        for i in 0..n {
            seg(shapes, at(i), at(i + 1), arc.width.mil(), pushed);
        }
    }
    for &(vi, at) in &s.vias {
        let Some(v) = board.geometry.vias.get(vi) else {
            continue;
        };
        let c = view.to_screen(at[0] as f32, at[1] as f32);
        shapes.push(Shape::circle_filled(
            c,
            (v.diameter.mil() / 2.0) as f32 * view.scale,
            pushed,
        ));
        shapes.push(Shape::circle_filled(
            c,
            (v.hole.mil() / 2.0) as f32 * view.scale,
            Color32::from_rgb(20, 20, 24),
        ));
    }
}

fn draw_moving(
    shapes: &mut Vec<Shape>,
    scene: &Scene,
    view: &View,
    m: &crate::placing::Moving,
    fonts: &egui::epaint::Fonts,
) {
    let board = &scene.board;
    let t = m.transform(board);
    let color_of = |slot: Slot| -> Option<Color32> {
        let l = scene.layers.iter().find(|l| l.slot == slot)?;
        l.visible.then(|| rgba(l.color, 0.95))
    };
    let slot_after = |s: Slot| match s {
        Slot::Copper(i) => Slot::Copper(t.copper(i)),
        Slot::TopSilk if t.flips() => Slot::BottomSilk,
        Slot::BottomSilk if t.flips() => Slot::TopSilk,
        other => other,
    };
    let at = |x: f32, y: f32| {
        let q = t.xy([x as f64, y as f64]);
        (q[0] as f32, q[1] as f32)
    };
    // The clearance halo goes under the part, its label over it.
    let own = std::collections::BTreeSet::from([m.index]);
    let halo = Halo {
        index: m.index,
        room: m.room.as_ref(),
        gaps: &m.pad_gap,
        with: &own,
        flips: t.flips(),
        xy: &|p| t.xy(p),
        angle: &|a| t.angle(a),
        copper: &|l| t.copper(l),
        goes: &|q| q.component == Some(m.index as u32),
    };
    let label = draw_clearance(shapes, scene, view, &halo, fonts);
    for p in scene
        .prims
        .iter()
        .filter(|p| p.component == Some(m.index as u32))
    {
        let geom = match p.geom {
            Geom::Seg { x1, y1, x2, y2, w } => {
                let ((x1, y1), (x2, y2)) = (at(x1, y1), at(x2, y2));
                Geom::Seg { x1, y1, x2, y2, w }
            }
            Geom::Circle { x, y, r } => {
                let (x, y) = at(x, y);
                Geom::Circle { x, y, r }
            }
            Geom::Rect { x, y, sx, sy, rot } => {
                let (x, y) = at(x, y);
                let rot = t.angle(rot as f64) as f32;
                Geom::Rect { x, y, sx, sy, rot }
            }
        };
        let color = if p.all_layers {
            Some(rgba([201, 180, 88], 0.95))
        } else {
            color_of(slot_after(p.slot))
        };
        if let Some(c) = color {
            draw(shapes, view, &geom, c);
        }
    }
    shapes.extend(label);
    let (changed, bends) = m.dragged(board);
    for tr in changed.into_iter().map(|e| e.1).chain(bends) {
        let LayerRef::Copper(l) = tr.layer else {
            continue;
        };
        if let Some(c) = color_of(Slot::Copper(l)) {
            let g = Geom::Seg {
                x1: tr.start.x.mil() as f32,
                y1: tr.start.y.mil() as f32,
                x2: tr.end.x.mil() as f32,
                y2: tr.end.y.mil() as f32,
                w: tr.width.mil() as f32,
            };
            draw(shapes, view, &g, c);
        }
    }
    let rats = Stroke::new(1.0_f32, Color32::from_rgb(200, 215, 230));
    for (a, b) in m.ratsnest(board) {
        shapes.push(Shape::line_segment(
            [
                view.to_screen(a[0] as f32, a[1] as f32),
                view.to_screen(b[0] as f32, b[1] as f32),
            ],
            rats,
        ));
    }
    draw_guides(shapes, view, &m.guides, fonts);
}

/// What Ctrl+click says of the net it lights.
fn whole_net(board: &trace_core::Board, n: u32) -> String {
    let g = &board.geometry;
    let count = |k: usize, one: &str| format!("{k} {one}{}", if k == 1 { "" } else { "s" });
    format!(
        "{}: {:.0} mil of track, {}, {}. Ctrl+click it again to clear; Shift+click adds to a selection.",
        board.nets.get(n as usize).map_or("No net", |x| &x.name),
        board.net_length(n).mil(),
        count(g.pads.iter().filter(|p| p.net == Some(n)).count(), "pad"),
        count(g.vias.iter().filter(|v| v.net == Some(n)).count(), "via"),
    )
}

/// The way ahead: thin copper and a dashed middle in each layer's colour,
/// with rings for its vias. Fainter while a newer one is looked for.
fn draw_ahead(
    shapes: &mut Vec<Shape>,
    scene: &Scene,
    view: &View,
    r: &crate::router::Router,
    found: &crate::ahead::Found,
    now: bool,
) {
    let k = if now { 1.0 } else { 0.45 };
    let w = r.current_width() as f32 * view.scale;
    let at = |p: &[f64; 2]| view.to_screen(p[0] as f32, p[1] as f32);
    let color = |layer: u8| {
        (scene.layers.iter())
            .find(|l| l.slot == Slot::Copper(layer))
            .map_or([220, 220, 220], |l| l.color)
    };
    if let Some(pair) = &found.pair {
        for p in pair.layout(r.width) {
            let pts: Vec<Pos2> = (p.piece.chords().iter())
                .flat_map(|(a, b)| [at(a), at(b)])
                .collect();
            let w = (p.width as f32 * view.scale).max(1.5);
            shapes.push(Shape::line(
                pts,
                Stroke::new(w, rgba(color(p.layer), 0.45 * k)),
            ));
        }
        for (p, d, _) in pair.via_shapes() {
            let st = Stroke::new(1.5_f32, Color32::WHITE.gamma_multiply(0.8 * k));
            let r = (d as f32 * view.scale / 2.0).max(3.0);
            shapes.push(Shape::circle_stroke(at(&p), r, st));
        }
        let st = Stroke::new(1.0_f32, Color32::WHITE.gamma_multiply(0.7 * k));
        for (_, run) in &found.way {
            let pts: Vec<Pos2> = run.iter().map(at).collect();
            shapes.extend(Shape::dashed_line(&pts, st, 6.0, 6.0));
        }
        return;
    }
    for (i, (layer, run)) in found.way.iter().enumerate() {
        let c = color(*layer);
        let pts: Vec<Pos2> = run.iter().map(at).collect();
        let body = Stroke::new(w.max(2.0), rgba(c, 0.30 * k));
        shapes.push(Shape::line(pts.clone(), body));
        let mid = Stroke::new(1.5_f32, Color32::WHITE.gamma_multiply(0.8 * k));
        shapes.extend(Shape::dashed_line(&pts, mid, 7.0, 5.0));
        if let (true, Some(p)) = (i > 0, pts.first()) {
            let d = r.via_d as f32 * view.scale;
            shapes.push(Shape::circle_stroke(*p, (d / 2.0).max(4.0), mid));
        }
    }
}

/// The lines a dragged part has fallen into, and the equal gaps of its row.
fn draw_guides(
    shapes: &mut Vec<Shape>,
    view: &View,
    guides: &[crate::guides::Guide],
    fonts: &egui::epaint::Fonts,
) {
    use crate::guides::Kind;
    let at = |p: [f64; 2]| view.to_screen(p[0] as f32, p[1] as f32);
    for g in guides {
        let (a, b) = (at(g.ends[0]), at(g.ends[1]));
        let c = match g.kind {
            Kind::Line => Color32::from_rgb(255, 92, 205),
            Kind::Pin => crate::modes::GOOD,
            Kind::Gap => crate::modes::WARN,
        };
        let st = Stroke::new(1.5_f32, c);
        shapes.push(Shape::line_segment([a, b], st));
        if g.kind != Kind::Gap {
            continue;
        }
        let n = (b - a).normalized().rot90() * 5.0;
        for p in [a, b] {
            shapes.push(Shape::line_segment([p - n, p + n], st));
        }
        let font = egui::FontId::proportional(12.0);
        let t = fonts.layout_no_wrap(format!("{:.1}", g.size), font, c);
        let mid = a + (b - a) / 2.0 - egui::vec2(t.size().x / 2.0, t.size().y + 3.0);
        let back = Rect::from_min_size(mid, t.size()).expand(2.0);
        shapes.push(Shape::rect_filled(
            back,
            3.0,
            Color32::from_black_alpha(200),
        ));
        shapes.push(Shape::galley(mid, t, c));
    }
}

/// Bond wires, seen from above: the wire (at least 1.5 px), a ball at the
/// die end, a wedge at the board end; and the one being placed, from its
/// first end to the cursor.
fn draw_bonds(
    shapes: &mut Vec<Shape>,
    view: &View,
    board: &trace_core::Board,
    placing: Option<trace_core::Point>,
    cursor: Option<[f32; 2]>,
) {
    let gold = Color32::from_rgb(232, 190, 90);
    let s = |p: trace_core::Point| view.to_screen(p.x.mil() as f32, p.y.mil() as f32);
    for w in &board.bonds {
        let d = (w.diameter.mil() as f32 * view.scale).max(1.5);
        let c = match w.metal {
            trace_core::BondMetal::Gold => gold,
            trace_core::BondMetal::Aluminium => Color32::from_rgb(205, 208, 214),
            trace_core::BondMetal::Copper => Color32::from_rgb(220, 130, 80),
        };
        let (a, b) = (s(w.from), s(w.to));
        shapes.push(Shape::line_segment([a, b], Stroke::new(d, c)));
        shapes.push(Shape::circle_filled(a, (d * 1.25).max(2.5), c));
        let dir = (b - a).normalized() * (d * 1.5).max(3.0);
        shapes.push(Shape::line_segment(
            [b - dir, b],
            Stroke::new((d * 2.0).max(3.0), c),
        ));
    }
    if let (Some(a), Some(c)) = (placing, cursor) {
        let a = s(a);
        let b = view.to_screen(c[0], c[1]);
        shapes.push(Shape::line_segment([a, b], Stroke::new(1.5_f32, gold)));
        shapes.push(Shape::circle_filled(a, 3.0, gold));
    }
}

/// Plated runs of the board's edge: the plating just outside the outline
/// (6 mil, at least 4 px wide) and its bare gold band on the faces, `band`
/// in from the edge.
fn draw_edge_plating(
    shapes: &mut Vec<Shape>,
    view: &View,
    board: &trace_core::Board,
    outline: &[[f32; 2]],
) {
    if board.edge_plating.is_empty() {
        return;
    }
    let n = outline.len();
    let area: f32 = (0..n)
        .map(|i| {
            let (a, b) = (outline[i], outline[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum();
    // Outward is to the right of the outline's run when it goes
    // anticlockwise.
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    let w = (6.0 * view.scale).max(4.0);
    let half = w / 2.0 / view.scale;
    let colour = Color32::from_rgb(214, 172, 82);
    for e in &board.edge_plating {
        let a = [e.from.x.mil() as f32, e.from.y.mil() as f32];
        let b = [e.to.x.mil() as f32, e.to.y.mil() as f32];
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = dx.hypot(dy);
        if l < 1e-3 {
            continue;
        }
        // The run's own direction along the outline sets which side is out.
        let along = (0..n)
            .find_map(|i| {
                let (p, q) = (outline[i], outline[(i + 1) % n]);
                let on = |r: [f32; 2]| {
                    let (ux, uy) = (q[0] - p[0], q[1] - p[1]);
                    let cross = (r[0] - p[0]) * uy - (r[1] - p[1]) * ux;
                    cross.abs() <= 0.5 * ux.hypot(uy).max(1e-3)
                };
                (on(a) && on(b)).then(|| ((q[0] - p[0]) * dx + (q[1] - p[1]) * dy).signum())
            })
            .unwrap_or(1.0);
        let k = sign * along * half / l;
        let (nx, ny) = (dy * k, -dx * k);
        let p0 = view.to_screen(a[0] + nx, a[1] + ny);
        let p1 = view.to_screen(b[0] + nx, b[1] + ny);
        shapes.push(Shape::line_segment([p0, p1], Stroke::new(w, colour)));
        let d = e.band.mil() as f32 / l * sign * along;
        let (ix, iy) = (-dy * d, dx * d);
        let face = [
            view.to_screen(a[0], a[1]),
            view.to_screen(b[0], b[1]),
            view.to_screen(b[0] + ix, b[1] + iy),
            view.to_screen(a[0] + ix, a[1] + iy),
        ];
        shapes.push(Shape::convex_polygon(
            face.to_vec(),
            Color32::from_rgba_unmultiplied(214, 172, 82, 140),
            Stroke::NONE,
        ));
    }
}

/// A closed outline moved out by `d` on every side (mitred corners; the
/// outline runs either way round).
fn offset(pts: &[[f64; 2]], d: f64) -> Vec<[f64; 2]> {
    let n = pts.len();
    let area: f64 = (0..n)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum();
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    let normal = |a: [f64; 2], b: [f64; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = dx.hypot(dy).max(1e-9);
        [sign * dy / l, -sign * dx / l]
    };
    (0..n)
        .map(|i| {
            let (p, c, q) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
            let (n1, n2) = (normal(p, c), normal(c, q));
            let m = [n1[0] + n2[0], n1[1] + n2[1]];
            let dot = 1.0 + n1[0] * n2[0] + n1[1] * n2[1];
            let k = if dot > 1e-6 { d / dot } else { d };
            [c[0] + m[0] * k, c[1] + m[1] * k]
        })
        .collect()
}

/// Points round the edge of a shape (and its middle), for a quick
/// overlap test.
fn samples(g: &Geom) -> Vec<[f32; 2]> {
    let mut out = Vec::with_capacity(18);
    match *g {
        Geom::Circle { x, y, r } => {
            out.push([x, y]);
            for k in 0..16 {
                let a = k as f32 * std::f32::consts::TAU / 16.0;
                out.push([x + r * a.cos(), y + r * a.sin()]);
            }
        }
        Geom::Rect { x, y, sx, sy, rot } => {
            out.push([x, y]);
            let (s, c) = rot.to_radians().sin_cos();
            for k in 0..16 {
                let t = k as f32 / 4.0;
                let (u, v) = match k / 4 {
                    0 => (-0.5 + t.fract(), -0.5),
                    1 => (0.5, -0.5 + t.fract()),
                    2 => (0.5 - t.fract(), 0.5),
                    _ => (-0.5, 0.5 - t.fract()),
                };
                let (u, v) = (u * sx, v * sy);
                out.push([x + u * c - v * s, y + u * s + v * c]);
            }
        }
        Geom::Seg { x1, y1, x2, y2, w } => {
            let (dx, dy) = (x2 - x1, y2 - y1);
            let l = dx.hypot(dy).max(1e-6);
            let (nx, ny) = (-dy / l * w / 2.0, dx / l * w / 2.0);
            for k in 0..=4 {
                let t = k as f32 / 4.0;
                let (cx, cy) = (x1 + dx * t, y1 + dy * t);
                out.extend([[cx, cy], [cx + nx, cy + ny], [cx - nx, cy - ny]]);
            }
        }
    }
    out
}

/// A part on its way, for the room drawn round it.
pub struct Halo<'a> {
    pub index: usize,
    pub room: Option<&'a trace_core::drc::PartRoom>,
    /// Each pad's clearance, mil.
    pub gaps: &'a std::collections::HashMap<usize, f64>,
    /// The parts on their way together.
    pub with: &'a std::collections::BTreeSet<usize>,
    pub flips: bool,
    pub xy: &'a dyn Fn([f64; 2]) -> [f64; 2],
    pub angle: &'a dyn Fn(f64) -> f64,
    pub copper: &'a dyn Fn(u8) -> u8,
    /// Whether this goes along too.
    pub goes: &'a dyn Fn(&Prim) -> bool,
}

/// The clearance round a part being moved, as Altium shows it: the part's
/// ComponentClearance zone (red where another part comes too close, with
/// the gap), and each pad's copper clearance (red where copper of another
/// net is inside it).
pub fn draw_clearance(
    shapes: &mut Vec<Shape>,
    scene: &Scene,
    view: &View,
    h: &Halo,
    fonts: &egui::epaint::Fonts,
) -> Vec<Shape> {
    // Light washes, so the part and its neighbours stay in sight.
    let ok_fill = Color32::from_rgba_unmultiplied(80, 220, 120, 18);
    let ok_edge = Color32::from_rgba_unmultiplied(80, 220, 120, 150);
    let bad_fill = Color32::from_rgba_unmultiplied(255, 50, 50, 34);
    let bad_edge = Color32::from_rgb(255, 70, 70);
    let mut label = Vec::new();
    // The closest part against what it needs: (gap, need, part).
    let mut worst: Option<(f64, f64, usize)> = None;
    let to_screen = |q: &[f64; 2]| view.to_screen(q[0] as f32, q[1] as f32);
    let font = egui::FontId::monospace(11.0);
    let visible = view.visible();

    // Part to part.
    if let Some(room) = h.room {
        if let Some(Some((side, outline))) = room.outlines.get(h.index) {
            let side = if h.flips {
                match side {
                    trace_core::Side::Top => trace_core::Side::Bottom,
                    trace_core::Side::Bottom => trace_core::Side::Top,
                }
            } else {
                *side
            };
            let mine: Vec<[f64; 2]> = outline.iter().map(|&q| (h.xy)(q)).collect();
            let most = room.need.iter().flatten().map(|n| n.0).fold(0.0, f64::max);
            let mut hit = false;
            for (j, need) in room.need.iter().enumerate() {
                let (Some((gap_need, all)), Some(Some((s2, other)))) = (need, room.outlines.get(j))
                else {
                    continue;
                };
                if *s2 != side && !all || h.with.contains(&j) {
                    continue;
                }
                let gap = trace_core::drc::outline_gap(&mine, other);
                if gap > gap_need + most.max(10.0) * 2.0 {
                    continue;
                }
                let pts: Vec<Pos2> = other.iter().map(to_screen).collect();
                if gap < gap_need - 0.01 {
                    hit = true;
                    shapes.push(Shape::closed_line(pts, Stroke::new(1.5_f32, bad_edge)));
                    if worst.is_none_or(|w| gap - gap_need < w.0 - w.1) {
                        worst = Some((gap.max(0.0), *gap_need, j));
                    }
                } else {
                    shapes.push(Shape::closed_line(pts, Stroke::new(1.0_f32, ok_edge)));
                }
            }
            if most > 0.0 {
                let zone: Vec<Pos2> = offset(&mine, most).iter().map(to_screen).collect();
                let (f, e) = if hit {
                    (bad_fill, bad_edge)
                } else {
                    (ok_fill, ok_edge)
                };
                // The label sits just above the zone.
                let top = zone.iter().fold(Pos2::new(f32::MAX, f32::MAX), |a, p| {
                    Pos2::new(a.x.min(p.x), a.y.min(p.y))
                });
                shapes.push(Shape::convex_polygon(zone, f, Stroke::new(1.5_f32, e)));
                if let Some((gap, need, j)) = worst {
                    let name = scene
                        .board
                        .components
                        .get(j)
                        .map_or(String::new(), |c| c.designator.clone());
                    let text = Shape::text(
                        fonts,
                        top - egui::vec2(0.0, 4.0),
                        egui::Align2::LEFT_BOTTOM,
                        format!("{name}: {gap:.1} < {need:.1} mil"),
                        font.clone(),
                        Color32::WHITE,
                    );
                    label.push(Shape::rect_filled(
                        text.visual_bounding_rect().expand(3.0),
                        3.0,
                        Color32::from_rgba_unmultiplied(150, 20, 20, 220),
                    ));
                    label.push(text);
                }
            }
        }
    }

    // Copper: each pad grown by its clearance, red where other copper is
    // inside. Skipped when the clearance is under a pixel or two.
    let at = |x: f32, y: f32| {
        let q = (h.xy)([x as f64, y as f64]);
        (q[0] as f32, q[1] as f32)
    };
    for p in scene
        .prims
        .iter()
        .filter(|p| p.component == Some(h.index as u32))
    {
        let Source::Pad(pi) = p.source else { continue };
        let c = h.gaps.get(&pi).copied().unwrap_or(0.0) as f32;
        if c * view.scale < 1.5 {
            continue;
        }
        let g = match p.geom {
            Geom::Circle { x, y, r } => {
                let (x, y) = at(x, y);
                Geom::Circle { x, y, r }
            }
            Geom::Rect { x, y, sx, sy, rot } => {
                let (x, y) = at(x, y);
                Geom::Rect {
                    x,
                    y,
                    sx,
                    sy,
                    rot: (h.angle)(rot as f64) as f32,
                }
            }
            Geom::Seg { x1, y1, x2, y2, w } => {
                let ((x1, y1), (x2, y2)) = (at(x1, y1), at(x2, y2));
                Geom::Seg { x1, y1, x2, y2, w }
            }
        };
        let halo = grow(&g, c);
        let b = halo.bbox();
        if !overlaps(b, visible) {
            continue;
        }
        let slot = match p.slot {
            Slot::Copper(i) => Slot::Copper((h.copper)(i)),
            s => s,
        };
        let ring = samples(&halo);
        let mut bad = false;
        for qi in scene.near(b) {
            let q = &scene.prims[qi];
            if (h.goes)(q)
                || (q.net.is_some() && q.net == p.net)
                || !(p.all_layers || q.all_layers || q.slot == slot || q.slot == Slot::Vias)
                || !scene.shows(q) && q.slot != Slot::Vias
            {
                continue;
            }
            let inside = ring.iter().any(|s| q.geom.distance(s[0], s[1]) < 0.0)
                || samples(&q.geom)
                    .iter()
                    .any(|s| halo.distance(s[0], s[1]) < 0.0);
            if inside {
                bad = true;
                draw(shapes, view, &q.geom, bad_fill);
            }
        }
        draw(shapes, view, &halo, if bad { bad_fill } else { ok_fill });
    }
    label
}

/// What the selection holds, and what can be done with it.
pub fn select_hint(board: &trace_core::Board, sel: &trace_core::select::Sel) -> String {
    if sel.is_empty() {
        return "Nothing selected.".into();
    }
    format!(
        "Selected {}. Drag to move, arrows nudge, Ctrl+R turns, Delete removes, Ctrl+C copies; Edit > Align lines them up.",
        trace_core::note::describe(board, sel)
    )
}

enum Want3d {
    Pad(usize),
    Via(usize),
    Box([f64; 4]),
    Arm,
}

/// The via under `p` (board mil), `tol` mil about its pad.
pub fn via_at(board: &trace_core::Board, p: [f64; 2], tol: f64) -> Option<usize> {
    board
        .geometry
        .vias
        .iter()
        .enumerate()
        .map(|(i, v)| {
            (
                i,
                (v.at.x.mil() - p[0]).hypot(v.at.y.mil() - p[1]) - v.diameter.mil() / 2.0,
            )
        })
        .filter(|x| x.1 <= tol)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|x| x.0)
}
