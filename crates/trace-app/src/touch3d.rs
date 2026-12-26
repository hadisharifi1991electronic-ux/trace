//! Touching the 3D view: what lies under the pointer, the lit net and
//! parts, moving the camera, the view cube and the tape measure.

use super::*;
use crate::modes::QUIET;
use eframe::egui::{Pos2, Rect, Stroke};
use std::collections::BTreeSet;

type P3 = [f32; 3];

/// One body as drawn, kept to be pointed at.
pub struct Body {
    /// The part it is of, none for a loose one.
    pub part: Option<u32>,
    pub lo: P3,
    pub hi: P3,
    verts: Vec<Vert>,
    idx: Vec<u32>,
    /// Where its triangles are in the board's: from, to.
    pub run: (usize, usize),
}

/// What is under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Thing {
    Part(u32),
    /// Copper of a net on a layer: a pour, or a track, pad or via.
    Copper {
        net: Option<u32>,
        layer: u8,
        pour: bool,
        prim: Option<usize>,
    },
    /// A loose body, or the bare board.
    Other,
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub thing: Thing,
    /// Where, mm with the board centred.
    pub at: P3,
    /// A corner or centre close by, for measuring.
    pub snap: Option<P3>,
}

/// What a click in the 3D view asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Part(u32, bool),
    Net(u32),
    Clear,
    /// A part dragged along the board: which, how, the pointer on the
    /// board and how much a few pixels are there (mil).
    Move(u32, Hold, [f64; 2], f64),
    /// Opens the clearance window.
    Clearance,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hold {
    Start,
    Go,
    Drop,
}

/// A spot the clearance check found.
#[derive(Clone, PartialEq)]
pub struct Spot {
    /// On the board, mil.
    pub at: [f32; 2],
    pub parts: Vec<usize>,
    pub bad: bool,
    pub shown: bool,
}

/// A part on its way: from where, to where, and whether it meets another.
#[derive(Clone, PartialEq)]
pub struct Shift {
    pub part: usize,
    /// Parts of its union or of the selection, which go as far as it does.
    pub with: BTreeSet<usize>,
    pub from: trace_core::place::Placement,
    pub to: trace_core::place::Placement,
    pub meets: bool,
    /// Its connections, mil.
    pub rats: Vec<([f64; 2], [f64; 2])>,
}

/// What is lit, the same as in the 2D view.
#[derive(Clone, Default, PartialEq)]
pub struct Lit {
    pub net: Option<u32>,
    pub parts: BTreeSet<usize>,
    /// Parts the clearance check found at fault, and whether badly.
    pub fault: std::collections::BTreeMap<usize, bool>,
    pub spots: Vec<Spot>,
    pub moving: Option<Shift>,
}

/// Where the camera is, and where it is going.
#[derive(Clone, Copy)]
pub struct Flight {
    from: (f32, f32, f32, P3),
    to: (f32, f32, f32, P3),
    start: f64,
}

const FLIGHT: f64 = 0.35;

#[derive(Default)]
pub struct Touch {
    pub bodies: Vec<Body>,
    pub fly: Option<Flight>,
    /// The point the board turns about in this drag.
    pivot: Option<P3>,
    /// The part held, at which height, and whether just now.
    held: Option<(u32, f32, bool)>,
    pub measuring: bool,
    tape: Vec<P3>,
}

impl Touch {
    pub(super) fn start_measuring(&mut self, on: bool) {
        self.measuring = on;
        self.tape.clear();
    }
}

impl Builder {
    pub(super) fn mark(&self) -> (usize, usize) {
        (self.m.verts.len(), self.m.idx.len())
    }

    /// Everything since `from` is a body of `part`.
    pub(super) fn body(&mut self, part: Option<u32>, from: (usize, usize)) {
        let verts = self.m.verts[from.0..].to_vec();
        if verts.is_empty() {
            return;
        }
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for v in &verts {
            for k in 0..3 {
                lo[k] = lo[k].min(v.p[k]);
                hi[k] = hi[k].max(v.p[k]);
            }
        }
        let idx = (self.m.idx[from.1..].iter())
            .map(|i| i - from.0 as u32)
            .collect();
        self.m.bodies.push(Body {
            part,
            lo,
            hi,
            verts,
            idx,
            run: (from.1, self.m.idx.len()),
        });
    }
}

fn add(a: P3, b: P3, k: f32) -> P3 {
    [0, 1, 2].map(|i| a[i] + b[i] * k)
}

fn len(a: P3) -> f32 {
    dot(a, a).sqrt()
}

/// How far along the ray the box begins, when it is hit.
fn ray_box(o: P3, d: P3, lo: P3, hi: P3) -> Option<f32> {
    let (mut a, mut b) = (0.0f32, f32::MAX);
    for k in 0..3 {
        if d[k].abs() < 1e-9 {
            if o[k] < lo[k] || o[k] > hi[k] {
                return None;
            }
            continue;
        }
        let (x, y) = ((lo[k] - o[k]) / d[k], (hi[k] - o[k]) / d[k]);
        a = a.max(x.min(y));
        b = b.min(x.max(y));
    }
    (a <= b).then_some(a)
}

fn ray_tri(o: P3, d: P3, t: [P3; 3]) -> Option<f32> {
    let (e1, e2) = (sub(t[1], t[0]), sub(t[2], t[0]));
    let p = cross(d, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-12 {
        return None;
    }
    let s = sub(o, t[0]);
    let u = dot(s, p) / det;
    let q = cross(s, e1);
    let v = dot(d, q) / det;
    let k = dot(e2, q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && k > 1e-6).then_some(k)
}

impl Camera {
    fn state(&self) -> (f32, f32, f32, P3) {
        (self.yaw, self.pitch, self.dist, self.target)
    }

    /// The ray through a point of the view: from the eye, which way.
    pub fn ray(&self, rect: Rect, at: Pos2) -> (P3, P3) {
        let (s, u) = self.basis();
        let k = 2.0 * (FOV / 2.0).tan() / rect.height().max(1.0);
        let d = (at - rect.center()) * k;
        let f = norm(sub(self.target, self.eye()));
        (self.eye(), norm(add(add(f, s, d.x), u, -d.y)))
    }

    /// Where a point shows, when it is before the eye.
    pub fn project(&self, rect: Rect, p: P3) -> Option<Pos2> {
        let (s, u) = self.basis();
        let f = norm(sub(self.target, self.eye()));
        let q = sub(p, self.eye());
        let z = dot(q, f);
        let k = rect.height() / (2.0 * (FOV / 2.0).tan()) / z;
        (z > 1e-4).then(|| rect.center() + egui::vec2(dot(q, s) * k, -dot(q, u) * k))
    }

    /// Nearer or further, with `about` staying where it shows.
    pub fn zoom(&mut self, k: f32, about: P3, range: [f32; 2]) {
        let d = (self.dist * k).clamp(range[0], range[1]);
        let k = d / self.dist;
        self.dist = d;
        self.target = add(about, sub(self.target, about), k);
    }

    /// Turned with `about` staying where it shows.
    pub fn turn(&mut self, yaw: f32, pitch: f32, about: P3) {
        let q = sub(self.target, about);
        let (s, u) = self.basis();
        let e = self.eye_dir();
        let c = [dot(q, s), dot(q, u), dot(q, e)];
        self.yaw += yaw;
        self.pitch = (self.pitch + pitch).clamp(-1.5605, 1.5605);
        let (s, u) = self.basis();
        let e = self.eye_dir();
        self.target = add(add(add(about, s, c[0]), u, c[1]), e, c[2]);
    }
}

impl View3d {
    /// Sends the camera on its way: yaw, pitch, distance and target.
    pub(super) fn fly_to(&mut self, now: f64, to: (f32, f32, f32, P3)) {
        let from = self.camera.state();
        // The short way round.
        let turn = (to.0 - from.0 + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        self.touch.fly = Some(Flight {
            from,
            to: (from.0 + turn, to.1, to.2, to.3),
            start: now,
        });
    }

    /// The camera on its way at `now`. True while it moves.
    pub(super) fn flying(&mut self, now: f64) -> bool {
        let Some(f) = self.touch.fly else {
            return false;
        };
        let t = ((now - f.start) / FLIGHT).clamp(0.0, 1.0) as f32;
        let e = t * t * (3.0 - 2.0 * t);
        let mix = |a: f32, b: f32| a + (b - a) * e;
        self.camera.yaw = mix(f.from.0, f.to.0);
        self.camera.pitch = mix(f.from.1, f.to.1);
        self.camera.dist = f.from.2 * (f.to.2 / f.from.2).powf(e);
        self.camera.target = [0, 1, 2].map(|k| mix(f.from.3[k], f.to.3[k]));
        if t >= 1.0 {
            self.touch.fly = None;
        }
        t < 1.0
    }

    /// Goes to a box of the board (mil), from the side it is seen from now.
    pub(super) fn look_at(&mut self, scene: &Scene, now: f64, b: [f32; 4], lit: &Lit) {
        let bld = plain(scene);
        let c = bld.pt((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
        let size = (b[2] - b[0]).hypot(b[3] - b[1]) * MM_PER_MIL;
        let dist = (size / (FOV / 2.0).tan()).clamp(self.radius * 0.05, self.radius * 3.0);
        let cam = &self.camera;
        // From the side the parts sought are on.
        let below =
            |p: &usize| (scene.board.components.get(*p)).is_some_and(|c| c.side == Side::Bottom);
        let (mut yaw, mut pitch) = (cam.yaw, cam.pitch);
        let away = |p: &usize| below(p) != (pitch < 0.0);
        if !lit.parts.is_empty() && lit.parts.iter().all(away) {
            yaw += std::f32::consts::PI;
            pitch = if pitch.abs() < 0.2 { 0.95 } else { pitch.abs() };
            if lit.parts.iter().all(below) {
                pitch = -pitch;
            }
        }
        self.fly_to(now, (yaw, pitch, dist, [c[0], c[1], 0.0]));
    }

    /// The place on the board the camera looks at, the height it shows there
    /// (mil), and whether it looks from below. None before the first frame.
    pub fn seen(&self, scene: &Scene) -> Option<([f32; 2], f32, bool)> {
        self.built?;
        let (bld, cam) = (plain(scene), &self.camera);
        let at = [
            cam.target[0] / MM_PER_MIL + bld.cx,
            cam.target[1] / MM_PER_MIL + bld.cy,
        ];
        let h = 2.0 * cam.dist * (FOV / 2.0).tan() / MM_PER_MIL;
        Some((at, h, cam.pitch < 0.0))
    }

    /// The place on the board's surface under a point of the view, mil.
    pub fn place(&self, scene: &Scene, rect: Rect, at: Pos2) -> Option<[f32; 2]> {
        let half = stack(
            &scene.board,
            scene.copper_count.max(1) as usize,
            self.options,
        )
        .half;
        let z = if self.camera.pitch < 0.0 { -half } else { half };
        let (o, d) = self.camera.ray(rect, at);
        let k = (z - o[2]) / d[2];
        let (q, bld) = (add(o, d, k), plain(scene));
        let on = k > 0.0 && k.is_finite() && len(q) < 1.5 * self.radius;
        on.then(|| [q[0] / MM_PER_MIL + bld.cx, q[1] / MM_PER_MIL + bld.cy])
    }

    /// Looks there from now on, turned as it is.
    pub fn see(&mut self, scene: &Scene, (at, h, below): ([f32; 2], f32, bool)) {
        let c = plain(scene).pt(at[0], at[1]);
        self.touch.fly = None;
        let cam = &mut self.camera;
        cam.target = [c[0], c[1], 0.0];
        cam.dist = h * MM_PER_MIL / (2.0 * (FOV / 2.0).tan());
        if below != (cam.pitch < 0.0) {
            cam.pitch = -cam.pitch;
            cam.yaw += std::f32::consts::PI;
        }
    }

    /// Whether the section plane has cut a point away.
    pub(super) fn cut_away(&self, p: P3) -> bool {
        let s = self.section;
        self.options.section && -s.keep() * (p[s.axis] - s.pos) > 0.0
    }

    /// What lies under a point of the view.
    pub fn under(&self, scene: &Scene, rect: Rect, at: Pos2) -> Option<Hit> {
        if self.options.fold > 0 {
            return None;
        }
        let (o, d) = self.camera.ray(rect, at);
        let mut best: Option<(f32, usize, [P3; 3])> = None;
        for (i, b) in self.touch.bodies.iter().enumerate() {
            let far = best.map_or(f32::MAX, |b| b.0);
            if ray_box(o, d, b.lo, b.hi).is_none_or(|k| k > far) {
                continue;
            }
            for t in b.idx.chunks_exact(3) {
                let t = [t[0], t[1], t[2]].map(|i| b.verts[i as usize].p);
                if let Some(k) = ray_tri(o, d, t) {
                    if best.is_none_or(|b| k < b.0) && !self.cut_away(add(o, d, k)) {
                        best = Some((k, i, t));
                    }
                }
            }
        }
        let near = |p: P3| {
            (self.camera.project(rect, p))
                .map(|q| q.distance(at))
                .filter(|r| *r < 12.0)
        };
        let board = self.board_under(scene, o, d, best.map_or(f32::MAX, |b| b.0), &near);
        if board.is_some() {
            return board;
        }
        let (k, i, t) = best?;
        let snap = (t.into_iter())
            .filter_map(|p| Some((near(p)?, p)))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        Some(Hit {
            thing: self.touch.bodies[i].part.map_or(Thing::Other, Thing::Part),
            at: add(o, d, k),
            snap: snap.map(|s| s.1),
        })
    }

    /// The board's copper or laminate the ray meets nearer than `far`: the
    /// side facing the eye, and in X-ray the layers under it too.
    fn board_under(
        &self,
        scene: &Scene,
        o: P3,
        d: P3,
        far: f32,
        near: &dyn Fn(P3) -> Option<f32>,
    ) -> Option<Hit> {
        if d[2].abs() < 1e-4 {
            return None;
        }
        let bld = plain(scene);
        let n = scene.copper_count.max(1) as usize;
        let st = stack(&scene.board, n, self.options);
        let down = d[2] < 0.0;
        let mut order: Vec<usize> = (0..n).collect();
        if !down {
            order.reverse();
        }
        let meet = |i: usize| {
            let z = st.cu[i][usize::from(down)];
            let k = (z - o[2]) / d[2];
            let p = add(o, d, k);
            let mil = [p[0] / MM_PER_MIL + bld.cx, p[1] / MM_PER_MIL + bld.cy];
            (k > 0.0 && k < far && !self.cut_away(p)).then_some((p, mil))
        };
        let outer = order[0];
        if !self.options.xray {
            order.truncate(1);
        }
        let mut pour = None;
        for &i in order.iter().filter(|&&i| !self.hidden[i.min(63)]) {
            let Some((p, [x, y])) = meet(i) else {
                continue;
            };
            let layer = i as u8;
            let hit = scene
                .near([x - 1.0, y - 1.0, x + 1.0, y + 1.0])
                .into_iter()
                .filter(|&k| scene.on_copper(&scene.prims[k], layer))
                .filter(|&k| scene.prims[k].geom.distance(x, y) <= 0.0)
                .max_by_key(|&k| match scene.prims[k].source {
                    Source::Via(_) => 2,
                    Source::Pad(_) => 1,
                    _ => 0,
                });
            if let Some(k) = hit {
                let q = &scene.prims[k];
                let mid = match q.source {
                    Source::Pad(_) | Source::Via(_) => {
                        let b = q.geom.bbox();
                        let c = bld.pt((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
                        Some([c[0], c[1], p[2]])
                    }
                    _ => None,
                };
                return Some(Hit {
                    thing: Thing::Copper {
                        net: q.net,
                        layer,
                        pour: false,
                        prim: Some(k),
                    },
                    at: p,
                    snap: mid.filter(|m| near(*m).is_some()),
                });
            }
            if pour.is_none() {
                pour = scene.pour_at(x, y, Slot::Copper(layer)).map(|f| Hit {
                    thing: Thing::Copper {
                        net: f,
                        layer,
                        pour: true,
                        prim: None,
                    },
                    at: p,
                    snap: None,
                });
            }
        }
        pour.or_else(|| {
            let (p, m) = meet(outer)?;
            inside(&scene.outline, m).then_some(Hit {
                thing: Thing::Other,
                at: p,
                snap: None,
            })
        })
    }

    /// Turning, panning and zooming, about what is under the pointer.
    pub(super) fn steer(&mut self, scene: &Scene, ui: &egui::Ui, resp: &egui::Response, lit: &Lit) {
        let rect = resp.rect;
        let (mods, scroll, now) = ui.input(|i| (i.modifiers, i.smooth_scroll_delta.y, i.time));
        if self.flying(now) {
            ui.ctx().request_repaint();
        }
        let d = resp.drag_delta();
        let zoom = resp.hovered() && scroll != 0.0;
        if resp.dragged() || zoom {
            self.touch.fly = None;
            ui.ctx().request_repaint();
        }
        // The point held: what is there, else the board's middle plane.
        let hold = |v: &Self, at: Pos2| -> P3 {
            if let Some(h) = v.under(scene, rect, at) {
                return h.at;
            }
            let (o, d) = v.camera.ray(rect, at);
            let k = -o[2] / d[2];
            let p = add(o, d, k);
            if k > 0.0 && k.is_finite() && len(p) < 1.5 * v.radius {
                p
            } else {
                v.camera.target
            }
        };
        let pan = resp.dragged_by(egui::PointerButton::Secondary)
            || resp.dragged_by(egui::PointerButton::Middle)
            || (resp.dragged_by(egui::PointerButton::Primary) && mods.shift);
        if resp.drag_started() {
            let at = ui.input(|i| i.pointer.press_origin());
            self.touch.pivot = at.map(|a| hold(self, a));
            // A lit part comes along instead of the board turning.
            let hit = at.and_then(|a| self.under(scene, rect, a));
            self.touch.held = match hit {
                Some(Hit {
                    thing: Thing::Part(p),
                    at,
                    ..
                }) if lit.parts.contains(&(p as usize))
                    && !self.touch.measuring
                    && !mods.shift
                    && resp.drag_started_by(egui::PointerButton::Primary) =>
                {
                    Some((p, at[2], true))
                }
                _ => None,
            };
        }
        if pan {
            let (s, u) = self.camera.basis();
            // As far as the held point needs to stay under the pointer.
            let f = norm(sub(self.camera.target, self.camera.eye()));
            let depth = (self.touch.pivot)
                .map_or(self.camera.dist, |p| dot(sub(p, self.camera.eye()), f))
                .max(self.camera.dist * 0.05);
            let k = 2.0 * depth * (FOV / 2.0).tan() / rect.height().max(1.0);
            self.camera.target = add(add(self.camera.target, s, -d.x * k), u, d.y * k);
        } else if resp.dragged_by(egui::PointerButton::Primary) && self.touch.held.is_none() {
            let about = self.touch.pivot.unwrap_or(self.camera.target);
            self.camera.turn(-d.x * 0.008, d.y * 0.008, about);
        }
        if resp.drag_stopped() {
            self.touch.pivot = None;
        }
        if zoom {
            if let Some(at) = resp.hover_pos() {
                let about = hold(self, at);
                let range = [self.radius * 0.003, self.radius * 30.0];
                self.camera.zoom((-scroll * 0.0015).exp(), about, range);
            }
        }
        // Keys, and a double click on nothing.
        if ui.ctx().wants_keyboard_input() || self.beside {
            return;
        }
        let key = |k| ui.input(|i| i.modifiers.is_none() && i.key_pressed(k));
        let (yaw, pitch, dist, target) = self.camera.state();
        if key(egui::Key::T) {
            self.fly_to(now, (0.0, 1.5605, dist, target));
        }
        if key(egui::Key::B) {
            // Turned over left to right, as when flipping it by hand.
            let p = if pitch.abs() < 0.2 { -0.95 } else { -pitch };
            self.fly_to(now, (yaw + std::f32::consts::PI, p, dist, target));
        }
        if key(egui::Key::F) {
            self.home(now);
        }
        if key(egui::Key::X) {
            self.options.xray = !self.options.xray;
        }
        if key(egui::Key::S) {
            self.options.layers = !self.options.layers;
        }
        if key(egui::Key::M) {
            self.touch.start_measuring(!self.touch.measuring);
        }
        if self.touch.fly.is_some() {
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn home(&mut self, now: f64) {
        let mut to = Camera {
            yaw: 0.0,
            pitch: self.camera.pitch,
            dist: 1.0,
            target: [0.0; 3],
        };
        to.fit(self.radius);
        self.fly_to(now, to.state());
    }

    /// The card by the pointer, the tape, and what a click means.
    pub(super) fn point(
        &mut self,
        scene: &Scene,
        ui: &egui::Ui,
        resp: &egui::Response,
        mm: bool,
        lit: &Lit,
    ) -> Option<Act> {
        let rect = resp.rect;
        let painter = ui.painter_at(rect);
        let (mods, now) = ui.input(|i| (i.modifiers, i.time));
        if let Some((p, z, first)) = self.touch.held {
            let at = ui.input(|i| {
                let p = &i.pointer;
                if first {
                    p.press_origin()
                } else {
                    p.latest_pos()
                }
            });
            let done = !resp.dragged();
            self.touch.held = (!done).then_some((p, z, false));
            // The pointer at the height the part was taken.
            let on = |a: Pos2| {
                let (o, d) = self.camera.ray(rect, a);
                let k = (z - o[2]) / d[2];
                let q = add(o, d, k);
                let far = len(sub(q, self.camera.target)) > 4.0 * self.radius;
                (k > 0.0 && !far).then_some(q)
            };
            ui.ctx().request_repaint();
            let bld = plain(scene);
            let q = at.and_then(on)?;
            let mil = [q[0] / MM_PER_MIL + bld.cx, q[1] / MM_PER_MIL + bld.cy];
            let px = 2.0 * len(sub(q, self.camera.eye())) * (FOV / 2.0).tan()
                / rect.height().max(1.0)
                / MM_PER_MIL;
            let how = match (first, done) {
                (true, _) => Hold::Start,
                (_, true) => Hold::Drop,
                _ => Hold::Go,
            };
            return Some(Act::Move(p, how, mil.map(f64::from), 7.0 * px as f64));
        }
        let still = !resp.dragged() && self.touch.fly.is_none();
        let at = resp.hover_pos().filter(|_| still);
        let hit = at.and_then(|a| self.under(scene, rect, a));
        if self.touch.measuring {
            let p = hit.map(|h| h.snap.unwrap_or(h.at));
            if resp.clicked() {
                if self.touch.tape.len() > 1 {
                    self.touch.tape.clear();
                }
                self.touch.tape.extend(p);
            }
            self.draw_tape(scene, &painter, rect, p, mm);
            return None;
        }
        if resp.double_clicked() {
            match hit.map(|h| h.thing) {
                Some(Thing::Part(p)) => {
                    if let Some(b) = scene.part_bounds(p) {
                        self.look_at(scene, now, b, lit);
                    }
                }
                Some(_) => {
                    // Closer to the point, up to a few mm across.
                    let c = &self.camera;
                    let d = (c.dist * 0.4).max(self.radius * 0.03);
                    let to = hit.map_or(c.target, |h| h.at);
                    self.fly_to(now, (c.yaw, c.pitch, d.min(c.dist), to));
                }
                None => self.home(now),
            }
            ui.ctx().request_repaint();
            return None;
        }
        if let (Some(a), Some(h)) = (at, hit) {
            if let Thing::Part(p) = h.thing {
                for b in self.touch.bodies.iter().filter(|b| b.part == Some(p)) {
                    self.draw_box(&painter, rect, b.lo, b.hi);
                }
            }
            let mut lines = self.say(scene, h.thing, mm);
            if matches!(h.thing, Thing::Part(p) if lit.parts.contains(&(p as usize))) {
                lines.push(("Drag it to move it".into(), QUIET));
            }
            if !lines.is_empty() {
                let mut shapes = Vec::new();
                crate::modes::lens_card(ui, &mut shapes, rect, a, &lines);
                painter.extend(shapes);
            }
        }
        if !resp.clicked() {
            return None;
        }
        let ctrl = mods.command;
        Some(match hit.map(|h| h.thing) {
            Some(Thing::Part(p)) => Act::Part(p, ctrl || mods.shift),
            // A click on a pour is mostly meant for the bare board.
            Some(Thing::Copper {
                net: Some(n), pour, ..
            }) if !pour || ctrl => Act::Net(n),
            _ => Act::Clear,
        })
    }

    /// What the card says of a thing.
    fn say(&self, scene: &Scene, t: Thing, mm: bool) -> Vec<(String, Color32)> {
        let board = &scene.board;
        let size = |v: f32| length(v, mm);
        match t {
            Thing::Part(p) => {
                let Some(c) = board.components.get(p as usize) else {
                    return Vec::new();
                };
                let mut out = vec![(c.designator.clone(), Color32::WHITE)];
                out.push((c.footprint.clone(), QUIET));
                let mine = || self.touch.bodies.iter().filter(|b| b.part == Some(p));
                let lo = mine().fold([f32::MAX; 3], |a, b| [0, 1, 2].map(|k| a[k].min(b.lo[k])));
                let hi = mine().fold([f32::MIN; 3], |a, b| [0, 1, 2].map(|k| a[k].max(b.hi[k])));
                let half = stack(board, scene.copper_count.max(1) as usize, self.options).half;
                let tall = if c.side == Side::Top {
                    hi[2] - half
                } else {
                    -half - lo[2]
                };
                let (w, h) = (size(hi[0] - lo[0]), size(hi[1] - lo[1]));
                out.push((format!("{w} by {h}, {} tall", size(tall)), QUIET));
                out
            }
            Thing::Copper {
                net,
                layer,
                pour,
                prim,
            } => {
                let name = (scene.layers.iter())
                    .find(|l| l.slot == Slot::Copper(layer))
                    .map_or("?", |l| &l.name);
                let net_name = net
                    .and_then(|n| board.nets.get(n as usize))
                    .map_or("No net", |n| &n.name);
                let what = match prim.map(|k| scene.prims[k].source) {
                    _ if pour => format!("Pour on {name}"),
                    Some(Source::Track(i)) => {
                        let w = board.geometry.tracks[i].width.mm() as f32;
                        format!("Track on {name}, {} wide", size(w))
                    }
                    Some(Source::Pad(i)) => {
                        let p = &board.geometry.pads[i];
                        let of = (p.component)
                            .and_then(|c| board.components.get(c as usize))
                            .map_or(String::new(), |c| format!("{}, ", c.designator));
                        format!("{of}pad {}", p.name)
                    }
                    Some(Source::Via(i)) => {
                        let v = &board.geometry.vias[i];
                        format!("Via, {} hole", size(v.hole.mm() as f32))
                    }
                    _ => format!("Arc on {name}"),
                };
                let mut out = vec![(net_name.to_string(), Color32::WHITE), (what, QUIET)];
                if pour && net.is_some() {
                    out.push(("Ctrl+click lights this net".into(), QUIET));
                }
                out
            }
            Thing::Other => Vec::new(),
        }
    }

    /// The numbered spots of the clearance check, and the connections of a
    /// part on its way.
    pub(super) fn marks(&self, scene: &Scene, painter: &egui::Painter, rect: Rect, lit: &Lit) {
        let bld = plain(scene);
        let half = stack(
            &scene.board,
            scene.copper_count.max(1) as usize,
            self.options,
        )
        .half;
        // Where the pointer is in the 2D view beside this one.
        if let Some([x, y]) = self.cross {
            let c = bld.pt(x, y);
            let z = if self.camera.pitch < 0.0 { -half } else { half };
            if let Some(c) = self.camera.project(rect, [c[0], c[1], z]) {
                for d in [egui::vec2(9.0, 0.0), egui::vec2(0.0, 9.0)] {
                    for (w, k) in [(4.0_f32, Color32::BLACK), (1.6, Color32::WHITE)] {
                        painter.line_segment([c - d, c + d], egui::Stroke::new(w, k));
                    }
                }
            }
        }
        for (i, s) in lit.spots.iter().enumerate() {
            let c = bld.pt(s.at[0], s.at[1]);
            let below = (s.parts.first())
                .and_then(|p| scene.board.components.get(*p))
                .is_some_and(|c| c.side == Side::Bottom);
            // On a stalk, clear of the parts it is about.
            let up = (self.touch.bodies.iter())
                .filter(|b| b.part.is_some_and(|p| s.parts.contains(&(p as usize))))
                .map(|b| if below { -b.lo[2] } else { b.hi[2] })
                .fold(half, f32::max)
                + 1.0;
            let sign = if below { -1.0 } else { 1.0 };
            let foot = self.camera.project(rect, [c[0], c[1], half * sign]);
            let head = self.camera.project(rect, [c[0], c[1], up * sign]);
            let (Some(a), Some(b)) = (foot, head) else {
                continue;
            };
            let b = b - egui::vec2(0.0, 16.0);
            let color = if s.bad {
                Color32::from_rgb(225, 45, 40)
            } else {
                Color32::from_rgb(215, 135, 0)
            };
            painter.line_segment([a, b], Stroke::new(4.0_f32, Color32::WHITE));
            painter.line_segment([a, b], Stroke::new(2.0_f32, color));
            let r = if s.shown { 14.0 } else { 10.0 };
            painter.circle(b, r, color, Stroke::new(1.5_f32, Color32::WHITE));
            painter.text(
                b,
                egui::Align2::CENTER_CENTER,
                format!("{}", i + 1),
                egui::FontId::proportional(r + 2.0),
                Color32::WHITE,
            );
        }
        if let Some(m) = &lit.moving {
            let z = if m.to.side == Side::Top { half } else { -half };
            for (a, b) in &m.rats {
                let ends = [a, b].map(|p| {
                    let q = bld.pt(p[0] as f32, p[1] as f32);
                    self.camera.project(rect, [q[0], q[1], z])
                });
                if let [Some(a), Some(b)] = ends {
                    for (w, c) in [
                        (3.0_f32, Color32::BLACK),
                        (1.4, Color32::from_rgb(255, 230, 0)),
                    ] {
                        painter.line_segment([a, b], Stroke::new(w, c));
                    }
                }
            }
        }
    }

    fn draw_box(&self, painter: &egui::Painter, rect: Rect, lo: P3, hi: P3) {
        let c = |i: usize| [0, 1, 2].map(|k| if i >> k & 1 == 0 { lo[k] } else { hi[k] });
        let line = Stroke::new(1.3_f32, Color32::from_rgb(0, 170, 220));
        for i in 0..8usize {
            for k in (0..3).filter(|k| i >> k & 1 == 0) {
                let ends = [c(i), c(i | 1 << k)].map(|p| self.camera.project(rect, p));
                if let [Some(a), Some(b)] = ends {
                    painter.line_segment([a, b], line);
                }
            }
        }
    }

    fn draw_tape(
        &self,
        scene: &Scene,
        painter: &egui::Painter,
        rect: Rect,
        next: Option<P3>,
        mm: bool,
    ) {
        let mark = Color32::from_rgb(255, 230, 0);
        let mut ends = self.touch.tape.clone();
        if ends.len() < 2 {
            ends.extend(next);
        }
        let on: Vec<Option<Pos2>> = (ends.iter())
            .map(|p| self.camera.project(rect, *p))
            .collect();
        if let [Some(a), Some(b)] = on[..] {
            for (w, c) in [(5.0_f32, Color32::BLACK), (2.0, mark)] {
                painter.line_segment([a, b], Stroke::new(w, c));
            }
        }
        for p in on.iter().flatten() {
            painter.circle(*p, 4.5, mark, Stroke::new(1.5_f32, Color32::BLACK));
        }
        // Heights as they are, though the layers may be drawn apart.
        let n = scene.copper_count.max(1) as usize;
        let st = stack(&scene.board, n, self.options);
        for e in &mut ends {
            e[2] = st.real(e[2]);
        }
        let say = if let [a, b] = ends[..] {
            let q = sub(b, a);
            let l = |v: f32| length(v, mm);
            format!(
                "{}    across {}, height {}",
                l(len(q)),
                l(q[0].hypot(q[1])),
                l(q[2].abs())
            )
        } else {
            "Measure: click two points. It snaps to corners, pads and vias. M ends it.".into()
        };
        let g = painter.layout_no_wrap(say, egui::FontId::proportional(14.0), Color32::WHITE);
        let r = Rect::from_center_size(
            rect.center_bottom() - egui::vec2(0.0, 28.0),
            g.size() + egui::vec2(24.0, 14.0),
        );
        painter.rect_filled(r, 5.0, Color32::from_rgb(28, 32, 40));
        painter.galley(r.min + egui::vec2(12.0, 7.0), g, Color32::WHITE);
    }

    /// The cube that shows which way the board is turned; a click on a
    /// face looks at that side.
    pub(super) fn cube(&mut self, ui: &egui::Ui, rect: Rect) {
        use std::f32::consts::{FRAC_PI_2, PI};
        // The face's normal, its sides, and the yaw and pitch to see it.
        const S: f32 = 30.0;
        let faces: [(&str, P3, P3, P3, [f32; 2]); 6] = [
            (
                "Top",
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 1.5605],
            ),
            (
                "Bottom",
                [0.0, 0.0, -1.0],
                [-1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [PI, -1.5605],
            ),
            (
                "Front",
                [0.0, -1.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0],
            ),
            (
                "Back",
                [0.0, 1.0, 0.0],
                [-1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [PI, 0.0],
            ),
            (
                "Right",
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [FRAC_PI_2, 0.0],
            ),
            (
                "Left",
                [-1.0, 0.0, 0.0],
                [0.0, -1.0, 0.0],
                [0.0, 0.0, 1.0],
                [-FRAC_PI_2, 0.0],
            ),
        ];
        let mid = rect.right_top() + egui::vec2(-66.0, 66.0);
        let (s, u) = self.camera.basis();
        let e = self.camera.eye_dir();
        let flat = |p: P3| mid + egui::vec2(dot(p, s), -dot(p, u)) * S;
        let painter = ui.painter_at(rect);
        let area = Rect::from_center_size(mid, egui::vec2(112.0, 112.0));
        let resp = ui.interact(area, ui.id().with("view cube"), egui::Sense::click());
        let mouse = resp.hover_pos();
        for (name, n, a, b, [yaw, pitch]) in faces {
            let facing = dot(n, e);
            if facing < 0.03 {
                continue;
            }
            let ring: Vec<Pos2> = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                .map(|(x, y)| flat(add(add(n, a, x), b, y)))
                .to_vec();
            let over = mouse.is_some_and(|m| {
                let ring: Vec<[f32; 2]> = ring.iter().map(|p| [p.x, p.y]).collect();
                inside(&ring, [m.x, m.y])
            });
            let k = (70.0 + 60.0 * facing) as u8;
            let fill = if over {
                Color32::from_rgb(0, 130, 175)
            } else {
                Color32::from_rgb(k - 20, k - 12, k)
            };
            let edge = Stroke::new(1.0_f32, Color32::from_gray(210));
            painter.add(egui::Shape::convex_polygon(ring, fill, edge));
            if facing > 0.3 {
                painter.text(
                    flat(n),
                    egui::Align2::CENTER_CENTER,
                    name,
                    egui::FontId::proportional(12.0),
                    Color32::WHITE,
                );
            }
            if over && resp.clicked() {
                let now = ui.input(|i| i.time);
                // From the side, back far enough to be clear of the board.
                let c = &self.camera;
                let mut whole = Camera { ..*c };
                whole.fit(self.radius);
                let (dist, to) = if pitch == 0.0 {
                    (whole.dist, whole.target)
                } else {
                    (c.dist, c.target)
                };
                self.fly_to(now, (yaw, pitch, dist, to));
                ui.ctx().request_repaint();
            }
        }
    }

    /// Copper of the lit net and the lit parts, to lay over the board.
    pub(super) fn lit_mesh(&self, scene: &Scene, lit: &Lit) -> Mesh {
        let mut bld = plain(scene);
        let n = scene.copper_count.max(1) as usize;
        let st = stack(&scene.board, n, self.options);
        let color = |i: usize| {
            let c = (scene.layers.iter())
                .find(|l| l.slot == Slot::Copper(i as u8))
                .map_or(COPPER, |l| l.color);
            // Bright, so it glows against the dimmed board.
            c.map(|v| (v as f32 * 0.8 + 70.0).min(255.0) as u8)
        };
        // A little proud of the copper it covers.
        let z = |i: usize| {
            let up = if i == 0 || i + 1 == n { 0.012 } else { 0.002 };
            [st.cu[i][0] - up, st.cu[i][1] + up]
        };
        let g = &scene.board.geometry;
        let mine = |p: &crate::scene::Prim| {
            (lit.net.is_some() && p.net == lit.net)
                || (matches!(p.source, Source::Pad(_))
                    && (p.component).is_some_and(|c| lit.parts.contains(&(c as usize))))
        };
        for p in scene.prims.iter().filter(|p| mine(p)) {
            let ring = bld.geom_ring(&p.geom);
            let hole = match p.source {
                Source::Pad(i) => g.pads[i].hole.mm() as f32 / 2.0,
                Source::Via(i) => g.vias[i].hole.mm() as f32 / 2.0,
                _ => 0.0,
            };
            let on: Vec<usize> = (0..n).filter(|&i| scene.on_copper(p, i as u8)).collect();
            let b = p.geom.bbox();
            let c = bld.pt((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
            for &i in &on {
                bld.tag = layer_tag(i);
                let (top, side) = (color(i), shade(color(i), 0.8));
                if hole > 0.0 {
                    let rings = [ring.clone(), circle_pts(c[0], c[1], hole, 24)];
                    let (v, t) = tessellate(&rings);
                    bld.slab(&v, &t, z(i)[0], z(i)[1], top, side, None);
                } else {
                    bld.convex_slab(&ring, z(i)[0], z(i)[1], top, side, None);
                }
            }
            bld.tag = TAG_MISC;
            if let (true, Some(&a), Some(&k)) = (hole > 0.0, on.first(), on.last()) {
                bld.tube(c[0], c[1], hole * 0.97, z(k)[0], z(a)[1], [255, 214, 120]);
            }
        }
        for f in scene
            .fills
            .iter()
            .filter(|f| lit.net.is_some() && f.net == lit.net)
        {
            let Slot::Copper(i) = f.slot else { continue };
            let i = i as usize;
            if i >= n {
                continue;
            }
            let pts: Vec<[f32; 2]> = (scene.fill_verts[f.verts.clone()].iter())
                .map(|p| bld.pt(p[0], p[1]))
                .collect();
            bld.tag = layer_tag(i);
            let (top, side) = (color(i), shade(color(i), 0.8));
            let poly = &g.polygons[f.poly];
            let tris = &scene.fill_tris[f.tris.clone()];
            bld.pour(poly, &pts, tris, z(i), top, side, None, None);
        }
        for b in &self.touch.bodies {
            let Some(part) = b.part.map(|p| p as usize) else {
                continue;
            };
            let of = |m: &&Shift| m.part == part || m.with.contains(&part);
            let shift = lit.moving.as_ref().filter(of);
            // Red or amber where the clearance check found fault.
            let tint = match (shift, lit.fault.get(&part)) {
                (Some(m), _) if m.meets => [255u16, 50, 40],
                (Some(_), _) => [20, 215, 255],
                (_, Some(true)) => [255, 50, 40],
                (_, Some(false)) => [255, 165, 20],
                _ if lit.parts.contains(&part) => [20, 215, 255],
                _ => continue,
            };
            let (mid, size) = ([bld.cx, bld.cy], MM_PER_MIL);
            let place = |p: P3, turn: bool| {
                let Some(m) = shift else { return p };
                let o = if turn { [0.0; 2] } else { mid };
                let q = [p[0] / size + o[0], p[1] / size + o[1]].map(f64::from);
                let (mut from, mut to) = (m.from, m.to);
                if turn {
                    for t in [&mut from, &mut to] {
                        (t.x, t.y) = (trace_core::Length(0), trace_core::Length(0));
                    }
                }
                let q = to.to_board(from.to_local(q));
                let z = if from.side == to.side { p[2] } else { -p[2] };
                [(q[0] as f32 - o[0]) * size, (q[1] as f32 - o[1]) * size, z]
            };
            let i0 = bld.m.verts.len() as u32;
            bld.m.verts.extend(b.verts.iter().map(|v| {
                let mut v = *v;
                v.p = place(v.p, false);
                let n = place([0, 1, 2].map(|k| v.n[k] as f32), true);
                let [x, y, z] = n.map(|k| k.round().clamp(-127.0, 127.0) as i8);
                v.n = [x, y, z, v.n[3]];
                // Painted, not plated: a metal shell would look gold.
                v.c[3] = BODY_GLOSS;
                for (k, t) in tint.into_iter().enumerate() {
                    v.c[k] = ((v.c[k] as u16 + 2 * t) / 3) as u8;
                }
                v
            }));
            bld.m.idx.extend(b.idx.iter().map(|i| i0 + i));
        }
        bld.m
    }
}

fn length(v: f32, mm: bool) -> String {
    if mm {
        format!("{v:.2} mm")
    } else {
        format!("{:.0} mil", v / MM_PER_MIL)
    }
}

/// Whether a ring of points holds `p`.
fn inside(ring: &[[f32; 2]], p: [f32; 2]) -> bool {
    let mut odd = false;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            odd = !odd;
        }
    }
    odd
}

/// A builder in the board's frame, with nothing in it.
fn plain(scene: &Scene) -> Builder {
    let b = scene.bounds;
    Builder {
        m: Mesh::default(),
        cx: (b[0] + b[2]) / 2.0,
        cy: (b[1] + b[3]) / 2.0,
        tag: TAG_MISC,
        shine: MATTE,
        cap: None,
        lam: [f32::NAN; 2],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam() -> Camera {
        Camera {
            yaw: 0.4,
            pitch: 0.8,
            dist: 60.0,
            target: [3.0, -2.0, 0.0],
        }
    }

    #[test]
    fn a_held_point_stays_under_the_pointer() {
        let rect = Rect::from_min_size(Pos2::new(100.0, 50.0), egui::vec2(800.0, 600.0));
        let p = [10.0, 5.0, 0.8];
        let mut c = cam();
        let at = c.project(rect, p).unwrap();
        // The ray through where it shows goes through it.
        let (o, d) = c.ray(rect, at);
        let k = dot(sub(p, o), d);
        assert!(len(sub(add(o, d, k), p)) < 1e-3);
        for step in 0..3 {
            match step {
                0 => c.zoom(0.4, p, [1.0, 1e3]),
                1 => c.zoom(0.001, p, [10.0, 1e3]),
                _ => c.turn(0.7, -0.5, p),
            }
            let now = c.project(rect, p).unwrap();
            assert!(now.distance(at) < 0.1, "{step}: {now:?} {at:?}");
        }
    }

    #[test]
    fn a_ray_meets_a_box_and_a_triangle() {
        let (lo, hi) = ([0.0; 3], [1.0; 3]);
        let down = [0.0, 0.0, -1.0];
        assert_eq!(ray_box([0.5, 0.5, 5.0], down, lo, hi), Some(4.0));
        assert_eq!(ray_box([1.5, 0.5, 5.0], down, lo, hi), None);
        let t = [[0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [0.0, 1.0, 1.0]];
        assert_eq!(ray_tri([0.2, 0.2, 5.0], down, t), Some(4.0));
        assert_eq!(ray_tri([0.8, 0.8, 5.0], down, t), None);
        // Not behind the eye.
        assert_eq!(ray_tri([0.2, 0.2, 0.0], down, t), None);
    }
}
