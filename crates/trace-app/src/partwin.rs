//! Place a component on the board (P, C): a footprint of the board, of an
//! open library or of the standard parts, with its value. It follows the
//! cursor; each click puts one down and brings the next, Escape ends.

use crate::fpview::paint_footprint;
use crate::placing::Moving;
use crate::App;
use eframe::egui::{self, RichText, Sense};
use trace_core::footprint::Footprint;
use trace_core::Side;

/// What goes on being placed.
#[derive(Clone)]
pub struct Again {
    pub fp: Footprint,
    pub value: String,
    pub turn: f64,
    pub side: Side,
}

#[derive(Default)]
pub struct PartWin {
    pub open: bool,
    find: String,
    value: String,
    /// The board's own footprints, read when the window opens.
    own: Vec<Footprint>,
    /// The one chosen, and the group it is listed in.
    pick: Option<(String, Footprint)>,
    pub again: Option<Again>,
    /// The last one was dropped: bring the next.
    pub next: bool,
}

impl App {
    pub fn open_part_window(&mut self) {
        let Some(scene) = &self.scene else { return };
        let b = &scene.board;
        let mut seen = std::collections::HashSet::new();
        let mut board: Vec<Footprint> = (0..b.components.len())
            .filter(|&i| {
                let n = &b.components[i].footprint;
                !n.is_empty() && seen.insert(n.to_ascii_uppercase())
            })
            .filter_map(|i| Footprint::from_part(b, i))
            .collect();
        board.sort_by(|x, y| x.name.cmp(&y.name));
        self.parts.own = board;
        self.parts.open = true;
    }

    pub fn part_window(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.parts.next) && self.moving.is_none() {
            if let Some(a) = self.parts.again.clone() {
                self.place_next(a);
            }
        }
        if !self.parts.open {
            return;
        }
        let mut open = true;
        let mut place = false;
        let mut library = false;
        let w = &mut self.parts;
        let libs = &self.schem.libs;
        egui::Window::new("Place component")
            .open(&mut open)
            .default_pos([300.0, 150.0])
            .default_size([500.0, 380.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .button("Open library…")
                        .on_hover_text("Footprints of a .PcbLib or .IntLib")
                        .clicked()
                    {
                        library = true;
                    }
                    ui.label("Find");
                    ui.add(egui::TextEdit::singleline(&mut w.find).desired_width(160.0));
                });
                let want = w.find.trim().to_ascii_lowercase();
                let fits = |f: &Footprint| {
                    f.name.to_ascii_lowercase().contains(&want)
                        || f.description.to_ascii_lowercase().contains(&want)
                };
                ui.columns(2, |cols| {
                    egui::ScrollArea::vertical()
                        .id_salt("footprints")
                        .auto_shrink([false, false])
                        .show(&mut cols[0], |ui| {
                            let groups = std::iter::once(("On this board".to_string(), &w.own))
                                .chain(libs.footprint_groups());
                            let mut pick = None;
                            for (name, list) in groups {
                                let list: Vec<_> = list.iter().filter(|f| fits(f)).collect();
                                if list.is_empty() {
                                    continue;
                                }
                                egui::CollapsingHeader::new(
                                    RichText::new(format!("{name} ({})", list.len())).strong(),
                                )
                                .id_salt(&name)
                                .default_open(true)
                                .show(ui, |ui| {
                                    for f in list {
                                        let on = (w.pick.as_ref())
                                            .is_some_and(|(g, p)| *g == name && p.name == f.name);
                                        let r = ui
                                            .selectable_label(on, &f.name)
                                            .on_hover_text(&f.description);
                                        if r.clicked() || r.double_clicked() {
                                            pick = Some((name.clone(), f.clone()));
                                        }
                                        place |= r.double_clicked();
                                    }
                                });
                            }
                            if pick.is_some() {
                                w.pick = pick;
                            }
                        });
                    let ui = &mut cols[1];
                    let Some((_, f)) = &w.pick else {
                        ui.weak("Pick a footprint to see it.");
                        return;
                    };
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 200.0),
                        Sense::hover(),
                    );
                    paint_footprint(&ui.painter_at(rect), rect, f);
                    ui.label(RichText::new(&f.name).strong());
                    if !f.description.is_empty() {
                        ui.weak(&f.description);
                    }
                    ui.label(format!("{} pads", f.pads.len()));
                    ui.horizontal(|ui| {
                        ui.label("Value");
                        ui.add(egui::TextEdit::singleline(&mut w.value).desired_width(120.0));
                    });
                    place |= ui
                        .button("Place")
                        .on_hover_text(
                            "It follows the pointer: each click puts one down, \
                             Space turns, L flips, Esc ends",
                        )
                        .clicked();
                });
            });
        w.open = open && !place;
        if library {
            if let Some(p) = rfd::FileDialog::new()
                .add_filter(
                    "Footprint libraries",
                    &["PcbLib", "pcblib", "IntLib", "intlib"],
                )
                .pick_file()
            {
                self.message = Some(match self.schem.libs.load(&p) {
                    Ok(()) => (format!("Opened {}", p.display()), false),
                    Err(e) => (format!("Could not read {}: {e}", p.display()), true),
                });
            }
        }
        if place {
            if let Some((_, fp)) = self.parts.pick.clone() {
                let value = self.parts.value.trim().to_string();
                self.place_next(Again {
                    fp,
                    value,
                    turn: 0.0,
                    side: Side::Top,
                });
            }
        }
    }

    /// Puts one more on the board, following the cursor.
    fn place_next(&mut self, a: Again) {
        self.place_footprint(a.fp.clone(), &a.value);
        if let (Some(m), Some(at)) = (&mut self.moving, self.cursor) {
            let at = [at[0] as f64, at[1] as f64];
            turned(m, a.turn, a.side, at);
        }
        self.parts.again = Some(a);
    }
}

/// Gives a part just placed the turn and side of the one before.
fn turned(m: &mut Moving, turn: f64, side: Side, at: [f64; 2]) {
    m.to.rotation_deg = turn;
    m.to.side = side;
    m.follow(at);
}
