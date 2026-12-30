//! The Pin-field connector window (`trace_core::pinfield`): Samtec's SEAM8
//! and SEAF8 mated between two boards, solved in 3D for a signal contact or
//! a pair and what its neighbours hear.

use crate::antwin::card;
use crate::eyewin::EyePanel;
use crate::matchwin::COLORS;
use crate::pullwin::curves;
use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::channel::Channel;
use trace_core::fem3d::{self, Model};
use trace_core::pinfield::{PinField, Seen};

struct Job {
    rx: mpsc::Receiver<Result<Seen, String>>,
    line: Arc<Mutex<String>>,
    run: Arc<AtomicBool>,
}

pub struct PinWindow {
    pub open: bool,
    of: PinField,
    pattern: &'static str,
    size: [usize; 2],
    ghz: f64,
    /// Second-order elements: slower, and right.
    fine: bool,
    job: Option<Job>,
    /// What is being solved, and whether in second order.
    asked_for: (PinField, bool),
    found: Option<(Seen, PinField, bool)>,
    note: Option<String>,
    eye: EyePanel,
}

impl Default for PinWindow {
    fn default() -> Self {
        PinWindow {
            open: false,
            of: PinField::default(),
            pattern: "se",
            size: [4, 3],
            ghz: 20.0,
            fine: false,
            job: None,
            asked_for: Default::default(),
            found: None,
            note: None,
            eye: EyePanel::default(),
        }
    }
}

fn db(c: &[fem3d::c64]) -> Vec<f64> {
    (c.iter().map(|s| 20.0 * s.norm().max(1e-4).log10())).collect()
}

/// Where a contact or pair is still good, and its delay.
pub fn numbers(ui: &mut egui::Ui, v: &Seen, title: &str) {
    let at = |f: Option<f64>| match f {
        Some(f) => format!("{f:.1} GHz"),
        None => "not in the sweep".into(),
    };
    card(ui, title, |ui| {
        egui::Grid::new("pinf-out").num_columns(2).show(ui, |ui| {
            for (k, t) in [
                ("3 dB lost from", at(v.past(&v.on, -3.0, true))),
                ("10 dB sent back from", at(v.past(&v.back, -10.0, false))),
                ("Delay", format!("{:.0} ps", v.delay())),
            ] {
                ui.label(k);
                ui.strong(t);
                ui.end_row();
            }
        });
    });
}

/// Its curves, and its neighbours'.
pub fn response(ui: &mut egui::Ui, v: &Seen) {
    ui.strong("Sent back and passed on, dB");
    let two = [
        ("Sent back, S11", COLORS[0], db(&v.back)),
        ("Passed on, S21", COLORS[1], db(&v.on)),
    ];
    curves(ui, "GHz", &v.f, &two);
    for (n, far) in [("near", false), ("far", true)] {
        ui.strong(format!("Heard at the {n} end, dB"));
        let all: Vec<_> = (v.heard.iter().take(COLORS.len()).enumerate())
            .map(|(k, h)| {
                let y: Vec<f64> = db(if far { &h.2 } else { &h.1 });
                (
                    h.0.as_str(),
                    COLORS[k],
                    y.iter().map(|d| d.max(-80.0)).collect(),
                )
            })
            .collect();
        curves(ui, "GHz", &v.f, &all);
    }
}

impl PinWindow {
    /// The sizes sold: too much to solve at once here.
    fn whole(&self) -> bool {
        self.size[1] >= 10
    }

    fn again(&mut self) {
        let [r, c] = self.size;
        self.of.whole = f64::from(u8::from(self.whole()));
        if let Some(m) = PinField::pattern(self.pattern, r, c) {
            self.of.map = m;
        }
    }

    /// `se|pair`: solved at once. (For screenshots.)
    pub fn open_spec(&mut self, spec: &str, ctx: &egui::Context) {
        self.open = true;
        self.pattern = if spec == "pair" { "pair" } else { "se" };
        if spec == "whole" {
            self.size = [8, 20];
        }
        self.again();
        if !self.whole() {
            self.start(ctx);
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        // Half of it where the map is the same both ways round.
        let mut c = self.of.clone();
        c.half = 1.0;
        if c.check().is_err() {
            c.half = 0.0;
        }
        let model = match c.model() {
            Ok(m) => m,
            Err(e) => {
                self.note = Some(e);
                return;
            }
        };
        let setup = fem3d::Setup {
            order: if self.fine { 2 } else { 1 },
            ..c.setup(&model, self.ghz, 100)
        };
        self.asked_for = (self.of.clone(), self.fine);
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
            let _ = tx.send(r.and_then(|s| c.seen(&s)));
            g.request_repaint();
        });
        (self.job, self.note) = (Some(Job { rx, line, run }), None);
    }

    /// Shows it; a model to look at in the 3D model window comes back.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<(Model, PinField, f64)> {
        if !self.open {
            return None;
        }
        let back = self.job.as_ref().and_then(|j| match j.rx.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err("The work stopped unexpectedly.".into())),
        });
        if let Some(r) = back {
            self.job = None;
            match r {
                Ok(v) => {
                    let (of, fine) = self.asked_for.clone();
                    self.found = Some((v, of, fine));
                }
                Err(e) => self.note = Some(e),
            }
        }
        let (mut open, mut look) = (self.open, false);
        egui::Window::new("Pin-field connector")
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
                Ok(m) => return Some((m, self.of.clone(), self.ghz / 2.0)),
                Err(e) => self.note = Some(e),
            }
        }
        None
    }

    fn asked(&mut self, ui: &mut egui::Ui) -> bool {
        let mut look = false;
        card(ui, "Samtec SEAM8 with SEAF8, 0.8 mm", |ui| {
            let mut new = false;
            ui.horizontal(|ui| {
                new |= (ui.radio_value(&mut self.pattern, "se", "Single signals")).changed();
                new |= (ui.radio_value(&mut self.pattern, "pair", "Differential pairs")).changed();
            });
            egui::Grid::new("pinf-in").num_columns(2).show(ui, |ui| {
                ui.label("Boards apart");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.of.stack, 7.0, "7 mm");
                    ui.selectable_value(&mut self.of.stack, 10.0, "10 mm");
                });
                ui.end_row();
                ui.label("Rows");
                ui.horizontal(|ui| {
                    for n in [2, 4, 6, 8, 10] {
                        let l = n.to_string();
                        new |= (ui.selectable_value(&mut self.size[0], n, l)).changed();
                    }
                });
                ui.end_row();
                ui.label("Contacts a row")
                    .on_hover_text("Those around the one looked at are enough for its response");
                ui.horizontal(|ui| {
                    for n in [3, 5, 7] {
                        let l = n.to_string();
                        new |= (ui.selectable_value(&mut self.size[1], n, l)).changed();
                    }
                });
                ui.end_row();
                ui.label("or all of it").on_hover_text(
                    "The whole connector: its 3D model and HFSS script, too much to solve here",
                );
                ui.horizontal(|ui| {
                    for n in [10, 20, 30, 40, 50] {
                        let l = n.to_string();
                        new |= (ui.selectable_value(&mut self.size[1], n, l)).changed();
                    }
                });
                ui.end_row();
                for (n, h, v, r) in [
                    ("Up to (GHz)", "", &mut self.ghz, [1.0, 40.0]),
                    (
                        "Plastic's permittivity",
                        "Samtec prints LCP, not its permittivity",
                        &mut self.of.er,
                        [2.0, 5.0],
                    ),
                    (
                        "Pad to its plane (mm)",
                        "On both boards; the ports stand here",
                        &mut self.of.h,
                        [0.05, 1.6],
                    ),
                    ("Boards' permittivity", "", &mut self.of.er_b, [2.0, 12.0]),
                ] {
                    ui.label(n).on_hover_text(h);
                    ui.add(egui::DragValue::new(v).range(r[0]..=r[1]).speed(0.01));
                    ui.end_row();
                }
            });
            if new {
                self.again();
            }
            if !self.whole() {
                ui.separator();
                self.contacts(ui);
            }
        });
        ui.add_enabled(
            !self.whole(),
            egui::Checkbox::new(&mut self.fine, "Second-order elements"),
        )
        .on_hover_text("Closer, and some thirty times slower: from a few minutes to over an hour");
        ui.horizontal(|ui| {
            if let Some(j) = &self.job {
                ui.spinner();
                if ui.button("Stop").clicked() {
                    j.run.store(false, Ordering::Relaxed);
                }
            } else if (ui.add_enabled(!self.whole(), egui::Button::new("Solve in 3D")))
                .on_disabled_hover_text("Choose 3 to 7 contacts a row to solve")
                .clicked()
            {
                let c = ui.ctx().clone();
                self.start(&c);
            }
            look = ui.button("3D model").clicked();
            if ui.button("HFSS script…").clicked() {
                self.script();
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

    fn script(&mut self) {
        // (Of a whole one: ports on the five nearest, resistors on the rest.)
        let made = self.of.script(self.ghz, 6, "connector_hfss");
        let ask = rfd::FileDialog::new().set_file_name("connector_hfss.py");
        self.write(ask, made);
    }

    fn write(&mut self, ask: rfd::FileDialog, made: Result<String, String>) {
        if let Some(p) = ask.save_file() {
            let done = made
                .and_then(|t| std::fs::write(&p, t).map_err(|e| format!("{}: {e}", p.display())));
            self.note = Some(match done {
                Ok(()) => format!("Written: {}", p.display()),
                Err(e) => e,
            });
        }
    }

    /// The contacts, to click. Rows as on the board: A at the top, the pairs
    /// back to back.
    fn contacts(&mut self, ui: &mut egui::Ui) {
        ui.label("Click a contact to change it.");
        let (whole, map) = (self.whole(), &mut self.of.map);
        // (All 50 of a row side by side: small ones.)
        let size = [if whole { 21.0 } else { 26.0 }, 20.0];
        egui::ScrollArea::horizontal()
            .id_salt("pinf-wide")
            .show(ui, |ui| {
                let grid = egui::Grid::new(("pinf-map", whole)).spacing([3.0, 3.0]);
                grid.min_col_width(14.0).show(ui, |ui| {
                    if whole {
                        ui.label("");
                        for c in 1..=map[0].len() {
                            ui.vertical_centered(|ui| ui.weak(c.to_string()));
                        }
                        ui.end_row();
                    }
                    for (r, row) in map.iter_mut().enumerate() {
                        ui.label(((b'A' + r as u8) as char).to_string());
                        for k in row.iter_mut() {
                            let col = match k {
                                'D' | 'P' | 'N' => COLORS[1],
                                'S' => COLORS[0],
                                _ => ui.visuals().weak_text_color(),
                            };
                            let t = egui::RichText::new(k.to_string()).monospace().color(col);
                            if ui.add_sized(size, egui::Button::new(t)).clicked() {
                                *k = match *k {
                                    'G' => 'S',
                                    'S' => '.',
                                    '.' => 'G',
                                    k => k,
                                };
                            }
                        }
                        ui.end_row();
                    }
                });
            });
        ui.weak(if self.pattern == "se" {
            "D looked at, S other signals, G ground, . open"
        } else {
            "P and N looked at, S other signals, G ground, . open"
        });
    }

    fn answer(&mut self, ui: &mut egui::Ui) {
        if self.whole() {
            self.contacts(ui);
            let t = "The whole connector, too much to solve at once here: see it in 3D, or take \
                     it to HFSS (ports on the six signals nearest the one looked at, itself \
                     included, 50 ohm on all the others). For its response choose 3 to 7 \
                     contacts a row: the ones further off hardly change it.";
            ui.add(egui::Label::new(egui::RichText::new(t).weak()).wrap());
            return;
        }
        let Some((v, of, fine)) = &self.found else {
            ui.label("Press Solve in 3D.");
            return;
        };
        if *of != self.of {
            ui.label(egui::RichText::new("Changed since: solve again.").weak());
        }
        numbers(ui, v, "The contact");
        if !*fine {
            let t = "Quick elements: the loss is good to 0.3 dB up to 12 GHz and up to 1 dB \
                     too much above; reflection reads up to 6 dB high. Second-order ones agree \
                     with HFSS within 0.1 and 1 dB.";
            ui.add(egui::Label::new(egui::RichText::new(t).weak()).wrap());
        }
        response(ui, v);
        let pair = of.map.iter().flatten().any(|c| *c == 'P');
        let z = if pair { 100.0 } else { 50.0 };
        if let Ok(mut c) = Channel::of(v, "contact", z) {
            c.ends = ["the terminal's board".into(), "the socket's board".into()];
            self.eye.show(ui, &c);
        }
        let mut save = None;
        ui.horizontal(|ui| {
            if ui.button("Curves (CSV)…").clicked() {
                save = Some(("connector.csv".to_string(), v.csv()));
            }
            if (ui.button("Touchstone…"))
                .on_hover_text("The contact or pair as a two-port")
                .clicked()
            {
                save = Some(("connector.s2p".to_string(), v.touchstone(z)));
            }
        });
        if let Some((name, t)) = save {
            self.write(rfd::FileDialog::new().set_file_name(name), Ok(t));
        }
    }
}
