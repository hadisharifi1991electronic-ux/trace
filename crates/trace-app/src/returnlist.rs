//! The whole board's return currents: every place where one leaves its
//! track, the worst first, to step through (Reports > Return current:
//! worst places).

use crate::returnview::{brief, room, says, ReturnView};
use eframe::egui::{self, Color32, RichText};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{mpsc, Arc};
use trace_core::returns::{worst, Break, Map};
use trace_core::Board;

struct Job {
    stamp: u64,
    nets: usize,
    done: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<Vec<(u32, Break)>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

struct Found {
    stamp: u64,
    rows: Vec<(u32, Break)>,
    /// The nets in differential pairs.
    pairs: HashSet<String>,
}

#[derive(Default)]
pub struct ReturnList {
    pub open: bool,
    job: Option<Job>,
    found: Option<Found>,
    only_pairs: bool,
    name: String,
    at: Option<usize>,
    /// The board it is of.
    file: std::path::PathBuf,
}

/// Go to this place: the net to light, where, and what to say.
pub struct GoTo {
    pub net: u32,
    pub area: [f64; 4],
    pub words: String,
}

impl ReturnList {
    fn look(&mut self, ctx: &egui::Context, board: &Board, stamp: u64, map: Option<Arc<Map>>) {
        let (tx, rx) = mpsc::channel();
        let (done, stop) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        self.job = Some(Job {
            stamp,
            nets: board.nets.len(),
            done: done.clone(),
            stop: stop.clone(),
            rx,
        });
        let (board, ctx) = (crate::sinceview::bare(board), ctx.clone());
        std::thread::spawn(move || {
            let map = map.unwrap_or_else(|| Arc::new(Map::new(&board)));
            let _ = tx.send(worst(&board, &map, &done, &stop));
            ctx.request_repaint();
        });
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        scene: &crate::scene::Scene,
        view: &ReturnView,
        mm: bool,
    ) -> Option<GoTo> {
        if !self.open {
            self.job = None;
            return None;
        }
        let (board, stamp) = (&scene.board, scene.stamp);
        if self.file != scene.path {
            (self.job, self.found, self.at) = (None, None, None);
            self.file = scene.path.clone();
        }
        if let Some(j) = &self.job {
            match j.rx.try_recv() {
                Ok(rows) => {
                    let pairs = (board.diff_pairs.iter())
                        .chain(&trace_core::zcheck::name_pairs(board))
                        .flat_map(|p| [p.positive.clone(), p.negative.clone()])
                        .collect();
                    let stamp = j.stamp;
                    self.found = Some(Found { stamp, rows, pairs });
                    self.at = None;
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.job = None;
                    self.found = Some(Found {
                        stamp,
                        rows: Vec::new(),
                        pairs: HashSet::new(),
                    });
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(200))
                }
            }
        }
        if self.job.is_none() && self.found.is_none() {
            self.look(ctx, board, stamp, view.planes(stamp));
        }
        let mut open = self.open;
        let mut again = false;
        let mut go = None;
        egui::Window::new("Return current: worst places")
            .open(&mut open)
            .default_width(385.0)
            .default_height(225.0)
            .default_pos(ctx.screen_rect().right_bottom() + egui::vec2(-675.0, -355.0))
            .show(ctx, |ui| {
                if let Some(j) = &self.job {
                    let done = j.done.load(Relaxed);
                    let text = match done {
                        0 => "Reading the planes…".to_string(),
                        n => format!("{n} of {} nets", j.nets),
                    };
                    let part = done as f32 / j.nets.max(1) as f32;
                    ui.add(egui::ProgressBar::new(part).text(text));
                }
                let Some(f) = &self.found else { return };
                let name = |n: u32| board.nets.get(n as usize).map_or("", |n| n.name.as_str());
                ui.horizontal(|ui| {
                    let old = f.stamp != stamp;
                    if old && self.job.is_none() {
                        ui.colored_label(crate::modes::WARN, "The board has changed since.");
                    }
                    again = self.job.is_none() && old && ui.button("Look again").clicked();
                });
                ui.horizontal(|ui| {
                    let hint = "Net name";
                    let edit = egui::TextEdit::singleline(&mut self.name);
                    let r = ui.add(edit.hint_text(hint).desired_width(140.0));
                    let pairs = ui
                        .checkbox(&mut self.only_pairs, "Differential pairs only")
                        .on_hover_text("The fast nets are mostly these");
                    if r.changed() || pairs.changed() {
                        self.at = None;
                    }
                });
                let want = self.name.trim().to_lowercase();
                let rows: Vec<&(u32, Break)> = (f.rows.iter())
                    .filter(|r| !self.only_pairs || f.pairs.contains(name(r.0)))
                    .filter(|r| name(r.0).to_lowercase().contains(&want))
                    .collect();
                if rows.is_empty() {
                    ui.label(match f.rows.is_empty() {
                        true => "Every return current stays under its track, or no layer of this board is a plane.",
                        false => "None of these.",
                    });
                    return;
                }
                let n = rows.len();
                let mut to = None;
                ui.horizontal(|ui| {
                    if ui.button("Previous").clicked() {
                        to = Some(self.at.map_or(n - 1, |i| (i + n - 1) % n));
                    }
                    if ui.button("Next").clicked() {
                        to = Some(self.at.map_or(0, |i| (i + 1) % n));
                    }
                    let lost = rows.iter().filter(|r| r.1.way.is_none()).count();
                    let text = format!("{n} places, {lost} with no way found");
                    ui.label(RichText::new(text).weak());
                });
                ui.separator();
                let tall = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
                let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
                if let Some(i) = to {
                    // Keep the one gone to in sight.
                    let step = tall + ui.spacing().item_spacing.y;
                    area = area.vertical_scroll_offset((i as f32 - 3.0).max(0.0) * step);
                }
                area.show_rows(ui, tall, n, |ui, seen| {
                    for i in seen {
                        let (net, b) = rows[i];
                        let c = match &b.way {
                            None => Color32::from_rgb(255, 110, 110),
                            Some(_) if b.extra() > 200.0 => crate::modes::WARN,
                            Some(_) => ui.visuals().text_color(),
                        };
                        let text = brief(b, name(*net), mm);
                        let row = egui::Button::new(RichText::new(text).color(c))
                            .selected(self.at == Some(i))
                            .frame(self.at == Some(i))
                            .truncate();
                        if ui.add(row).on_hover_text(says(b, mm)).clicked() {
                            to = Some(i);
                        }
                    }
                });
                if let Some(i) = to {
                    self.at = Some(i);
                    let (net, b) = rows[i];
                    go = Some(GoTo {
                        net: *net,
                        area: room(b),
                        words: format!("{}: {}", name(*net), says(b, mm)),
                    });
                }
            });
        if again {
            self.look(ctx, board, stamp, view.planes(stamp));
        }
        self.open = open;
        go
    }
}
