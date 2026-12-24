//! A group of parts on its way over the board: the room each part has, the
//! tracks that follow with Ctrl held, and the connections still open.

use crate::canvas::{draw, draw_clearance, rgba, Halo, View};
use crate::editing::{carried, holds};
use crate::scene::{Scene, Slot, Source};
use eframe::egui::{self, Color32, Shape, Stroke};
use std::collections::HashMap;
use trace_core::drc::PartRoom;
use trace_core::edit::Edit;
use trace_core::group::Group;
use trace_core::select::{Carry, Sel};
use trace_core::{Board, LayerRef};

/// What the message line says as a group is taken.
pub const HINT: &str = "Hold Ctrl to take its tracks along, Space turns it, Escape puts it back.";

struct Made {
    stamp: u64,
    sel: Sel,
    group: Group,
    rooms: Vec<PartRoom>,
    gaps: HashMap<usize, f64>,
}

/// The group being moved, worked out once as it is taken.
#[derive(Default)]
pub struct Carrying(Option<Made>);

impl Carrying {
    fn of(&mut self, board: &Board, stamp: u64, sel: &Sel) -> &Made {
        let made = (self.0.take()).filter(|m| m.stamp == stamp && m.sel == *sel);
        self.0.insert(made.unwrap_or_else(|| {
            let group = Group::new(board, sel);
            let parts: Vec<usize> = group.sel.parts.iter().copied().collect();
            let own = |c: Option<u32>| c.is_some_and(|c| group.sel.parts.contains(&(c as usize)));
            let pads: Vec<usize> = (board.geometry.pads.iter().enumerate())
                .filter(|p| own(p.1.component))
                .map(|p| p.0)
                .collect();
            Made {
                stamp,
                sel: sel.clone(),
                rooms: trace_core::drc::part_rooms(board, &parts),
                gaps: crate::placing::pad_gaps(board, &pads),
                group,
            }
        }))
    }

    pub fn edits(&mut self, scene: &Scene, sel: &Sel, c: &Carry, tracks: bool) -> Vec<Edit> {
        let made = self.of(&scene.board, scene.stamp, sel);
        made.group.edits(&scene.board, c, tracks)
    }

    /// Its open connections, mil.
    pub fn lines(
        &mut self,
        scene: &Scene,
        sel: &Sel,
        c: &Carry,
        tracks: bool,
    ) -> Vec<([f64; 2], [f64; 2])> {
        let made = self.of(&scene.board, scene.stamp, sel);
        made.group.lines(c, tracks)
    }

    /// Draws all but the group itself; what goes over it is returned.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        shapes: &mut Vec<Shape>,
        scene: &Scene,
        view: &View,
        sel: &Sel,
        c: &Carry,
        tracks: bool,
        fonts: &egui::epaint::Fonts,
    ) -> Vec<Shape> {
        let made = self.of(&scene.board, scene.stamp, sel);
        let g = &made.group;
        let mut over = Vec::new();
        let none = Default::default();
        let ends: std::collections::HashSet<usize> = match tracks {
            true => g.ends.iter().map(|e| e.0).collect(),
            false => none,
        };
        let all = if tracks { &g.all } else { &g.sel };
        for (k, &index) in g.sel.parts.iter().enumerate() {
            let halo = Halo {
                index,
                room: made.rooms.get(k),
                gaps: &made.gaps,
                with: &g.sel.parts,
                flips: false,
                xy: &|p| c.xy(p),
                angle: &|a| a + c.deg,
                copper: &|l| l,
                goes: &|q| {
                    holds(all, q) || matches!(q.source, Source::Track(i) if ends.contains(&i))
                },
            };
            over.extend(draw_clearance(shapes, scene, view, &halo, fonts));
        }
        let color = |s: Slot| {
            let l = scene.layers.iter().find(|l| l.slot == s)?;
            l.visible.then(|| rgba(l.color, 0.95))
        };
        if tracks {
            // Its own copper that was not picked.
            for p in &scene.prims {
                if p.component.is_none() && holds(all, p) && !holds(&g.sel, p) {
                    let c1 = match p.all_layers {
                        true => Some(rgba([201, 180, 88], 0.95)),
                        false => color(p.slot),
                    };
                    if let Some(k) = c1 {
                        draw(shapes, view, &carried(&p.geom, c), k);
                    }
                }
            }
            let (changed, bends) = g.stretched(&scene.board, c);
            for t in changed.iter().map(|t| &t.1).chain(&bends) {
                let LayerRef::Copper(l) = t.layer else {
                    continue;
                };
                if let Some(k) = color(Slot::Copper(l)) {
                    draw(shapes, view, &crate::editing::seg(t), k);
                }
            }
        }
        let line = Stroke::new(1.0_f32, Color32::from_rgb(200, 215, 230));
        for (a, b) in g.lines(c, tracks) {
            let ends = [a, b].map(|p| view.to_screen(p[0] as f32, p[1] as f32));
            over.push(Shape::line_segment(ends, line));
        }
        over
    }
}
