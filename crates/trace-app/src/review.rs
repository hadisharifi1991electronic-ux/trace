//! The walk through a board's problems (Review mode, F8): one at a time,
//! worst kind first, each zoomed to with what is wrong and what the rule
//! asks, until none is left.

use crate::App;
use eframe::egui::{self, Align2, Color32, RichText};
use std::collections::HashSet;
use trace_core::drc::{Item, Kind, Violation};

/// A violation's own mark, which outlives a new check: its kind, its rule
/// and where it is, to the mil.
type Mark = (Kind, String, i64, i64);

fn mark(v: &Violation) -> Mark {
    let at = v.at.map(|c| c.round() as i64);
    (v.kind, v.rule.clone(), at[0], at[1])
}

#[derive(Default)]
pub struct Walk {
    pub open: bool,
    at: Option<Mark>,
    /// Put aside for this session: seen, and not to be shown again.
    aside: HashSet<Mark>,
}

/// The violations left to look at: worst kind first, then across the
/// board.
fn order(list: &[Violation], aside: &HashSet<Mark>) -> Vec<usize> {
    let mut v: Vec<usize> = (0..list.len())
        .filter(|&i| aside.is_empty() || !aside.contains(&mark(&list[i])))
        .collect();
    let worst = |k: Kind| match k {
        Kind::Short => 0,
        Kind::Unrouted => 1,
        Kind::Clearance => 2,
        k => 3 + Kind::ALL.iter().position(|&x| x == k).unwrap_or(0),
    };
    v.sort_by(|&a, &b| {
        let (a, b) = (&list[a], &list[b]);
        (worst(a.kind).cmp(&worst(b.kind)))
            .then(a.at[0].total_cmp(&b.at[0]))
            .then(a.at[1].total_cmp(&b.at[1]))
    });
    v
}

impl App {
    /// To the next problem, or the one before; opens the walk.
    pub(crate) fn walk_step(&mut self, back: bool) {
        self.walk.open = true;
        let v = order(&self.drc.list, &self.walk.aside);
        let Some(last) = v.len().checked_sub(1) else {
            return;
        };
        let now = (self.walk.at.as_ref())
            .and_then(|m| v.iter().position(|&i| mark(&self.drc.list[i]) == *m));
        let k = match (now, back) {
            (None, _) => 0,
            (Some(k), false) if k == last => 0,
            (Some(k), false) => k + 1,
            (Some(0), true) => last,
            (Some(k), true) => k - 1,
        };
        self.walk_to(v[k]);
    }

    fn walk_to(&mut self, i: usize) {
        self.walk.at = self.drc.list.get(i).map(mark);
        self.drc.current = Some(i);
        self.show_violation(i);
        // With its surroundings, wider for a wide pad: the closest zoom
        // leaves nothing to tell where it is.
        let (Some(v), Some(s)) = (self.drc.list.get(i), &self.scene) else {
            return;
        };
        let g = &s.board.geometry;
        let size = |it: &Option<Item>| match it {
            Some(Item::Pad(k)) => (g.pads.get(*k)).map(|p| p.size_x.mil().max(p.size_y.mil())),
            Some(Item::Via(k)) => g.vias.get(*k).map(|v| v.diameter.mil()),
            _ => None,
        };
        let wide = v.items.iter().filter_map(size).fold(0.0, f64::max);
        if !v.items.iter().any(|i| matches!(i, Some(Item::Part(_)))) {
            let h = (2.0 * wide).clamp(90.0, 600.0) as f32;
            let [x, y] = v.at.map(|c| c as f32);
            self.focus = Some(crate::Focus::Area([x - h, y - h, x + h, y + h]));
        }
    }

    pub(crate) fn walk_window(&mut self, ctx: &egui::Context) {
        if !self.walk.open {
            return;
        }
        let v = order(&self.drc.list, &self.walk.aside);
        let now = (self.walk.at.as_ref())
            .and_then(|m| v.iter().position(|&i| mark(&self.drc.list[i]) == *m));
        let (mut step, mut aside, mut close, mut back) = (None, None, false, false);
        egui::Area::new(egui::Id::new("review_walk"))
            .order(egui::Order::Middle)
            .anchor(Align2::CENTER_BOTTOM, [0.0, -96.0])
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(Color32::from_rgb(28, 31, 37))
                    .stroke(egui::Stroke::new(1.0_f32, crate::studio::ACCENT))
                    .rounding(8.0)
                    .inner_margin(egui::Margin::symmetric(14.0, 10.0))
                    .show(ui, |ui| {
                        ui.set_width(520.0);
                        let what = now.and_then(|k| Some((k, self.drc.list.get(v[k])?)));
                        ui.horizontal(|ui| {
                            let head = match (&what, self.drc.count()) {
                                (_, None) => "Checking the board…".to_string(),
                                (Some((k, _)), _) => format!("Problem {} of {}", k + 1, v.len()),
                                (None, _) if v.is_empty() => "No problems left".into(),
                                // The one shown is gone from the list.
                                _ if self.walk.at.is_some() => {
                                    format!("That one is solved. {} left", v.len())
                                }
                                _ => format!("{} problems", v.len()),
                            };
                            ui.label(RichText::new(head).strong().color(Color32::WHITE));
                            if let Some((_, p)) = &what {
                                let c = crate::drc::color(p.kind);
                                ui.label(RichText::new(p.kind.label()).color(c));
                            }
                            let right = egui::Layout::right_to_left(egui::Align::Center);
                            ui.with_layout(right, |ui| {
                                close = ui.small_button("Close").clicked();
                                if !self.walk.aside.is_empty() {
                                    let n = self.walk.aside.len();
                                    back = (ui.small_button(format!("{n} put aside")))
                                        .on_hover_text("Bring them back")
                                        .clicked();
                                }
                            });
                        });
                        if let (Some((_, p)), Some(s)) = (&what, &self.scene) {
                            ui.add(egui::Label::new(trace_core::drc::describe(&s.board, p)).wrap());
                        } else if v.is_empty() && self.drc.no_rules() {
                            ui.weak("The board has no clearance rule, so this says little.");
                        }
                        ui.horizontal(|ui| {
                            let some = !v.is_empty();
                            let b = |t: &str| egui::Button::new(t.to_string()).rounding(5.0);
                            if (ui.add_enabled(some, b("Previous")))
                                .on_hover_text("Shift+F8")
                                .clicked()
                            {
                                step = Some(true);
                            }
                            if (ui.add_enabled(some, b("Next")))
                                .on_hover_text("F8")
                                .clicked()
                            {
                                step = Some(false);
                            }
                            let tip = "Seen and accepted: not shown again until the app is \
                                       closed. The check still counts it";
                            if (ui.add_enabled(what.is_some(), b("Put aside")))
                                .on_hover_text(tip)
                                .clicked()
                            {
                                aside = self.walk.at.clone();
                            }
                        });
                    });
            });
        if back {
            self.walk.aside.clear();
        }
        if let Some(m) = aside {
            // On to the one after it, which takes its place in the order.
            let after = now.and_then(|k| v.get(k + 1).or(v.first()).copied());
            self.walk.aside.insert(m);
            match after.filter(|_| v.len() > 1) {
                Some(i) => self.walk_to(i),
                None => self.walk.at = None,
            }
        }
        if let Some(back) = step {
            self.walk_step(back);
        }
        if close {
            self.walk.open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worst_comes_first_and_what_is_put_aside_stays_away() {
        let v = |kind, x: f64| Violation {
            kind,
            layer: None,
            at: [x, 0.0],
            nets: [None; 2],
            items: [None; 2],
            objects: [None, None],
            found: 0.0,
            need: 0.0,
            rule: "r".into(),
        };
        let list = [
            v(Kind::Width, 5.0),
            v(Kind::Clearance, 9.0),
            v(Kind::Clearance, 2.0),
            v(Kind::Short, 7.0),
        ];
        assert_eq!(order(&list, &HashSet::new()), [3, 2, 1, 0]);
        let aside = HashSet::from([mark(&list[2])]);
        assert_eq!(order(&list, &aside), [3, 1, 0]);
    }
}
