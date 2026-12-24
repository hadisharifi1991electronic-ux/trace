//! Optimise a connector's pad: right-click it on the board, tick what may
//! change, and the 3D FEM looks for the pad size and ground cut-out that
//! meet the S11 goal (`trace_core::padopt`). The winner goes on the board
//! as one edit.

use crate::antwin::{card, goal_view, range_bar, Trial};
use eframe::egui::{self, Color32};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::edit::Edit;
use trace_core::optimize::Method;
use trace_core::padopt::{self, Design, Outcome, PadJob, Plan};
use trace_core::{Board, LayerRef};

struct Run {
    rx: mpsc::Receiver<Result<Outcome, String>>,
    stop: Arc<AtomicBool>,
    line: Arc<Mutex<String>>,
}

/// The pad being worked on, with the board as it was when it was picked.
struct Work {
    name: String,
    board: Arc<Board>,
    generation: u64,
    job: PadJob,
    plan: Plan,
}

#[derive(Default)]
pub struct PadWindow {
    pub open: bool,
    work: Option<Work>,
    run: Option<Run>,
    trials: Arc<Mutex<Vec<Trial>>>,
    done: Option<Outcome>,
    note: Option<String>,
    /// Edits for the app to make, and a model for its 3D window.
    apply: Option<(String, Vec<Edit>)>,
    to_3d: Option<(trace_core::fem3d::Model, String, f64)>,
    /// Start on the next frame (`TRACE_OPEN=pad:...`).
    go: bool,
}

/// The surface pad of a net under `p` (mil), the active layer's first.
pub fn pad_at(board: &Board, p: [f64; 2], active: Option<u8>) -> Option<usize> {
    let hit = |i: &usize| {
        let q = &board.geometry.pads[*i];
        let (s, c) = q.rotation_deg.to_radians().sin_cos();
        let (x, y) = (p[0] - q.at.x.mil(), p[1] - q.at.y.mil());
        let (u, v) = (x * c + y * s, y * c - x * s);
        q.hole.0 == 0
            && q.net.is_some()
            && matches!(q.layer, LayerRef::Copper(_))
            && u.abs() <= q.size_x.mil() / 2.0
            && v.abs() <= q.size_y.mil() / 2.0
    };
    (0..board.geometry.pads.len())
        .filter(hit)
        .min_by_key(|&i| match board.geometry.pads[i].layer {
            LayerRef::Copper(l) if Some(l) == active => 0,
            _ => 1,
        })
}

fn drag(x: &mut f64, step: f64) -> egui::DragValue<'_> {
    egui::DragValue::new(x)
        .speed(step)
        .max_decimals(usize::from(step < 1.0))
        .range(0.0..=500.0)
}

fn dims(job: &PadJob, d: &Design) -> String {
    let mut out = format!("pad {:.1} x {:.1} mil", d.w, d.l);
    if d.depth < 1.0 {
        out += ", no ground cut-out";
    } else {
        out += &format!(
            ", ground cut {:.1} mil past the pad on {:.0} layer{}",
            d.void,
            d.depth,
            if d.depth > 1.0 { "s" } else { "" }
        );
    }
    if job.has_vias() {
        out += &format!(", ground vias {:.1} mil from it", d.via);
    }
    out
}

impl PadWindow {
    /// Opens the window on pad `pad`; gives the status line.
    pub fn open_pad(&mut self, board: &Board, pad: usize, generation: u64) -> (String, bool) {
        if self.run.is_some() {
            self.open = true;
            return ("A pad is being optimised: stop it first.".into(), true);
        }
        let mut b = board.clone();
        b.geometry.models = Default::default();
        let job = match PadJob::new(&b, pad) {
            Ok(j) => j,
            Err(e) => return (format!("Optimise pad: {e}."), true),
        };
        let p = &b.geometry.pads[pad];
        let part = p
            .component
            .and_then(|c| b.components.get(c as usize))
            .map(|c| format!("{}.", c.designator))
            .unwrap_or_default();
        let name = format!("{part}{}", p.name);
        // A band and goal set before are kept for the next pad.
        let g = self.work.as_ref().map(|w| w.plan.goals[0]);
        let mut plan = Plan::new(&job, &b, 0.1, 6.0);
        plan.goals.splice(.., [g.unwrap_or(plan.goals[0])]);
        self.work = Some(Work {
            name: name.clone(),
            board: Arc::new(b),
            generation,
            job,
            plan,
        });
        if let Ok(mut t) = self.trials.lock() {
            t.clear();
        }
        self.done = None;
        self.note = None;
        self.open = true;
        (format!("Optimise pad {name}."), false)
    }

    /// `REF.PAD[:LO/HI[:BUDGET]]`: that pad, running when a band is given.
    pub fn open_spec(&mut self, board: &Board, spec: &str, generation: u64) -> (String, bool) {
        let v: Vec<&str> = spec.split(':').collect();
        let pad = v[0].rsplit_once('.').and_then(|(part, name)| {
            let c = (board.components.iter())
                .position(|c| c.designator.eq_ignore_ascii_case(part))? as u32;
            (board.geometry.pads.iter())
                .position(|p| p.component == Some(c) && p.name.eq_ignore_ascii_case(name))
        });
        let Some(pad) = pad else {
            return (format!("No pad {}.", v[0]), true);
        };
        let m = self.open_pad(board, pad, generation);
        if let (Some(w), Some((lo, hi))) =
            (&mut self.work, v.get(1).and_then(|b| b.split_once('/')))
        {
            if let (Ok(lo), Ok(hi)) = (lo.parse(), hi.parse()) {
                (w.plan.goals[0].lo, w.plan.goals[0].hi) = (lo, hi);
                self.go = !m.1;
            }
            if let Some(Ok(n)) = v.get(2).map(|n| n.parse()) {
                w.plan.budget = n;
            }
        }
        m
    }

    pub fn take_apply(&mut self) -> Option<(String, Vec<Edit>)> {
        self.apply.take()
    }

    pub fn take_3d(&mut self) -> Option<(trace_core::fem3d::Model, String, f64)> {
        self.to_3d.take()
    }

    pub fn show(&mut self, ctx: &egui::Context, generation: u64) {
        if let Some(r) = &self.run {
            match r.rx.try_recv() {
                Ok(o) => {
                    self.run = None;
                    match o {
                        Ok(o) => self.done = Some(o),
                        Err(e) => self.note = Some(e),
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(300))
                }
                Err(_) => {
                    self.run = None;
                    self.note = Some("The solver stopped unexpectedly.".into());
                }
            }
        }
        if !self.open {
            return;
        }
        if std::mem::take(&mut self.go) {
            self.start(ctx);
        }
        let mut open = self.open;
        egui::Window::new("Optimise pad")
            .open(&mut open)
            .default_size([760.0, 640.0])
            .resizable(true)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.body(ui, ctx, generation));
            });
        self.open = open;
    }

    fn body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, generation: u64) {
        let busy = self.run.is_some();
        let Some(w) = &mut self.work else {
            ui.label(
                "Right-click a connector's signal pad on the board and choose Optimise this pad.",
            );
            return;
        };
        ui.label(egui::RichText::new(format!("{}: {}", w.name, dims(&w.job, &w.job.now))).strong());
        ui.label(
            egui::RichText::new(
                "The connector is a 50 ohm port from the pad to the ground beside it, not its real \
                 shape: check the winner with the maker's 3D model if you have one.",
            )
            .small(),
        );
        ui.add_enabled_ui(!busy, |ui| {
            card(ui, "Goal", |ui| {
                ui.horizontal_wrapped(|ui| {
                    let g = &mut w.plan.goals[0];
                    ui.label("S11 at or below");
                    ui.add(
                        egui::DragValue::new(&mut g.db)
                            .range(-60.0..=-3.0)
                            .speed(0.1)
                            .suffix(" dB"),
                    );
                    ui.label("from");
                    ui.add(
                        egui::DragValue::new(&mut g.lo)
                            .range(0.01..=100.0)
                            .speed(0.05)
                            .suffix(" GHz"),
                    );
                    ui.label("to");
                    ui.add(
                        egui::DragValue::new(&mut g.hi)
                            .range(0.02..=110.0)
                            .speed(0.05)
                            .suffix(" GHz"),
                    );
                });
            });
            // The best design so far, for the bars.
            let best = self.trials.lock().ok().and_then(|t| {
                t.iter()
                    .filter(|q| q.fit.is_some())
                    .max_by(|a, b| {
                        let v = |q: &Trial| q.fit.as_ref().map_or(f64::MIN, |f| f.value());
                        v(a).total_cmp(&v(b))
                    })
                    .map(|q| q.dims.clone())
            });
            let best_of = |k: &str| -> Option<f64> {
                best.as_deref()?.split(", ").find_map(|e| {
                    let (n, v) = e.split_once(' ')?;
                    (n == k).then(|| v.parse().ok())?
                })
            };
            card(ui, "What may change (mil)", |ui| {
                egui::Grid::new("pad-opt-vary")
                    .num_columns(5)
                    .spacing(egui::vec2(10.0, 6.0))
                    .show(ui, |ui| {
                        for v in &mut w.plan.vary {
                            ui.checkbox(&mut v.on, Design::label(v.key));
                            let places = usize::from(v.step < 1.0);
                            let step = v.step;
                            ui.add_enabled(v.on, drag(&mut v.lo, step));
                            let b = best_of(v.key).filter(|_| v.on);
                            range_bar(ui, v.lo, v.hi, b);
                            ui.add_enabled(v.on, drag(&mut v.hi, step));
                            match b {
                                Some(b) => ui.strong(format!("best {b:.places$}")),
                                None => ui.weak(format!(
                                    "now {:.places$}",
                                    w.job.now.get(v.key).unwrap_or(0.0)
                                )),
                            };
                            ui.end_row();
                        }
                    });
            });
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("pad-opt-method")
                    .selected_text(w.plan.method.name())
                    .show_ui(ui, |ui| {
                        for m in Method::ALL {
                            ui.selectable_value(&mut w.plan.method, m, m.name());
                        }
                    });
                ui.add(
                    egui::DragValue::new(&mut w.plan.budget)
                        .range(2..=500)
                        .prefix("up to ")
                        .suffix(" solves"),
                );
                ui.add(
                    egui::DragValue::new(&mut w.plan.unknowns)
                        .range(60_000..=2_000_000)
                        .speed(5_000)
                        .prefix("up to ")
                        .suffix(" unknowns"),
                )
                .on_hover_text(
                    "Mesh limit of each 3D solve. Up to about 200,000 a solve is quick; \
                     above that it is several times slower.",
                );
            });
        });
        ui.add_space(4.0);
        let ready = w.plan.vary.iter().any(|v| v.on && v.hi > v.lo)
            && w.plan.goals[0].hi > w.plan.goals[0].lo;
        let budget = w.plan.budget;
        let mut start = false;
        ui.horizontal_wrapped(|ui| {
            let button = |t: &str, c| {
                egui::Button::new(egui::RichText::new(t).strong().color(Color32::WHITE))
                    .fill(c)
                    .rounding(6.0)
                    .min_size(egui::vec2(110.0, 28.0))
            };
            if let Some(r) = &self.run {
                let red = Color32::from_rgb(190, 55, 50);
                if ui.add(button("Stop", red)).clicked() {
                    r.stop.store(true, Ordering::Relaxed);
                }
                ui.spinner();
                let n = self.trials.lock().map_or(0, |t| t.len());
                ui.weak(if n == 0 {
                    "the board as drawn".to_string()
                } else {
                    format!("solve {n} of {budget}")
                });
                if let Ok(l) = r.line.lock() {
                    ui.weak(l.as_str());
                }
            } else {
                let blue = Color32::from_rgb(45, 120, 210);
                start = ui.add_enabled(ready, button("Optimise", blue)).clicked();
            }
        });
        if let Some(n) = &self.note {
            ui.colored_label(Color32::from_rgb(230, 120, 100), n);
        }
        if let Some(o) = &self.done {
            let w = self.work.as_ref().expect("a pad");
            let was = (o.drawn.as_ref()).map_or(String::new(), |f| format!("{:.1} dB", f.worst[0]));
            card(ui, "Result", |ui| match &o.best {
                None => {
                    ui.label(format!(
                        "Nothing beat the pad as drawn (worst S11 {was}). Try wider limits or \
                         more solves."
                    ));
                }
                Some((d, f)) => {
                    ui.label(format!(
                        "Worst S11 over the band: {was} as drawn, {:.1} dB with:",
                        f.worst[0]
                    ));
                    ui.strong(dims(&w.job, d));
                    for t in w.job.warnings(&w.board, d) {
                        ui.colored_label(Color32::from_rgb(230, 160, 60), format!("Note: {t}."));
                    }
                    ui.horizontal_wrapped(|ui| {
                        let same = generation == w.generation;
                        let r = ui
                            .add_enabled(same, egui::Button::new("Put it on the board"))
                            .on_hover_text(
                                "Sizes this pad, adds the pour cutouts, moves the vias and pours \
                                 again: one step, which Ctrl+Z undoes",
                            )
                            .on_disabled_hover_text(
                                "The board has changed since: right-click the pad and start again",
                            );
                        if r.clicked() {
                            match w.job.edits(&w.board, d) {
                                Ok(e) => {
                                    self.apply = Some((format!("Optimised pad {}", w.name), e))
                                }
                                Err(e) => self.note = Some(e),
                            }
                        }
                        if ui.button("See it in 3D").clicked() {
                            let m = (w.job.board_with(&w.board, d))
                                .and_then(|b| w.job.model(&b).map(|m| m.0));
                            match m {
                                Ok(m) => {
                                    let f = w.plan.goals[0].hi;
                                    self.to_3d = Some((m, format!("Pad {}", w.name), f));
                                }
                                Err(e) => self.note = Some(e),
                            }
                        }
                    });
                }
            });
        }
        if let (Ok(t), Some(w)) = (self.trials.lock(), &self.work) {
            if !t.is_empty() {
                card(ui, "Progress (solve 1 is the board as drawn)", |ui| {
                    goal_view(ui, &t, &w.plan.goals)
                });
            }
        }
        if start {
            self.start(ctx);
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let Some(w) = &self.work else {
            return;
        };
        if let Ok(mut t) = self.trials.lock() {
            t.clear();
        }
        self.done = None;
        self.note = None;
        let (board, job, plan) = (w.board.clone(), w.job.clone(), w.plan.clone());
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let line = Arc::new(Mutex::new(String::new()));
        let (s2, l2, t2, c) = (stop.clone(), line.clone(), self.trials.clone(), ctx.clone());
        std::thread::spawn(move || {
            let go = |m: &str| {
                if !m.is_empty() {
                    if let Ok(mut l) = l2.lock() {
                        *l = m.to_string();
                    }
                    c.request_repaint();
                }
                !s2.load(Ordering::Relaxed)
            };
            let mut on = |t: &padopt::Trial| {
                let dims = match &t.design {
                    None => "as drawn".to_string(),
                    Some(d) => Design::KEYS
                        .iter()
                        .filter(|k| **k != "via" || job.has_vias())
                        .map(|k| format!("{k} {:.1}", d.get(k).unwrap_or(0.0)))
                        .collect::<Vec<_>>()
                        .join(", "),
                };
                if let Ok(mut l) = t2.lock() {
                    l.push(Trial {
                        dims: match &t.error {
                            Some(e) => format!("{dims}: {e}"),
                            None => dims,
                        },
                        fit: t.fit.clone(),
                        curve: t.curve.clone(),
                    });
                }
                c.request_repaint();
            };
            let _ = tx.send(padopt::run(&board, &job, &plan, &go, &mut on));
            c.request_repaint();
        });
        self.run = Some(Run { rx, stop, line });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pad_is_found_turned_or_not() {
        let mut b = Board::default();
        let p = trace_core::Pad {
            layer: LayerRef::Copper(0),
            net: Some(0),
            component: None,
            name: "1".into(),
            at: trace_core::Point::mil(100.0, 100.0),
            size_x: trace_core::Length::from_mil(80.0),
            size_y: trace_core::Length::from_mil(20.0),
            hole: trace_core::Length(0),
            shape: trace_core::PadShape::Rect,
            rotation_deg: 90.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        };
        b.geometry.pads.push(p.clone());
        assert_eq!(pad_at(&b, [100.0, 135.0], Some(0)), Some(0));
        assert_eq!(pad_at(&b, [135.0, 100.0], Some(0)), None);
        b.geometry.pads.push(trace_core::Pad {
            layer: LayerRef::Copper(3),
            ..p
        });
        assert_eq!(pad_at(&b, [100.0, 100.0], Some(3)), Some(1));
    }
}
