//! Edge launch: an edge-mount SMA on a grounded coplanar line, with a
//! matching section the optimiser shapes against an S11 goal
//! (`trace_core::edgelaunch`). The connector itself is in the 3D model.

use crate::antwin::{card, goal_view, range_bar, Trial};
use eframe::egui::{self, Color32, Stroke};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::edgelaunch::{self, cpwg_z0, EdgeLaunch, Plan};
use trace_core::optimize::Method;

type Best = Result<Option<edgelaunch::Best>, String>;

struct Run {
    rx: mpsc::Receiver<Best>,
    stop: Arc<AtomicBool>,
    line: Arc<Mutex<String>>,
}

pub struct LaunchWindow {
    pub open: bool,
    launch: EdgeLaunch,
    plan: Plan,
    run: Option<Run>,
    trials: Arc<Mutex<Vec<Trial>>>,
    /// The launch the run started from, and the best it found.
    done: Option<Option<edgelaunch::Best>>,
    note: Option<String>,
    to_3d: Option<(trace_core::fem3d::Model, String, f64)>,
    save: Option<EdgeLaunch>,
    go: bool,
}

impl Default for LaunchWindow {
    fn default() -> Self {
        let launch = EdgeLaunch::default();
        LaunchWindow {
            open: false,
            plan: Plan::new(&launch, 0.5, 10.0),
            launch,
            run: None,
            trials: Default::default(),
            done: None,
            note: None,
            to_3d: None,
            save: None,
            go: false,
        }
    }
}

/// The launch from above: pour, gap, strip, pin and legs.
fn plan_view(ui: &mut egui::Ui, e: &EdgeLaunch) {
    let wide = ui.available_width().min(560.0);
    let half = e.half();
    let long = e.len + e.flange_t;
    let k = (wide / long as f32).min(200.0 / (2.0 * half) as f32);
    let size = egui::vec2(long as f32 * k, 2.0 * half as f32 * k);
    let (r, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter_at(r);
    // Along the board to the right, across it up.
    let at = |x: f64, y: f64| {
        egui::pos2(
            r.left() + (y + e.flange_t) as f32 * k,
            r.center().y - x as f32 * k,
        )
    };
    let rect =
        |x0: f64, x1: f64, y0: f64, y1: f64| egui::Rect::from_two_pos(at(x0, y0), at(x1, y1));
    let copper = Color32::from_rgb(214, 132, 60);
    let board = Color32::from_rgb(40, 74, 52);
    let gold = Color32::from_rgb(226, 200, 84);
    p.rect_filled(rect(-half, half, 0.0, e.len), 0.0, copper);
    for r in e.openings() {
        p.rect_filled(rect(-r[2], r[2], r[0], r[1]), 0.0, board);
    }
    let mut y = 0.0;
    let tail = edgelaunch::Step {
        w: e.w,
        g: e.g,
        l: e.len - e.matched(),
    };
    for s in e.steps.iter().chain([&tail]) {
        p.rect_filled(rect(-s.w / 2.0, s.w / 2.0, y, y + s.l), 0.0, copper);
        y += s.l;
    }
    for v in e.vias() {
        let c = at(v[0], v[1]);
        p.circle_filled(c, (e.via_r as f32 * k).max(1.0), Color32::from_gray(30));
    }
    let edge = Stroke::new(1.0_f32, Color32::from_rgb(120, 100, 30));
    let f = e.flange / 2.0;
    p.rect(rect(-f, f, -e.flange_t, 0.0), 0.0, gold, edge);
    for sx in [-1.0, 1.0] {
        let (a, b) = (e.leg_span / 2.0 - e.leg_w, e.leg_span / 2.0);
        p.rect(rect(sx * a, sx * b, 0.0, e.leg_l), 0.0, gold, edge);
    }
    p.rect(rect(-e.pin_r, e.pin_r, 0.0, e.pin_on), 0.0, gold, edge);
}

fn drag(x: &mut f64, step: f64) -> egui::DragValue<'_> {
    egui::DragValue::new(x)
        .speed(step)
        .max_decimals(3)
        .range(0.0..=200.0)
}

impl LaunchWindow {
    /// `LO/HI[:BUDGET[:STEPS]]`: running at once (`TRACE_OPEN=launch:...`).
    pub fn open_spec(&mut self, spec: &str) {
        self.open = true;
        let v: Vec<&str> = spec.split(':').collect();
        if let Some(Ok(n)) = v.get(2).map(|n| n.parse()) {
            self.launch.set_steps(n);
            self.plan.vary = self.launch.offers();
        }
        if let Some((Ok(lo), Ok(hi))) = v[0].split_once('/').map(|(a, b)| (a.parse(), b.parse())) {
            (self.plan.goals[0].lo, self.plan.goals[0].hi) = (lo, hi);
            self.go = true;
        }
        if let Some(Ok(n)) = v.get(1).map(|n| n.parse()) {
            self.plan.budget = n;
        }
    }

    pub fn take_3d(&mut self) -> Option<(trace_core::fem3d::Model, String, f64)> {
        self.to_3d.take()
    }

    pub fn show(&mut self, ctx: &egui::Context) {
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
        if let Some(e) = self.save.take() {
            self.save_board(&e);
        }
        if !self.open {
            return;
        }
        if std::mem::take(&mut self.go) {
            self.start(ctx);
        }
        let mut open = self.open;
        egui::Window::new("Edge launch (SMA)")
            .open(&mut open)
            .default_size([800.0, 680.0])
            .resizable(true)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.body(ui, ctx));
            });
        self.open = open;
    }

    fn save_board(&mut self, e: &EdgeLaunch) {
        let Some(p) = rfd::FileDialog::new()
            .add_filter("Trace board", &["tracepcb"])
            .set_file_name("edge-launch.tracepcb")
            .save_file()
        else {
            return;
        };
        self.note = Some(match trace_core::file::save(&e.board(), &p) {
            Ok(()) => format!("Saved {}: open it to copy the launch.", p.display()),
            Err(x) => format!("Could not save: {x}"),
        });
    }

    fn body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let busy = self.run.is_some();
        plan_view(ui, &self.launch);
        ui.add_space(4.0);
        ui.add_enabled_ui(!busy, |ui| {
            let was = self.launch.clone();
            egui::CollapsingHeader::new("Board and connector (mm)").show(ui, |ui| {
                egui::Grid::new("launch-dims")
                    .num_columns(4)
                    .spacing(egui::vec2(14.0, 5.0))
                    .show(ui, |ui| {
                        for (i, (k, label)) in EdgeLaunch::KEYS.iter().enumerate() {
                            ui.label(*label);
                            let mut v = self.launch.get(k).unwrap_or(0.0);
                            let whole = *k == "steps";
                            let d = if whole {
                                egui::DragValue::new(&mut v).range(1.0..=6.0).speed(0.05)
                            } else {
                                drag(&mut v, 0.01)
                            };
                            if ui.add(d).changed()
                                && (!whole || v.round() != was.get(k).unwrap_or(0.0))
                            {
                                self.launch.set(k, v);
                            }
                            if i % 2 == 1 {
                                ui.end_row();
                            }
                        }
                    });
            });
            ui.horizontal(|ui| {
                let e = &self.launch;
                ui.label(format!(
                    "Line {:.3} mm wide, {:.3} mm gaps: {:.1} ohm",
                    e.w,
                    e.g,
                    cpwg_z0(e.w, e.g, e.h, e.er)
                ));
                if ui.button("Make it 50 ohm").clicked() {
                    self.launch.w = self.launch.line_width(50.0);
                }
                if ui
                    .button("Clear the matching")
                    .on_hover_text("Every step as wide as the line")
                    .clicked()
                {
                    self.launch.w = (self.launch.w * 1000.0).round() / 1000.0;
                    self.launch.set_steps(self.launch.steps.len());
                }
            });
            // The line changed: steps not matched yet follow it.
            if (self.launch.w, self.launch.g) != (was.w, was.g) && was.plain() == was {
                self.launch.set_steps(self.launch.steps.len());
            }
            let e = &self.launch;
            if (e.leg_span, e.leg_w, e.pin_r, e.pin_on, e.steps.len())
                != (
                    was.leg_span,
                    was.leg_w,
                    was.pin_r,
                    was.pin_on,
                    was.steps.len(),
                )
            {
                self.plan.vary = e.offers();
            }
            card(ui, "Goal", |ui| {
                ui.horizontal_wrapped(|ui| {
                    let g = &mut self.plan.goals[0];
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
                            .range(0.01..=60.0)
                            .speed(0.05)
                            .suffix(" GHz"),
                    );
                    ui.label("to");
                    ui.add(
                        egui::DragValue::new(&mut g.hi)
                            .range(0.02..=67.0)
                            .speed(0.05)
                            .suffix(" GHz"),
                    );
                });
            });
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
            card(ui, "Matching section, from the board's edge (mm)", |ui| {
                egui::Grid::new("launch-vary")
                    .num_columns(6)
                    .spacing(egui::vec2(10.0, 5.0))
                    .show(ui, |ui| {
                        for v in &mut self.plan.vary {
                            let what = match &v.key[..1] {
                                "w" => "width",
                                "g" => "gap",
                                _ => "length",
                            };
                            ui.checkbox(&mut v.on, format!("Step {} {what}", &v.key[1..]));
                            let mut x = self.launch.get(&v.key).unwrap_or(0.0);
                            if ui.add(drag(&mut x, 0.01)).changed() {
                                self.launch.set(&v.key, x);
                            }
                            ui.add_enabled(v.on, drag(&mut v.lo, 0.01));
                            let b = best_of(&v.key).filter(|_| v.on);
                            range_bar(ui, v.lo, v.hi, b);
                            ui.add_enabled(v.on, drag(&mut v.hi, 0.01));
                            match b {
                                Some(b) => ui.strong(format!("best {b:.2}")),
                                None => ui.label(""),
                            };
                            ui.end_row();
                        }
                    });
            });
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("launch-method")
                    .selected_text(self.plan.method.name())
                    .show_ui(ui, |ui| {
                        for m in Method::ALL {
                            ui.selectable_value(&mut self.plan.method, m, m.name());
                        }
                    })
                    .response
                    .on_hover_text(
                        "Bayesian: a machine-learning model of S11 against the dimensions, \
                         trained on every solve, picks the next design to try",
                    );
                ui.add(
                    egui::DragValue::new(&mut self.plan.budget)
                        .range(2..=1000)
                        .prefix("up to ")
                        .suffix(" solves"),
                );
                ui.add(
                    egui::DragValue::new(&mut self.plan.unknowns)
                        .range(40_000..=2_000_000)
                        .speed(5_000)
                        .prefix("up to ")
                        .suffix(" unknowns"),
                );
            });
        });
        ui.add_space(4.0);
        let bad = self.launch.check().err();
        let ready = bad.is_none()
            && self.plan.vary.iter().any(|v| v.on && v.hi > v.lo)
            && self.plan.goals[0].hi > self.plan.goals[0].lo;
        let mut start = false;
        ui.horizontal_wrapped(|ui| {
            let button = |t: &str, c| {
                egui::Button::new(egui::RichText::new(t).strong().color(Color32::WHITE))
                    .fill(c)
                    .rounding(6.0)
                    .min_size(egui::vec2(110.0, 28.0))
            };
            if let Some(r) = &self.run {
                if ui
                    .add(button("Stop", Color32::from_rgb(190, 55, 50)))
                    .clicked()
                {
                    r.stop.store(true, Ordering::Relaxed);
                }
                ui.spinner();
                let n = self.trials.lock().map_or(0, |t| t.len());
                ui.weak(if n == 0 {
                    "the launch as set".to_string()
                } else if n > self.plan.budget {
                    "checking the best on a finer mesh".to_string()
                } else {
                    format!("solve {n} of {}", self.plan.budget)
                });
                if let Ok(l) = r.line.lock() {
                    ui.weak(l.as_str());
                }
            } else {
                let blue = Color32::from_rgb(45, 120, 210);
                start = ui.add_enabled(ready, button("AI optimise", blue)).clicked();
            }
            ui.add_enabled_ui(bad.is_none(), |ui| {
                if ui
                    .button("See it in 3D")
                    .on_hover_text(
                        "With the whole connector. Solve fields there for the E field and the \
                         surface current, still or moving",
                    )
                    .clicked()
                {
                    match self.launch.model(true) {
                        Ok(m) => {
                            let f = self.plan.goals[0].hi;
                            self.to_3d = Some((m, "Edge launch".into(), f));
                        }
                        Err(e) => self.note = Some(e),
                    }
                }
                if ui
                    .button("Save as a board…")
                    .on_hover_text("The copper, cut-outs and vias as a .tracepcb to copy from")
                    .clicked()
                {
                    self.save = Some(self.launch.clone());
                }
            });
        });
        let red = Color32::from_rgb(230, 120, 100);
        if let Some(b) = &bad {
            ui.colored_label(red, b);
        }
        if let Some(n) = &self.note {
            ui.label(n);
        }
        let mut take = None;
        match &self.done {
            None => {}
            Some(None) => {
                ui.label("Nothing beat the launch as set. Try wider limits or more solves.");
            }
            Some(Some(b)) => card(ui, "Result", |ui| {
                let worst =
                    |f: Option<&trace_core::antenna::GoalFit>| f.map_or(0.0, |f| f.worst[0]);
                ui.label(format!(
                    "Worst S11 over the band: {:.1} dB as set, {:.1} dB now (both on a finer mesh).",
                    worst(b.given.fit.as_ref()),
                    worst(b.best.fit.as_ref())
                ));
                if b.best.launch != self.launch && ui.button("Use this launch").clicked() {
                    take = Some(b.best.launch.clone());
                }
            }),
        }
        if let Some(l) = take {
            self.launch = l;
        }
        if let Ok(t) = self.trials.lock() {
            if !t.is_empty() {
                card(ui, "Progress (solve 1 is the launch as set)", |ui| {
                    goal_view(ui, &t, &self.plan.goals)
                });
            }
        }
        if start {
            self.start(ctx);
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        if let Ok(mut t) = self.trials.lock() {
            t.clear();
        }
        self.done = None;
        self.note = None;
        let (launch, plan) = (self.launch.clone(), self.plan.clone());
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
            let mut on = |t: &edgelaunch::Trial| {
                let dims = (plan.vary.iter().filter(|v| v.on))
                    .map(|v| format!("{} {:.2}", v.key, t.launch.get(&v.key).unwrap_or(0.0)))
                    .collect::<Vec<_>>()
                    .join(", ");
                if let Ok(mut l) = t2.lock() {
                    l.push(Trial {
                        dims: match &t.error {
                            Some(e) => format!("{dims}: {e}"),
                            None => dims,
                        },
                        fit: t.fit.clone(),
                        curve: t.curve.iter().map(|c| (c[0], c[1])).collect(),
                    });
                }
                c.request_repaint();
            };
            let _ = tx.send(edgelaunch::run(&launch, &plan, &go, &mut on));
            c.request_repaint();
        });
        self.run = Some(Run { rx, stop, line });
    }
}
