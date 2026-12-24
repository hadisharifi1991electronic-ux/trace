//! Two views of the board side by side that move together: two layers, or
//! the 2D and the 3D view. The one the pointer is in is the one worked in;
//! the other shows the same place, with a cross where the pointer is.

use crate::canvas::View;
use crate::scene::{Scene, Slot};
use crate::App;
use eframe::egui::{self, pos2, vec2, Color32, Rect, RichText, Stroke};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum With {
    /// Another copper layer.
    Layer,
    /// The 3D view.
    Solid,
}

/// The middle of a view, the height it shows (mil), and seen from below.
type Seen = ([f32; 2], f32, bool);

#[derive(Default)]
pub struct Split {
    pub with: Option<With>,
    /// The pointer was last in the right one.
    pub right: bool,
    /// The layer of the pane not worked in.
    other: Option<Slot>,
    /// While the pane not worked in is drawn: it takes no input.
    pub idle: bool,
    /// Where the pointer is on the board, for the other pane.
    pub cross: Option<[f32; 2]>,
    /// Both panes.
    pub whole: Option<Rect>,
    /// What the 2D and the 3D view last showed.
    last: Option<(Seen, Seen)>,
}

fn seen(v: &View) -> Seen {
    let h = v.rect.height() / v.scale.max(1e-6);
    (v.to_board(v.rect.center()), h, v.flip)
}

fn moved(a: Seen, b: Seen) -> bool {
    let far = (a.0[0] - b.0[0]).hypot(a.0[1] - b.0[1]);
    far > 1e-3 * a.1 || (a.1 / b.1 - 1.0).abs() > 1e-3 || a.2 != b.2
}

/// Shows copper layer `slot` alone, with its side's silkscreen.
fn alone(scene: &mut Scene, slot: Slot) -> Vec<bool> {
    let shown = scene.layers.iter().map(|l| l.visible).collect();
    let bottom = Slot::Copper(scene.copper_count.saturating_sub(1));
    for l in &mut scene.layers {
        match l.slot {
            Slot::Copper(_) => l.visible = l.slot == slot,
            Slot::TopSilk => l.visible &= slot == Slot::Copper(0),
            Slot::BottomSilk => l.visible &= slot == bottom,
            _ => {}
        }
    }
    shown
}

impl App {
    /// Splits the view, or makes one of it again.
    pub(crate) fn split_with(&mut self, with: Option<With>) {
        self.split.with = with;
        self.split.last = None;
        if with.is_none() {
            if let Some(r) = self.split.whole.take() {
                self.view_in(r);
            }
            return;
        }
        self.go_board();
        self.mode3d = false;
        self.set_single(false);
        let Some(scene) = &self.scene else { return };
        let bottom = Slot::Copper(scene.copper_count.saturating_sub(1));
        if !matches!(self.active, Slot::Copper(_)) {
            self.active = Slot::Copper(0);
        }
        if self.split.other.is_none_or(|o| o == self.active) {
            self.split.other = Some(match self.active == bottom {
                true => Slot::Copper(0),
                false => bottom,
            });
        }
        self.split.right = false;
    }

    /// One view, two layers, 2D and 3D, one view.
    pub(crate) fn split_next(&mut self) {
        self.split_with(match self.split.with {
            None => Some(With::Layer),
            Some(With::Layer) => Some(With::Solid),
            Some(With::Solid) => None,
        });
    }

    /// The same middle and scale in another place on the screen.
    fn view_in(&mut self, r: Rect) {
        let (at, scale) = (self.view.to_board(self.view.rect.center()), self.view.scale);
        self.view.rect = r;
        self.view.center_on(at, scale);
    }

    /// Both panes. The one worked in goes first: what a click or the end of
    /// a drag does is done before the other is drawn.
    pub(crate) fn show_split(&mut self, ui: &mut egui::Ui, with: With) {
        let whole = ui.available_rect_before_wrap();
        self.split.whole = Some(whole);
        let w = ((whole.width() - 3.0) / 2.0).floor();
        let size = vec2(w, whole.height());
        let panes = [
            Rect::from_min_size(whole.min, size),
            Rect::from_min_size(pos2(whole.right() - w, whole.top()), size),
        ];
        // It stays with the pane where something is under way.
        let busy = ui.input(|i| i.pointer.any_down())
            || self.router.active.is_some()
            || self.moving.is_some()
            || !self.shape.pts.is_empty();
        let at = ui.input(|i| i.pointer.latest_pos());
        let to = at.and_then(|p| panes.iter().position(|r| r.contains(p)));
        if let (false, Some(to)) = (busy, to) {
            if (to == 1) != self.split.right {
                self.split.right = to == 1;
                if with == With::Layer {
                    if let Some(o) = &mut self.split.other {
                        std::mem::swap(o, &mut self.active);
                    }
                }
            }
        }
        let hot = self.split.right as usize;
        if self.view.rect.size() != size {
            self.view_in(panes[0]);
        }
        let mut keep = None;
        for (k, pane) in [(hot, true), (1 - hot, false)] {
            let mut ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(panes[k])
                    .id_salt(("split", k)),
            );
            ui.set_clip_rect(panes[k].intersect(ui.clip_rect()));
            self.split.idle = !pane;
            if with == With::Solid && k == 1 {
                self.view3d.cross = self.split.cross.filter(|_| !pane);
                self.show_3d(&mut ui);
                let over = ui.input(|i| i.pointer.hover_pos());
                if let (true, Some(p), Some(s)) = (pane, over, &self.scene) {
                    self.split.cross = self.view3d.place(s, panes[k], p);
                }
                continue;
            }
            let own = if pane {
                Some(self.active)
            } else {
                self.split.other
            };
            let own = own.filter(|_| with == With::Layer);
            let mine = (self.active, self.view.rect, self.hover.clone());
            let shown = (own.zip(self.scene.as_mut())).map(|(l, s)| alone(s, l));
            if let (Some(l), false) = (own, pane) {
                self.active = l;
            }
            let cursor = self.cursor;
            crate::canvas::show(self, &mut ui);
            if let (Some(shown), Some(s)) = (shown, &mut self.scene) {
                for (l, v) in s.layers.iter_mut().zip(shown) {
                    l.visible = v;
                }
            }
            if pane {
                self.split.cross = self.cursor;
            } else {
                self.cursor = cursor;
                (self.active, self.hover) = (mine.0, mine.2);
                // The right rect for what floats over the board.
                if with == With::Layer {
                    keep = Some(mine.1);
                }
            }
        }
        self.split.idle = false;
        if let Some(r) = keep {
            self.view.rect = r;
        }
        let line = whole.center().x;
        let line = [pos2(line, whole.top()), pos2(line, whole.bottom())];
        ui.painter()
            .line_segment(line, Stroke::new(3.0_f32, Color32::from_gray(70)));
        let edge = Stroke::new(1.0_f32, crate::studio::ACCENT.gamma_multiply(0.8));
        let r = panes[hot].shrink(0.5);
        ui.painter().rect_stroke(r, 0.0, edge);
        self.split_tags(ui, panes, with);
        if with == With::Solid {
            self.move_together();
        }
        self.quick_bar(ui.ctx());
    }

    /// Which layer each pane shows, to pick another, and the way out.
    fn split_tags(&mut self, ui: &egui::Ui, panes: [Rect; 2], with: With) {
        let Some(scene) = &self.scene else { return };
        let layers: Vec<(Slot, String, [u8; 3])> = (scene.layers.iter())
            .filter(|l| matches!(l.slot, Slot::Copper(_)))
            .map(|l| (l.slot, l.name.clone(), l.color))
            .collect();
        let mut out = false;
        for (k, r) in panes.iter().enumerate() {
            let hot = (k == 1) == self.split.right;
            let own = match (with, hot) {
                (With::Solid, _) if k == 1 => continue,
                (With::Solid, _) | (With::Layer, true) => Some(self.active),
                (With::Layer, false) => self.split.other,
            };
            let mut pick = None;
            egui::Area::new(egui::Id::new(("split_tag", k)))
                .order(egui::Order::Middle)
                .fixed_pos(r.left_bottom() + vec2(10.0, -34.0))
                .show(ui.ctx(), |ui| {
                    egui::Frame::none()
                        .fill(Color32::from_rgba_unmultiplied(24, 27, 32, 235))
                        .rounding(5.0)
                        .inner_margin(egui::Margin::symmetric(7.0, 3.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let mine = layers.iter().find(|l| Some(l.0) == own);
                                let name = mine.map_or("Layer", |l| l.1.as_str());
                                let c = mine.map_or([200; 3], |l| l.2);
                                let c = Color32::from_rgb(c[0], c[1], c[2]);
                                let text = RichText::new(name).color(c).strong();
                                ui.menu_button(text, |ui| {
                                    for (slot, name, _) in &layers {
                                        if ui.button(name).clicked() {
                                            pick = Some(*slot);
                                            ui.close_menu();
                                        }
                                    }
                                });
                                if k == 0 {
                                    let tip = "One view again (\\)";
                                    out |=
                                        ui.small_button("Close split").on_hover_text(tip).clicked();
                                }
                            });
                        });
                });
            if let Some(slot) = pick {
                if hot || with == With::Solid {
                    self.active = slot;
                } else {
                    self.split.other = Some(slot);
                }
            }
        }
        if out {
            self.split_with(None);
        }
    }

    /// The 2D and the 3D view at the same place: whichever was moved takes
    /// the other along.
    fn move_together(&mut self) {
        let Some(scene) = &self.scene else { return };
        let flat = seen(&self.view);
        let Some(solid) = self.view3d.seen(scene) else {
            return;
        };
        match self.split.last {
            Some((_, b))
                if moved(solid, b) && !self.split.last.is_some_and(|l| moved(flat, l.0)) =>
            {
                let scale = self.view.rect.height() / solid.1.max(1e-3);
                if solid.2 == b.2 {
                    self.view.center_on(solid.0, scale);
                } else {
                    self.view.flip = solid.2;
                    self.view.center_on(solid.0, scale);
                }
                self.glide = None;
            }
            Some((a, _)) if !moved(flat, a) => return,
            _ => self.view3d.see(scene, flat),
        }
        let solid = self.view3d.seen(scene).unwrap_or(solid);
        self.split.last = Some((seen(&self.view), solid));
    }
}
