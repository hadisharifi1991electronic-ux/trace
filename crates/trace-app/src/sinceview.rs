//! Before and after: what changed on the board since it was opened, or
//! against another version of it, drawn on the board itself. What went is
//! red and what came is green; a slider or a slow fade goes from one to the
//! other, parts that moved have an arrow, and the changes can be stepped
//! through one place at a time.

use crate::canvas::View;
use crate::scene::{Geom, Prim, Scene, Slot, Source};
use eframe::egui::{self, pos2, vec2, Color32, Pos2, Rect, RichText, Shape, Stroke};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use trace_core::Board;

const GONE: Color32 = Color32::from_rgb(255, 96, 88);
const CAME: Color32 = Color32::from_rgb(84, 226, 122);
const MOVED: Color32 = Color32::from_rgb(255, 206, 84);

/// Copper or drawing that is on one board only.
struct Bit {
    slot: Slot,
    all_layers: bool,
    geom: Geom,
}

#[derive(Default)]
struct Diff {
    gone: Vec<Bit>,
    came: Vec<Bit>,
    /// Parts in another place: from, to, designator.
    moved: Vec<([f32; 2], [f32; 2], String)>,
    /// Where the changes are, from left to right.
    places: Vec<[f32; 4]>,
    words: String,
}

#[derive(Default)]
pub struct SinceView {
    pub on: bool,
    before: Option<Board>,
    /// What `before` is.
    name: String,
    /// The changes for one state of the board.
    kept: Option<(u64, Diff)>,
    /// From before (0) to now (1).
    fade: f32,
    play: Option<f64>,
    at: Option<usize>,
}

/// A piece the same on both boards has the same key on both.
type Key = (Slot, String, [i32; 6]);

fn key(p: &Prim, board: &Board) -> Key {
    let q = |v: f32| (v * 20.0).round() as i32;
    let g = match p.geom {
        // Either way round it is the same track.
        Geom::Seg { x1, y1, x2, y2, w } => {
            let (a, b) = ([q(x1), q(y1)], [q(x2), q(y2)]);
            let (a, b) = (a.min(b), a.max(b));
            [a[0], a[1], b[0], b[1], q(w), 0]
        }
        Geom::Circle { x, y, r } => [q(x), q(y), q(r), 0, 0, 1],
        Geom::Rect { x, y, sx, sy, rot } => [q(x), q(y), q(sx), q(sy), q(rot.rem_euclid(180.0)), 2],
    };
    let net = p.net.and_then(|n| board.nets.get(n as usize));
    (p.slot, net.map_or(String::new(), |n| n.name.clone()), g)
}

/// Boxes round what lies together: cells of 150 mil that touch.
fn places<'a>(bits: impl Iterator<Item = &'a Geom>) -> Vec<[f32; 4]> {
    const CELL: f32 = 150.0;
    let mut cells: HashMap<(i32, i32), [f32; 4]> = HashMap::new();
    let mut put = |x: f32, y: f32, r: f32| {
        let b = [x - r, y - r, x + r, y + r];
        let c = ((x / CELL).floor() as i32, (y / CELL).floor() as i32);
        let o = cells.entry(c).or_insert(b);
        *o = join(*o, b);
    };
    for g in bits {
        match *g {
            Geom::Seg { x1, y1, x2, y2, w } => {
                let n = ((x2 - x1).hypot(y2 - y1) / 75.0).ceil().max(1.0) as usize;
                for i in 0..=n {
                    let t = i as f32 / n as f32;
                    put(x1 + (x2 - x1) * t, y1 + (y2 - y1) * t, w / 2.0);
                }
            }
            Geom::Circle { x, y, r } => put(x, y, r),
            Geom::Rect { x, y, sx, sy, .. } => put(x, y, sx.max(sy) / 2.0),
        }
    }
    let mut out = Vec::new();
    while let Some(&first) = cells.keys().min() {
        let mut todo = vec![first];
        let mut whole: Option<[f32; 4]> = None;
        while let Some(c) = todo.pop() {
            let Some(b) = cells.remove(&c) else { continue };
            whole = Some(whole.map_or(b, |w| join(w, b)));
            for dx in -1..=1 {
                for dy in -1..=1 {
                    todo.push((c.0 + dx, c.1 + dy));
                }
            }
        }
        out.extend(whole);
    }
    out.sort_by(|a, b| a[0].total_cmp(&b[0]));
    out
}

fn join(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn diff(before: &Scene, now: &Scene) -> Diff {
    let mut left: HashMap<Key, Vec<usize>> = HashMap::new();
    for (i, p) in before.prims.iter().enumerate() {
        left.entry(key(p, &before.board)).or_default().push(i);
    }
    let bit = |p: &Prim| Bit {
        slot: p.slot,
        all_layers: p.all_layers,
        geom: p.geom,
    };
    let mut d = Diff::default();
    // Tracks (with arcs) and vias: gone, come. An arc is many pieces.
    let mut tracks = [HashSet::new(), HashSet::new()];
    let mut vias = [HashSet::new(), HashSet::new()];
    let mut count = |i: usize, p: &Prim| match p.source {
        // A part's own drawing goes with the part.
        _ if p.component.is_some() || !matches!(p.slot, Slot::Copper(_) | Slot::Vias) => {}
        Source::Track(t) => drop(tracks[i].insert((t, false))),
        Source::Arc(a) => drop(tracks[i].insert((a, true))),
        Source::Via(v) => drop(vias[i].insert(v)),
        _ => {}
    };
    for p in &now.prims {
        let same = left.get_mut(&key(p, &now.board)).and_then(Vec::pop);
        if same.is_none() {
            count(1, p);
            d.came.push(bit(p));
        }
    }
    let mut gone: Vec<usize> = left.into_values().flatten().collect();
    gone.sort_unstable();
    for i in gone {
        count(0, &before.prims[i]);
        d.gone.push(bit(&before.prims[i]));
    }
    // Parts, by designator.
    let of = |s: &Scene| -> HashMap<String, ([f32; 2], f64, trace_core::Side)> {
        (s.board.components.iter())
            .map(|c| {
                let at = [c.x.mil() as f32, c.y.mil() as f32];
                (c.designator.clone(), (at, c.rotation_deg, c.side))
            })
            .collect()
    };
    let (old, new) = (of(before), of(now));
    let (mut moved, mut added) = (0, 0);
    for (n, b) in &new {
        let Some(a) = old.get(n) else {
            added += 1;
            continue;
        };
        let far = (a.0[0] - b.0[0]).hypot(a.0[1] - b.0[1]);
        let turned = (a.1 - b.1).rem_euclid(360.0);
        if far > 0.05 || (turned > 0.01 && turned < 359.99) || a.2 != b.2 {
            moved += 1;
            if far > 0.05 {
                d.moved.push((a.0, b.0, n.clone()));
            }
        }
    }
    d.moved.sort_by(|a, b| a.2.cmp(&b.2));
    let removed = old.keys().filter(|n| !new.contains_key(*n)).count();
    d.places = places(d.gone.iter().chain(&d.came).map(|b| &b.geom));
    let mut words = Vec::new();
    let mut say = |n: usize, one: &str, what: &str| {
        if n > 0 {
            let s = if n == 1 { "" } else { "s" };
            words.push(format!("{n} {one}{s} {what}"));
        }
    };
    say(moved, "part", "moved");
    say(added, "part", "added");
    say(removed, "part", "removed");
    say(tracks[1].len(), "track", "new");
    say(tracks[0].len(), "track", "gone");
    say(vias[1].len(), "via", "new");
    say(vias[0].len(), "via", "gone");
    if words.is_empty() {
        words.push(if d.gone.is_empty() && d.came.is_empty() {
            "Nothing changed".into()
        } else {
            "Other changes".into()
        });
    }
    d.words = words.join(", ");
    d
}

impl SinceView {
    /// Compares with `board` from here on.
    pub fn from(&mut self, board: &Board, name: &str) {
        self.before = Some(crate::sinceview::bare(board));
        self.name = name.to_string();
        self.kept = None;
        self.at = None;
        self.fade = 0.5;
        self.play = None;
    }

    fn keep(&mut self, scene: &Scene) -> Option<&Diff> {
        if self.kept.as_ref().is_none_or(|k| k.0 != scene.stamp) {
            let before = Scene::from_board(PathBuf::new(), self.before.clone()?);
            self.kept = Some((scene.stamp, diff(&before, scene)));
            self.at = None;
        }
        self.kept.as_ref().map(|k| &k.1)
    }

    /// The changes over the board, which goes dark behind them.
    pub fn draw(&mut self, shapes: &mut Vec<Shape>, view: &View, scene: &Scene, now: f64) {
        if let Some(t) = self.play {
            // Rests at either end for a while.
            let t = ((now - t) / 3.2).fract() as f32 * 2.0;
            let t = if t > 1.0 { 2.0 - t } else { t };
            self.fade = ((t - 0.2) / 0.6).clamp(0.0, 1.0);
        }
        let fade = self.fade;
        let Some(d) = self.keep(scene) else { return };
        let dark = Color32::from_rgba_unmultiplied(14, 16, 20, 175);
        shapes.push(Shape::rect_filled(view.rect, 0.0, dark));
        let seen = view.visible();
        for (bits, c, k) in [(&d.gone, GONE, 1.0 - fade), (&d.came, CAME, fade)] {
            let c = c.gamma_multiply(0.10 + 0.80 * k);
            for b in bits {
                let on = scene.layer_visible(b.slot)
                    || b.all_layers
                        && scene
                            .layers
                            .iter()
                            .any(|l| matches!(l.slot, Slot::Copper(_)) && l.visible);
                if on && crate::canvas::overlaps(b.geom.bbox(), seen) {
                    crate::canvas::draw(shapes, view, &b.geom, c);
                }
            }
        }
        for (a, b, _) in &d.moved {
            let (a, b) = (view.to_screen(a[0], a[1]), view.to_screen(b[0], b[1]));
            arrow(shapes, a, b);
        }
    }

    /// The strip under the board. Gives a place to go to.
    pub fn strip(&mut self, ui: &egui::Ui, area: Rect, scene: &Scene) -> Option<[f32; 4]> {
        let now = ui.input(|i| i.time);
        self.keep(scene)?;
        let mut go = None;
        let mut again = false;
        let width = (area.width() - 190.0).max(300.0);
        egui::Area::new(egui::Id::new("since_strip"))
            .order(egui::Order::Middle)
            .fixed_pos(pos2(area.left() + 12.0, area.bottom() - 78.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::none()
                    .fill(Color32::from_rgb(24, 27, 32))
                    .stroke(Stroke::new(1.0_f32, crate::studio::ACCENT))
                    .rounding(7.0)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.set_width(width.min(620.0));
                        let d = &self.kept.as_ref().unwrap().1;
                        let n = d.places.len();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&d.words).strong());
                            ui.label(RichText::new(format!("since {}", self.name)).weak());
                            let close = egui::Layout::right_to_left(egui::Align::Center);
                            ui.with_layout(close, |ui| {
                                if ui.small_button("Close").clicked() {
                                    self.on = false;
                                }
                                let tip = "Take the board as it is now for the one before";
                                again = ui
                                    .small_button("Start from here")
                                    .on_hover_text(tip)
                                    .clicked();
                            });
                        });
                        ui.horizontal(|ui| {
                            let name = if self.play.is_some() { "Stop" } else { "Fade" };
                            if ui.button(name).clicked() {
                                self.play = match self.play {
                                    Some(_) => None,
                                    None => Some(now),
                                };
                            }
                            ui.colored_label(GONE, "Before");
                            ui.spacing_mut().slider_width = 150.0;
                            let s = egui::Slider::new(&mut self.fade, 0.0..=1.0).show_value(false);
                            if ui.add(s).changed() {
                                self.play = None;
                            }
                            ui.colored_label(CAME, "Now");
                            ui.separator();
                            let mut step = |by: usize| {
                                let i = match self.at {
                                    Some(i) => (i + by) % n,
                                    None if by == 1 => 0,
                                    None => n - 1,
                                };
                                self.at = Some(i);
                                go = Some(d.places[i]);
                            };
                            ui.add_enabled_ui(n > 0, |ui| {
                                if ui.button("Previous").clicked() {
                                    step(n - 1);
                                }
                                if ui.button("Next").clicked() {
                                    step(1);
                                }
                            });
                            let mut of = |s: String| ui.label(RichText::new(s).weak());
                            match self.at {
                                Some(i) => of(format!("place {} of {n}", i + 1)),
                                None if n == 1 => of("1 place".into()),
                                None => of(format!("{n} places")),
                            };
                        });
                    });
            });
        if again {
            self.from(&scene.board, "you started from here");
        }
        if self.play.is_some() {
            ui.ctx().request_repaint();
        }
        // With what is round it, and never closer than makes sense.
        go.map(|b| {
            let m = (120.0 - (b[2] - b[0]).max(b[3] - b[1]) / 2.0).max(30.0);
            [b[0] - m, b[1] - m, b[2] + m, b[3] + m]
        })
    }
}

/// The board without its 3D models, which are large and not looked at.
fn bare(board: &Board) -> Board {
    let mut b = board.clone();
    b.geometry.models = Default::default();
    b
}

fn arrow(shapes: &mut Vec<Shape>, a: Pos2, b: Pos2) {
    let d = b - a;
    if d.length() < 6.0 {
        return;
    }
    let u = d.normalized();
    let (tip, n) = (b, vec2(-u.y, u.x));
    let head = 9.0f32.min(d.length() * 0.5);
    let line = Stroke::new(2.0_f32, MOVED);
    shapes.push(Shape::line_segment([a, tip - u * head], line));
    shapes.push(Shape::circle_stroke(a, 3.5, line));
    shapes.push(Shape::convex_polygon(
        vec![
            tip,
            tip - u * head + n * head * 0.5,
            tip - u * head - n * head * 0.5,
        ],
        MOVED,
        Stroke::NONE,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_core::{LayerRef, Length, Net, Point, Track};

    #[test]
    fn a_rerouted_track_is_one_gone_and_one_come_in_one_place() {
        let track = |x: f64, y: f64| Track {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(0),
            start: Point::mil(x, y),
            end: Point::mil(x + 100.0, y),
            width: Length::from_mil(6.0),
            text: false,
        };
        let mut a = Board::default();
        a.nets.push(Net {
            name: "A".into(),
            ..Default::default()
        });
        a.geometry.tracks = vec![track(0.0, 0.0), track(3000.0, 0.0)];
        let mut b = a.clone();
        // Drawn the other way round it is the same track.
        let t = &mut b.geometry.tracks[1];
        std::mem::swap(&mut t.start, &mut t.end);
        let scene = |b: &Board| Scene::from_board(PathBuf::new(), b.clone());
        let d = diff(&scene(&a), &scene(&b));
        assert_eq!((&*d.words, d.places.len()), ("Nothing changed", 0));
        b.geometry.tracks[0] = track(0.0, 40.0);
        let d = diff(&scene(&a), &scene(&b));
        assert_eq!((d.gone.len(), d.came.len()), (1, 1));
        assert_eq!(
            (&*d.words, d.places.len()),
            ("1 track new, 1 track gone", 1)
        );
    }
}
