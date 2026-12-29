//! The Via design window (`trace_core::viafield`): the antipad, ground vias
//! and pitch of a via or a pair, and how near the next one may stand.

use crate::antwin::card;
use crate::matchwin::COLORS;
use crate::pullwin::curves;
use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use trace_core::fdtd::ViaSetup;
use trace_core::viafield::{self, At, Design, Near, Want};
use trace_core::{Board, Stackup};

type Job = (mpsc::Receiver<Result<Design, String>>, Arc<AtomicBool>);

pub struct ViaFieldWindow {
    pub open: bool,
    want: Want,
    pair: bool,
    /// Layers (and board) the sizes were taken for.
    of: Option<(usize, usize)>,
    job: Option<Job>,
    found: Option<(Design, Stackup)>,
    old: bool,
    /// The neighbour shown, and what comes out with it.
    near: Near,
    seen: Vec<At>,
    note: Option<String>,
    go: bool,
}

impl Default for ViaFieldWindow {
    fn default() -> Self {
        let mut want = Want::new(ViaSetup::new(0, 1));
        want.pitch = [36.0, 36.0];
        ViaFieldWindow {
            open: false,
            want,
            pair: false,
            of: None,
            job: None,
            found: None,
            old: false,
            near: Near {
                away: 100.0,
                along: 0.0,
                fence: 0,
                beside: 100.0,
            },
            seen: Vec::new(),
            note: None,
            go: false,
        }
    }
}

impl ViaFieldWindow {
    /// `PITCH|0/GHZ/ISO`: designed at once. (For screenshots.)
    pub fn open_spec(&mut self, spec: &str) {
        self.open = true;
        let v: Vec<f64> = spec.split('/').filter_map(|v| v.parse().ok()).collect();
        if let [p, ghz, iso] = v[..] {
            self.pair = p > 0.0;
            if self.pair {
                self.want.pitch = [p, p];
            }
            (self.want.ghz, self.want.iso) = (ghz, iso);
        }
        self.go = true;
    }

    fn start(&mut self, ctx: &egui::Context, st: &Stackup) {
        let mut w = self.want.clone();
        w.base.pair = self.pair.then_some(w.pitch[0]);
        w.pitch[1] = w.pitch[1].max(w.pitch[0]);
        let (tx, rx) = mpsc::channel();
        let run = Arc::new(AtomicBool::new(true));
        let (on, c, s) = (run.clone(), ctx.clone(), st.clone());
        std::thread::spawn(move || {
            let _ = tx.send(viafield::design(&s, &w, &|| on.load(Ordering::Relaxed)));
            c.request_repaint();
        });
        (self.job, self.note, self.old) = (Some((rx, run)), None, false);
    }

    fn see(&mut self) {
        if let Some((d, st)) = &self.found {
            match d.response(st, Some(&self.near)) {
                Ok(s) => (self.seen, self.note) = (s, None),
                Err(e) => self.note = Some(e),
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, board: Option<&Board>, stackup: &Stackup) {
        if !self.open {
            return;
        }
        // Without a board's layers: four on 1.6 mm.
        let geo = trace_core::impedance::layer_geometry(stackup);
        let (st, names) = if geo.len() < 2 {
            let s = trace_core::newdoc::stackup(4, 62.0);
            let g = trace_core::impedance::layer_geometry(&s);
            (s, g)
        } else {
            (stackup.clone(), geo)
        };
        let names: Vec<String> = names.into_iter().map(|g| g.name).collect();
        let key = (names.len(), board.map_or(0, |b| b as *const Board as usize));
        if self.of != Some(key) {
            self.of = Some(key);
            let b = &mut self.want.base;
            (b.from, b.to) = (0, names.len() as u8 - 1);
            if let Some((d, p, a)) = board.and_then(trace_core::fdtd::board_via) {
                (b.drill, b.pad, b.antipad) = (d, p, a);
            }
            self.want.antipad = 3.0 * b.pad;
        }
        if std::mem::take(&mut self.go) {
            self.start(ctx, &st);
        }
        let back = self.job.as_ref().and_then(|(j, _)| match j.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err("The work stopped unexpectedly.".into())),
        });
        if let Some(r) = back {
            self.job = None;
            match r {
                Ok(d) => {
                    self.near = d.beside().unwrap_or(self.near);
                    self.found = Some((d, st.clone()));
                    self.see();
                }
                Err(e) => self.note = Some(e),
            }
        }
        let mut open = self.open;
        egui::Window::new("Via design")
            .open(&mut open)
            .default_size([1060.0, 880.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(300.0);
                                self.asked(ui, &names, &st);
                            });
                            ui.vertical(|ui| self.answer(ui));
                        });
                    });
            });
        self.open = open;
    }

    fn asked(&mut self, ui: &mut egui::Ui, names: &[String], st: &Stackup) {
        let old = &mut self.old;
        let w = &mut self.want;
        let mut drag = |ui: &mut egui::Ui, n: &str, h: &str, v: &mut f64, r: [f64; 2]| {
            ui.label(n).on_hover_text(h);
            let e = egui::DragValue::new(v)
                .range(r[0]..=r[1])
                .speed(0.1)
                .max_decimals(2);
            *old |= ui.add(e).changed();
            ui.end_row();
        };
        let mut changed = false;
        card(ui, "The via", |ui| {
            ui.horizontal(|ui| {
                changed |= ui.radio_value(&mut self.pair, false, "Single").changed();
                changed |= (ui.radio_value(&mut self.pair, true, "Differential pair")).changed();
            });
            egui::Grid::new("viad-via").num_columns(2).show(ui, |ui| {
                for (id, n, l) in [
                    ("viad-from", "From layer", &mut w.base.from),
                    ("viad-to", "To layer", &mut w.base.to),
                ] {
                    ui.label(n);
                    egui::ComboBox::from_id_salt(id)
                        .selected_text(names.get(*l as usize).map_or("", |s| s))
                        .show_ui(ui, |ui| {
                            for (k, s) in names.iter().enumerate() {
                                changed |= ui.selectable_value(l, k as u8, s).changed();
                            }
                        });
                    ui.end_row();
                }
                let b = &mut w.base;
                drag(ui, "Drill (mil)", "", &mut b.drill, [2.0, 100.0]);
                drag(ui, "Pad (mil)", "", &mut b.pad, [4.0, 200.0]);
                if self.pair {
                    let t = "Between the middles of the two";
                    drag(ui, "Pitch from (mil)", t, &mut w.pitch[0], [8.0, 400.0]);
                    let t = "The best pitch up to this one is taken";
                    drag(ui, "Pitch to (mil)", t, &mut w.pitch[1], [8.0, 400.0]);
                }
            });
            let t = "Drill the stub away from the other side";
            let e = ui.checkbox(&mut w.base.backdrill, "Backdrilled");
            changed |= e.on_hover_text(t).changed();
        });
        card(ui, "What is wanted", |ui| {
            egui::Grid::new("viad-want").num_columns(2).show(ui, |ui| {
                drag(ui, "Up to (GHz)", "", &mut w.ghz, [0.1, 60.0]);
                drag(
                    ui,
                    "Isolation (dB)",
                    "From the next via or pair",
                    &mut w.iso,
                    [5.0, 100.0],
                );
                drag(
                    ui,
                    "Traces side by side (mil)",
                    "How far its traces and the next one's run beside each other from the vias, on either layer. Often this, not the vias, sets the isolation",
                    &mut w.beside,
                    [0.0, 5000.0],
                );
                drag(
                    ui,
                    "Least gap (mil)",
                    "Copper to copper, and hole to plane",
                    &mut w.gap,
                    [2.0, 50.0],
                );
                drag(
                    ui,
                    "Largest antipad (mil)",
                    "",
                    &mut w.antipad,
                    [6.0, 400.0],
                );
                ui.label("Ground vias, at most");
                for n in [2, 4, 6] {
                    changed |= (ui.selectable_value(&mut w.returns, n, n.to_string())).changed();
                }
                ui.end_row();
            });
        });
        *old |= changed;
        ui.horizontal(|ui| {
            if let Some((_, on)) = &self.job {
                ui.spinner();
                if ui.button("Stop").clicked() {
                    on.store(false, Ordering::Relaxed);
                }
            } else if ui.button("Design").clicked() {
                let c = ui.ctx().clone();
                self.start(&c, st);
            }
        });
        if self.old && self.found.is_some() {
            ui.label(egui::RichText::new("Changed since: design again.").weak());
        }
        if let Some(n) = &self.note {
            ui.colored_label(ui.visuals().warn_fg_color, n);
        }
    }

    fn answer(&mut self, ui: &mut egui::Ui) {
        let Some((d, st)) = &self.found else {
            ui.label("Press Design.");
            return;
        };
        let (mut move_to, mut file) = (None, None);
        ui.vertical(|ui| {
            ui.set_max_width(720.0);
            card(ui, "The best via", |ui| {
                egui::Grid::new("viad-best").num_columns(2).show(ui, |ui| {
                    for (k, v) in d.told() {
                        ui.label(k);
                        ui.strong(v);
                        ui.end_row();
                    }
                    ui.label(format!("Sent back up to {} GHz", d.want.ghz));
                    ui.strong(format!("{:.1} dB", d.worst.back));
                    ui.end_row();
                    ui.label("Lost on the way");
                    ui.strong(format!("{:.2} dB", d.worst.loss));
                    ui.end_row();
                    if let Some(s) = d.drilled {
                        ui.label("Sent back with its stub drilled away");
                        ui.strong(format!("{:.1} dB", s.back));
                        ui.end_row();
                    }
                });
            });
            card(ui, "How near the next one may stand", |ui| {
                let grid = egui::Grid::new("viad-near").num_columns(4).striped(true);
                grid.show(ui, |ui| {
                    ui.label("Middle to middle");
                    for n in ["no via between", "1 ground via", "3"] {
                        ui.label(n);
                    }
                    ui.end_row();
                    for s in &d.near {
                        ui.label(format!("{:.0} mil, {:.2} mm", s.away, s.away * 0.0254));
                        for n in [0, 1, 3] {
                            let Some(h) = s.heard.iter().find(|h| h.0 == n) else {
                                ui.label("no room");
                                continue;
                            };
                            let on = self.near.away == s.away && self.near.fence == n;
                            let t = format!("{:.1} dB", h.1);
                            let t = if -h.1 >= d.want.iso {
                                egui::RichText::new(t).color(COLORS[2]).strong()
                            } else {
                                egui::RichText::new(t)
                            };
                            if ui.selectable_label(on, t).clicked() {
                                move_to = Some((s.away, n));
                            }
                        }
                        ui.end_row();
                    }
                });
                ui.label(match d.least() {
                    Some((a, n)) => format!(
                        "{} dB apart from {a:.0} mil on, {} between.",
                        d.want.iso,
                        match n {
                            0 => "nothing".into(),
                            1 => "one ground via".to_string(),
                            n => format!("{n} ground vias"),
                        }
                    ),
                    None => format!(
                        "None is {} dB apart: further, or on other layers.",
                        d.want.iso
                    ),
                });
            });
        });
        let x: Vec<f64> = self.seen.iter().map(|a| a.f).collect();
        let db = |i: usize, k: usize| -> Vec<f64> {
            let of = |a: &At| 20.0 * a.s[i][k].norm().max(1e-4).log10();
            self.seen.iter().map(of).collect()
        };
        let (near, far) = (db(2, 0), db(3, 0));
        ui.strong("Sent back and passed on, dB");
        curves(
            ui,
            "GHz",
            &x,
            &[
                ("Sent back, S11", COLORS[0], db(0, 0)),
                ("Passed on, S21", COLORS[1], db(1, 0)),
            ],
        );
        ui.strong(format!(
            "Heard by the next one, {:.0} mil away, dB",
            self.near.away
        ));
        curves(
            ui,
            "GHz",
            &x,
            &[
                ("At the near end", COLORS[0], near),
                ("At the far end", COLORS[1], far),
            ],
        );
        ui.horizontal(|ui| {
            for (n, ext) in [
                ("3D view…", "html"),
                ("HFSS script…", "py"),
                ("Touchstone…", "s4p"),
            ] {
                if ui.button(n).clicked() {
                    file = Some(ext);
                }
            }
        });
        let weak = "A fast model of the field between the planes: within about 4 dB of Trace's 3D solver \
                    for what is sent back; for what is heard its 3D solver says up to 6 dB more: leave that margin. For the last word, solve it in HFSS or \
                    with `trace viadesign … solve=300000`.";
        ui.scope(|ui| {
            ui.set_max_width(720.0);
            ui.add(egui::Label::new(egui::RichText::new(weak).weak()).wrap());
        });
        if let Some(ext) = file {
            let near = Some(&self.near);
            let made = |name: &str| -> Result<String, String> {
                Ok(match ext {
                    "html" => {
                        let m = trace_core::fem3d::via_near(st, &d.setup, near)?;
                        trace_core::view3d::html(&m, "Vias")
                    }
                    "py" => d.script(st, near, name)?.script,
                    _ => {
                        let z = if d.setup.pair.is_some() { 100.0 } else { 50.0 };
                        viafield::touchstone(&self.seen, 4, z)
                    }
                })
            };
            let ask = rfd::FileDialog::new().set_file_name(format!("vias.{ext}"));
            if let Some(p) = ask.save_file() {
                let name = p.file_stem().unwrap_or_default().to_string_lossy();
                let done = made(&name).and_then(|t| {
                    std::fs::write(&p, t).map_err(|e| format!("{}: {e}", p.display()))
                });
                self.note = Some(match done {
                    Ok(()) => format!("Written: {}", p.display()),
                    Err(e) => e,
                });
            }
        }
        if let Some((away, fence)) = move_to {
            (self.near.away, self.near.fence) = (away, fence);
            self.see();
        }
    }
}
