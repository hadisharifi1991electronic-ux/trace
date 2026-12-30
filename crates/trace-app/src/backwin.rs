//! The Right-angle backplane connector window (`trace_core::backplane`):
//! columns of Samtec's EBTM header, solved in 3D for one of its pairs and
//! what the pairs around it hear.

use crate::antwin::card;
use crate::pinwin::{numbers, response};
use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::backplane::Backplane;
use trace_core::fem3d::{self, Model, Solution};

struct Job {
    rx: mpsc::Receiver<Result<Solution, String>>,
    line: Arc<Mutex<String>>,
    run: Arc<AtomicBool>,
    of: Backplane,
    fine: bool,
}

struct Found {
    sol: Solution,
    of: Backplane,
    fine: bool,
}

pub struct BackWindow {
    pub open: bool,
    of: Backplane,
    ghz: f64,
    /// Second-order elements: slower, and right.
    fine: bool,
    /// The pair looked at.
    pair: String,
    job: Option<Job>,
    found: Option<Found>,
    note: Option<String>,
}

impl Default for BackWindow {
    fn default() -> Self {
        let of = Backplane::default();
        BackWindow {
            open: false,
            pair: of.middle(),
            of,
            ghz: 20.0,
            fine: false,
            job: None,
            found: None,
            note: None,
        }
    }
}

impl BackWindow {
    /// `:go`: solved at once. (For screenshots.)
    pub fn open_spec(&mut self, spec: &str, ctx: &egui::Context) {
        self.open = true;
        if spec == ":go" {
            self.start(ctx);
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let of = self.of.clone();
        let model = match of.model() {
            Ok(m) => m,
            Err(e) => {
                self.note = Some(e);
                return;
            }
        };
        let setup = fem3d::Setup {
            order: if self.fine { 2 } else { 1 },
            ..of.setup(self.ghz, 80)
        };
        let (tx, rx) = mpsc::channel();
        let line = Arc::new(Mutex::new("meshing".to_string()));
        let run = Arc::new(AtomicBool::new(true));
        let (l, on, g) = (line.clone(), run.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = fem3d::solve(&model, &setup, |m| {
                if let Ok(mut l) = l.lock() {
                    *l = m.to_string();
                }
                g.request_repaint();
                on.load(Ordering::Relaxed)
            });
            let _ = tx.send(r);
            g.request_repaint();
        });
        self.note = None;
        self.job = Some(Job {
            rx,
            line,
            run,
            of,
            fine: self.fine,
        });
    }

    /// Shows it; a model to look at in the 3D model window comes back.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<(Model, f64)> {
        if !self.open {
            return None;
        }
        let back = self.job.as_ref().and_then(|j| match j.rx.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err("The work stopped unexpectedly.".into())),
        });
        // (The job goes only once its answer is there.)
        let done = back.and_then(|r| Some((r, self.job.take()?)));
        if let Some((r, j)) = done {
            match r {
                Ok(sol) => {
                    self.found = Some(Found {
                        sol,
                        of: j.of,
                        fine: j.fine,
                    })
                }
                Err(e) => self.note = Some(e),
            }
        }
        let (mut open, mut look) = (self.open, false);
        egui::Window::new("Right-angle backplane connector")
            .open(&mut open)
            .default_size([1060.0, 800.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(320.0);
                                look = self.asked(ui);
                            });
                            ui.vertical(|ui| self.answer(ui));
                        });
                    });
            });
        self.open = open;
        if look {
            match self.of.model() {
                Ok(m) => return Some((m, self.ghz / 2.0)),
                Err(e) => self.note = Some(e),
            }
        }
        None
    }

    fn asked(&mut self, ui: &mut egui::Ui) -> bool {
        let mut look = false;
        card(ui, "Samtec EBTM-4, right angle, 2.0 mm", |ui| {
            egui::Grid::new("back-in").num_columns(2).show(ui, |ui| {
                ui.label("First column").on_hover_text(
                    "Row A of an odd column is a single signal, of an even one a ground: the \
                     pairs of neighbours are staggered",
                );
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.of.first, 1.0, "odd");
                    ui.selectable_value(&mut self.of.first, 2.0, "even");
                });
                ui.end_row();
                ui.label("Columns").on_hover_text(
                    "A pair hears its own column and the ones beside it, hardly any further. \
                     The 3D model and the HFSS script take as many as you like",
                );
                ui.horizontal(|ui| {
                    for n in [1, 2, 3, 4, 6, 8, 10] {
                        ui.selectable_value(&mut self.of.cols, f64::from(n), n.to_string());
                    }
                });
                ui.end_row();
                for (n, h, v, r) in [
                    ("Up to (GHz)", "", &mut self.ghz, [1.0, 40.0]),
                    (
                        "Signal lead's width (mm)",
                        "In the wafer, where Samtec does not show it: 0.48 with the shield at \
                         0.30 gives the 87.7 ohm of its published curves",
                        &mut self.of.w,
                        [0.3, 0.7],
                    ),
                    (
                        "Lead to its shield (mm)",
                        "In the wafer, where Samtec does not show it",
                        &mut self.of.d,
                        [0.1, 1.2],
                    ),
                    (
                        "Wafer's permittivity",
                        "Air and plastic together: 1.55 gives the time each further row takes \
                         in Samtec's curves",
                        &mut self.of.er,
                        [1.0, 4.0],
                    ),
                ] {
                    ui.label(n).on_hover_text(h);
                    ui.add(egui::DragValue::new(v).range(r[0]..=r[1]).speed(0.01));
                    ui.end_row();
                }
            });
        });
        ui.checkbox(&mut self.fine, "Second-order elements")
            .on_hover_text(
                "Closer (the quick ones read the pairs 12 ohm low), and slower: a column takes \
                 some ten minutes and 6 GB of memory, two together an hour and 11 GB",
            );
        ui.horizontal(|ui| {
            if let Some(j) = &self.job {
                ui.spinner();
                if ui.button("Stop").clicked() {
                    j.run.store(false, Ordering::Relaxed);
                }
            } else {
                let most = if self.fine { 2.0 } else { 4.0 };
                let go = egui::Button::new("Solve in 3D");
                if (ui.add_enabled(self.of.cols <= most, go))
                    .on_disabled_hover_text("Too much at once: up to 4 columns, 2 in second order")
                    .clicked()
                {
                    let c = ui.ctx().clone();
                    self.start(&c);
                }
            }
            look = ui.button("3D model").clicked();
            if ui.button("HFSS script…").clicked() {
                let made = self.of.script(self.ghz, "backplane_hfss");
                self.write("backplane_hfss.py", made);
            }
        });
        if let Some(Ok(l)) = self.job.as_ref().map(|j| j.line.lock()) {
            ui.add(egui::Label::new(egui::RichText::new(l.as_str()).weak()).wrap());
        }
        if let Some(n) = &self.note {
            ui.colored_label(ui.visuals().warn_fg_color, n);
        }
        look
    }

    fn write(&mut self, name: &str, made: Result<String, String>) {
        if let Some(p) = rfd::FileDialog::new().set_file_name(name).save_file() {
            let done = made
                .and_then(|t| std::fs::write(&p, t).map_err(|e| format!("{}: {e}", p.display())));
            self.note = Some(match done {
                Ok(()) => format!("Written: {}", p.display()),
                Err(e) => e,
            });
        }
    }

    fn answer(&mut self, ui: &mut egui::Ui) {
        let Some(f) = &self.found else {
            ui.label("Press Solve in 3D.");
            let t = "A pair is followed from the board's surface to the tip of its contact: the \
                     board's vias and the mating half are not in it. The contacts, their places \
                     and the leads' way down are Samtec's; what is inside a wafer is not \
                     published and stands on the left.";
            ui.add(egui::Label::new(egui::RichText::new(t).weak()).wrap());
            return;
        };
        if f.of != self.of {
            ui.label(egui::RichText::new("Changed since: solve again.").weak());
        }
        let pairs = f.of.pairs();
        if !pairs.iter().any(|p| p.0 == self.pair) {
            self.pair = f.of.middle();
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Pair");
            for (n, ..) in &pairs {
                ui.selectable_value(&mut self.pair, n.clone(), n);
            }
        });
        let v = match f.of.seen(&f.sol, &self.pair) {
            Ok(v) => v,
            Err(e) => {
                ui.label(e);
                return;
            }
        };
        numbers(ui, &v, "The pair, in 100 ohm");
        if !f.fine {
            let t = "Quick elements: they read the pairs some 12 ohm low, so more is sent back \
                     than in the real one; second-order ones are right.";
            ui.add(egui::Label::new(egui::RichText::new(t).weak()).wrap());
        }
        response(ui, &v);
        let mut save = None;
        ui.horizontal(|ui| {
            if ui.button("Curves (CSV)…").clicked() {
                save = Some((format!("{}.csv", self.pair), v.csv()));
            }
            if (ui.button("Touchstone…"))
                .on_hover_text("The pair as a two-port in 100 ohm")
                .clicked()
            {
                save = Some((format!("{}.s2p", self.pair), v.touchstone(100.0)));
            }
            let n = f.sol.n();
            if (ui.button(format!("All {n} ports…")))
                .on_hover_text("Every signal at the board and at its contact, in 50 ohm")
                .clicked()
            {
                save = Some((format!("backplane.s{n}p"), f.sol.touchstone()));
            }
        });
        if let Some((name, t)) = save {
            self.write(&name, Ok(t));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A solve started stays until its answer comes, and that is kept.
    #[test]
    fn the_answer_arrives() {
        let ctx = egui::Context::default();
        let mut w = BackWindow::default();
        w.of.rows = 5.0;
        w.of.cells = 1.0;
        w.ghz = 2.0;
        w.open_spec(":go", &ctx);
        assert!(w.job.is_some(), "{:?}", w.note);
        for _ in 0..600 {
            let _ = ctx.run(Default::default(), |c| {
                w.show(c);
            });
            if w.job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        assert!(w.found.is_some(), "{:?}", w.note);
        assert_eq!(w.pair, "CD1");
    }
}
