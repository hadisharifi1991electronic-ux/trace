//! Names written on the copper: nets on pads, vias and tracks, pin numbers
//! on pads. Each is sized to what it stands on, turned along it, kept in
//! sight, and left out where it would print over another.

use crate::canvas::View;
use crate::scene::{Geom, Scene, Slot, Source};
use eframe::egui::{self, vec2, Color32, Pos2, Rect, Shape, Vec2};
use std::collections::HashSet;

/// Width of a letter over its height, on average.
const LETTER: f32 = 0.56;
const SHADOW: Color32 = Color32::from_black_alpha(200);
const NET: Color32 = Color32::from_rgb(250, 250, 250);
const PIN: Color32 = Color32::from_rgb(255, 226, 130);

fn long(text: &str, px: f32) -> f32 {
    text.chars().count() as f32 * LETTER * px
}

/// `name` in the largest size up to `most` that fits `room`: whole, else
/// its last part ("/CM5/PWM" as "PWM"); `None` where neither can be read.
fn fit(name: &str, room: f32, most: f32) -> Option<(&str, f32)> {
    let short = name.rsplit('/').next().unwrap_or(name);
    for (text, least) in [(name, 8.0f32), (short, 6.5)] {
        let px = most.min(room / (text.chars().count().max(2) as f32 * LETTER));
        if px >= least.min(most) && px >= 6.0 && !text.is_empty() {
            return Some((text, px));
        }
    }
    None
}

/// The angle brought to where text reads from the left or from below.
fn upright(mut a: f32) -> f32 {
    use std::f32::consts::{FRAC_PI_2, PI};
    while a > FRAC_PI_2 - 1e-3 {
        a -= PI;
    }
    while a < -FRAC_PI_2 - 1e-3 {
        a += PI;
    }
    a
}

/// The part of a line inside `r`.
fn clip(a: Pos2, b: Pos2, r: Rect) -> Option<[Pos2; 2]> {
    let d = b - a;
    let (mut from, mut to) = (0.0f32, 1.0f32);
    for (p, d, lo, hi) in [
        (a.x, d.x, r.left(), r.right()),
        (a.y, d.y, r.top(), r.bottom()),
    ] {
        if d.abs() < 1e-6 {
            if p < lo || p > hi {
                return None;
            }
            continue;
        }
        let (s, t) = ((lo - p) / d, (hi - p) / d);
        from = from.max(s.min(t));
        to = to.min(s.max(t));
    }
    (from < to).then(|| [a + d * from, a + d * to])
}

/// Which places on the screen already have text.
#[derive(Default)]
pub struct Taken(HashSet<(i32, i32)>);

impl Taken {
    const CELL: f32 = 5.0;

    fn cells(at: Pos2, wide: f32, px: f32, angle: f32) -> Vec<(i32, i32)> {
        let (u, v) = (Vec2::angled(angle), Vec2::angled(angle).rot90());
        let n = (wide / Self::CELL).ceil().max(1.0) as i32;
        let mut out = Vec::new();
        for i in 0..=n {
            for side in [-0.35, 0.0, 0.35] {
                let along = (i as f32 / n as f32 - 0.5) * wide;
                let p = at + u * along + v * (side * px);
                out.push((
                    (p.x / Self::CELL).floor() as i32,
                    (p.y / Self::CELL).floor() as i32,
                ));
            }
        }
        out
    }

    /// Takes the place for text centred at `at`, if nothing is there.
    pub fn take(&mut self, at: Pos2, text: &str, px: f32, angle: f32) -> bool {
        let cells = Self::cells(at, long(text, px), px, angle);
        if cells.iter().any(|c| self.0.contains(c)) {
            return false;
        }
        self.0.extend(cells);
        true
    }
}

struct Writer<'a> {
    ui: &'a egui::Ui,
    shapes: &'a mut Vec<Shape>,
    taken: &'a mut Taken,
    left: usize,
}

impl Writer<'_> {
    fn put(
        &mut self,
        at: Pos2,
        text: &str,
        px: f32,
        angle: f32,
        ink: Color32,
        shadow: bool,
    ) -> bool {
        if self.left == 0 || !self.taken.take(at, text, px, angle) {
            return false;
        }
        self.left -= 1;
        if shadow {
            let at = at + vec2(1.0, 1.0);
            crate::canvas::label(self.ui, self.shapes, at, text, px, angle, SHADOW);
        }
        crate::canvas::label(self.ui, self.shapes, at, text, px, angle, ink);
        true
    }
}

/// Where a pad is on the screen: its middle, the way it runs, how long
/// and how wide.
fn lie(g: &Geom, view: &View) -> (Pos2, f32, f32, f32) {
    let turn = if view.flip { 1.0 } else { -1.0 };
    match *g {
        Geom::Circle { x, y, r } => {
            let d = 2.0 * r * view.scale;
            (view.to_screen(x, y), 0.0, d, d)
        }
        Geom::Rect { x, y, sx, sy, rot } => {
            let (l, s) = (sx.max(sy) * view.scale, sx.min(sy) * view.scale);
            let mut a = turn * rot.to_radians();
            // Nearly square: whichever way is the more level.
            let square = l < 1.25 * s && upright(a).abs() > std::f32::consts::FRAC_PI_4;
            if sy > sx * 1.25 || square {
                a += std::f32::consts::FRAC_PI_2;
            }
            (view.to_screen(x, y), upright(a), l, s)
        }
        Geom::Seg { x1, y1, x2, y2, w } => {
            let (a, b) = (view.to_screen(x1, y1), view.to_screen(x2, y2));
            let (d, w) = (b - a, w * view.scale);
            let a0 = if d.length() < 0.25 * w {
                0.0
            } else {
                upright(d.angle())
            };
            (a + d / 2.0, a0, d.length() + w, w)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw(
    ui: &egui::Ui,
    shapes: &mut Vec<Shape>,
    taken: &mut Taken,
    scene: &Scene,
    view: &View,
    visible: [f32; 4],
    active: Slot,
    lifted: Option<u32>,
) {
    let g = &scene.board.geometry;
    let name = |n: Option<u32>| {
        n.and_then(|n| scene.board.nets.get(n as usize))
            .map(|n| n.name.as_str())
            // KiCad's name for a pin left open says nothing on the pad.
            .filter(|n| !n.starts_with("unconnected-("))
    };
    let mut w = Writer {
        ui,
        shapes,
        taken,
        left: 1500,
    };
    let sight = view.rect.shrink(6.0);
    let vias_on = scene.layer_visible(Slot::Vias);
    let here: Vec<_> = (scene.prims.iter())
        .filter(|p| lifted.is_none() || p.component != lifted)
        .filter(|p| crate::canvas::overlaps(p.geom.bbox(), visible))
        .collect();
    // Vias and pads first: a track has more places for its name.
    for p in &here {
        match (p.source, p.geom) {
            (Source::Via(vi), Geom::Circle { x, y, r }) if vias_on => {
                let d = 2.0 * r * view.scale;
                if d < 26.0 {
                    continue;
                }
                let v = &g.vias[vi];
                let span = format!(
                    "{}-{}",
                    v.from_layer.min(v.to_layer) + 1,
                    v.from_layer.max(v.to_layer) + 1
                );
                let px = (d * 0.24).min(16.0);
                let c = view.to_screen(x, y);
                w.put(c - vec2(0.0, px * 0.55), &span, px, 0.0, NET, true);
                if let Some((n, s)) = name(p.net).and_then(|n| fit(n, d * 0.85, px)) {
                    let ink = Color32::from_rgb(120, 230, 230);
                    w.put(c + vec2(0.0, px * 0.65), n, s, 0.0, ink, true);
                }
            }
            (Source::Pad(k), geom) if scene.shows(p) && (p.slot == active || p.all_layers) => {
                let (c, angle, l, s) = lie(&geom, view);
                if s < 14.0 {
                    continue;
                }
                let pad = g.pads.get(k);
                let pin = pad.map(|p| p.name.as_str()).filter(|n| !n.is_empty());
                let net = name(p.net);
                let down = -Vec2::angled(angle).rot90();
                if p.all_layers {
                    // The number in the hole, the net under it.
                    let hole = pad.map_or(0.0, |p| p.hole.mil() as f32) * view.scale;
                    if let Some((t, px)) = pin.and_then(|n| fit(n, hole * 0.8, 13.0)) {
                        w.put(c, t, px, angle, PIN, true);
                    }
                    let ring = (s - hole) / 2.0;
                    let most = (ring * 0.75).min(13.0);
                    if let Some((t, px)) = net.and_then(|n| fit(n, l * 0.7, most)) {
                        w.put(c + down * (hole + ring) / 2.0, t, px, angle, NET, true);
                    }
                    continue;
                }
                let two = s >= 26.0 && pin.is_some() && net.is_some();
                let most = if two { s * 0.36 } else { s * 0.6 }.min(14.0);
                let put_net = net.and_then(|n| fit(n, l * 0.92, most));
                let put_pin = pin.and_then(|n| fit(n, l * 0.92, most));
                match (put_net, put_pin) {
                    (Some((n, a)), Some((k, b))) if two => {
                        w.put(c - down * s * 0.2, k, b, angle, PIN, true);
                        w.put(c + down * s * 0.2, n, a, angle, NET, true);
                    }
                    (Some((n, px)), _) => {
                        w.put(c, n, px, angle, NET, true);
                    }
                    (None, Some((k, px))) => {
                        w.put(c, k, px, angle, PIN, true);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    for p in &here {
        let (
            Source::Track(_) | Source::Arc(_),
            Geom::Seg {
                x1,
                y1,
                x2,
                y2,
                w: wide,
            },
        ) = (p.source, p.geom)
        else {
            continue;
        };
        let wide = wide * view.scale;
        if p.slot != active || wide < 8.0 || !scene.shows(p) {
            continue;
        }
        let Some(n) = name(p.net) else { continue };
        let (a, b) = (view.to_screen(x1, y1), view.to_screen(x2, y2));
        // Along what is in sight of it.
        let Some([a, b]) = clip(a, b, sight) else {
            continue;
        };
        let d = b - a;
        let px = (wide * 0.75).min(14.0);
        let angle = upright(d.angle());
        let short = n.rsplit('/').next().unwrap_or(n);
        for (text, t) in [(n, 0.5), (n, 0.25), (n, 0.75), (short, 0.5)] {
            // Clear of the ends on either side of it.
            let need = long(text, px) + 1.2 * wide;
            if d.length() * (1.0 - 2.0 * (t - 0.5f32).abs()) >= need
                && w.put(
                    a + d * t,
                    text,
                    px,
                    angle,
                    Color32::from_black_alpha(230),
                    false,
                )
            {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn names_fit_or_shorten_and_never_overprint() {
        assert_eq!(fit("GND", 100.0, 14.0), Some(("GND", 14.0)));
        // Too long at a size one can read: the last part of it.
        assert_eq!(
            fit("/CM5/PCIE_PI.RX_N", 60.0, 14.0).unwrap().0,
            "PCIE_PI.RX_N"
        );
        assert_eq!(fit("/CM5/PCIE_PI.RX_N", 20.0, 14.0), None);
        let mut t = Taken::default();
        assert!(t.take(pos2(100.0, 100.0), "GND", 12.0, 0.0));
        assert!(!t.take(pos2(110.0, 103.0), "+5V", 12.0, 0.7));
        assert!(t.take(pos2(100.0, 130.0), "+5V", 12.0, 0.7));
    }

    #[test]
    fn text_reads_from_the_left_or_from_below() {
        use std::f32::consts::{FRAC_PI_2, PI};
        assert!((upright(PI)).abs() < 1e-3);
        assert!((upright(FRAC_PI_2) + FRAC_PI_2).abs() < 1e-3);
        assert!((upright(-FRAC_PI_2) + FRAC_PI_2).abs() < 1e-3);
        assert!((upright(0.7) - 0.7).abs() < 1e-6);
        let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 50.0));
        let [a, b] = clip(pos2(-50.0, 20.0), pos2(300.0, 20.0), r).unwrap();
        assert!((a - pos2(0.0, 20.0)).length() < 0.01, "{a:?}");
        assert!((b - pos2(100.0, 20.0)).length() < 0.01, "{b:?}");
        assert_eq!(clip(pos2(-50.0, 60.0), pos2(300.0, 60.0), r), None);
    }
}
