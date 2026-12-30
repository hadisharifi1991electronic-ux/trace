//! The eye and the TDR of a part known by its S-parameters
//! (`trace_core::channel`): a panel under the connector windows' answers,
//! and a window of its own for a .s2p or .s4p file.

use crate::antwin::card;
use eframe::egui::{self, Color32, Stroke};
use std::sync::mpsc;
use trace_core::channel::{Channel, Tdr};
use trace_core::eye::{EqChoice, Equaliser, EyeResult, EyeSetup};

/// What is asked of a channel.
#[derive(Clone, Debug, PartialEq)]
struct Ask {
    gbps: f64,
    pam4: bool,
    /// Volts peak to peak.
    swing: f64,
    /// 20 to 80 %, ps; 0: 30 % of a symbol.
    rise: f64,
    crosstalk: bool,
    equalise: bool,
}

impl Default for Ask {
    fn default() -> Self {
        Ask {
            gbps: 25.0,
            pam4: false,
            swing: 0.8,
            rise: 0.0,
            crosstalk: true,
            equalise: false,
        }
    }
}

impl Ask {
    fn setup(&self) -> EyeSetup {
        EyeSetup {
            amplitude: self.swing,
            rise_ps: self.rise,
            pam4: self.pam4,
            ..EyeSetup::default()
        }
    }

    fn work(&self, c: &Channel) -> Result<(EyeResult, Option<EqChoice>), String> {
        let mut s = self.setup();
        let q = (self.equalise)
            .then(|| c.equalise(self.gbps, &s))
            .transpose()?;
        s.eq = q.as_ref().map_or(Equaliser::default(), |q| q.eq);
        Ok((c.eye(self.gbps, &s, self.crosstalk)?, q))
    }
}

type Answer = Result<(EyeResult, Option<EqChoice>), String>;

/// The panel: it works again whenever the channel or a setting changes.
#[derive(Default)]
pub struct EyePanel {
    ask: Ask,
    /// The TDR looks in at the second end.
    second: bool,
    /// For which channel and settings the answer is, or will be.
    of: Option<(Channel, Ask)>,
    job: Option<mpsc::Receiver<Answer>>,
    now: Option<Answer>,
    tdr: Option<[Tdr; 2]>,
}

impl EyePanel {
    pub fn show(&mut self, ui: &mut egui::Ui, c: &Channel) {
        if let Some(r) = self.job.as_ref().and_then(|j| match j.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err("The work stopped unexpectedly.".into())),
        }) {
            (self.now, self.job) = (Some(r), None);
        }
        let same = self.of.as_ref().is_some_and(|o| o.0 == *c);
        if !same {
            self.tdr = Some([c.tdr(false, 0.0), c.tdr(true, 0.0)]);
        }
        let held = ui.input(|i| i.pointer.any_down());
        let asked = same && self.of.as_ref().is_some_and(|o| o.1 == self.ask);
        if self.job.is_none() && !asked && !held {
            let (tx, rx) = mpsc::channel();
            let (q, s, g) = (c.clone(), self.ask.clone(), ui.ctx().clone());
            self.of = Some((c.clone(), s.clone()));
            std::thread::spawn(move || {
                let _ = tx.send(s.work(&q));
                g.request_repaint();
            });
            self.job = Some(rx);
        }
        self.eye(ui, c);
        self.impedance(ui, c);
    }

    fn eye(&mut self, ui: &mut egui::Ui, c: &Channel) {
        let a = &mut self.ask;
        let busy = self.job.is_some();
        card(ui, "Eye diagram", |ui| {
            ui.horizontal_wrapped(|ui| {
                for (gbps, pam4, n) in [
                    (10.0, false, "10 Gb/s"),
                    (25.0, false, "25 Gb/s"),
                    (56.0, true, "56 Gb/s PAM4"),
                ] {
                    let on = a.gbps == gbps && a.pam4 == pam4;
                    if ui.selectable_label(on, n).clicked() {
                        (a.gbps, a.pam4) = (gbps, pam4);
                    }
                }
                ui.separator();
                ui.add(
                    egui::DragValue::new(&mut a.gbps)
                        .range(0.1..=224.0)
                        .speed(0.1)
                        .suffix(" Gb/s"),
                );
                ui.checkbox(&mut a.pam4, "PAM4")
                    .on_hover_text("Four levels, two bits a symbol");
                ui.label("swing");
                ui.add(
                    egui::DragValue::new(&mut a.swing)
                        .range(0.05..=5.0)
                        .speed(0.01)
                        .suffix(" V"),
                );
                ui.label("edge").on_hover_text("20 to 80 %");
                let edge = egui::DragValue::new(&mut a.rise)
                    .range(0.0..=1000.0)
                    .speed(0.1);
                ui.add(edge.custom_formatter(|v, _| match v {
                    0.0 => "30 % of a symbol".into(),
                    v => format!("{v:.1} ps"),
                }));
            });
            ui.horizontal_wrapped(|ui| {
                if !c.heard.is_empty() {
                    ui.checkbox(&mut a.crosstalk, "The neighbours send too")
                        .on_hover_text("Each as strong, each its own data, from its worse end");
                }
                ui.checkbox(&mut a.equalise, "Best equaliser")
                    .on_hover_text("The transmit taps and receive CTLE that open it most");
                if busy {
                    ui.spinner();
                }
            });
            let (e, q) = match &self.now {
                Some(Ok(v)) => v,
                Some(Err(e)) => {
                    ui.colored_label(ui.visuals().warn_fg_color, e.as_str());
                    return;
                }
                None => return,
            };
            ui.horizontal_wrapped(|ui| {
                if e.height > 0.0 {
                    ui.strong(format!("{:.0} mV high", e.height * 1e3));
                    ui.label(format!("({:.0} % of the swing),", 100.0 * e.height_share()));
                    ui.strong(format!("{:.1} ps wide", e.width_ps));
                    ui.label(format!(
                        "({:.0} % of a symbol); jitter {:.1} ps",
                        100.0 * e.width_share(),
                        e.jitter_ps
                    ));
                } else {
                    ui.colored_label(ui.visuals().warn_fg_color, "Closed");
                }
            });
            if e.eyes.len() == 3 {
                let t: Vec<String> = (e.eyes.iter().rev())
                    .map(|[a, b]| format!("{:.0}", (b - a).max(0.0) * 1e3))
                    .collect();
                ui.label(format!("The three eyes, top first: {} mV", t.join(", ")));
            }
            if let Some(q) = q {
                ui.label(q.eq.describe(e.gbps));
            }
            crate::pathwin::eye_plot(ui, e);
            for n in &e.notes {
                ui.add(egui::Label::new(egui::RichText::new(n).weak()).wrap());
            }
            let t = format!(
                "Data goes in at {}; the eye is at {}.",
                c.ends[1], c.ends[0]
            );
            ui.label(egui::RichText::new(t).weak());
        });
    }

    fn impedance(&mut self, ui: &mut egui::Ui, c: &Channel) {
        let Some(t) = &self.tdr else {
            return;
        };
        let second = &mut self.second;
        card(ui, "Impedance along the way (TDR)", |ui| {
            ui.horizontal(|ui| {
                ui.label("Seen from");
                ui.selectable_value(second, false, &c.ends[0]);
                ui.selectable_value(second, true, &c.ends[1]);
            });
            let t = &t[usize::from(*second)];
            ui.label(format!(
                "{:.1} to {:.1} Ω, with an edge of {:.1} ps (the fastest the sweep carries); \
                 delay {:.1} ps",
                t.low,
                t.high,
                t.rise,
                c.delay()
            ));
            tdr_plot(ui, t, c.z);
        });
    }
}

/// Impedance over the time there and back.
fn tdr_plot(ui: &mut egui::Ui, t: &Tdr, z: f64) {
    let (Some(&a), Some(&b)) = (t.t.first(), t.t.last()) else {
        return;
    };
    let w = ui.available_width().clamp(260.0, 700.0);
    let (rect, at) = ui.allocate_exact_size(egui::vec2(w, 190.0), egui::Sense::hover());
    let r = egui::Rect::from_min_max(
        rect.min + egui::vec2(44.0, 8.0),
        rect.max - egui::vec2(10.0, 20.0),
    );
    // (Never closer than 10 % about what it is meant to be.)
    let (low, top) = (t.low.min(0.9 * z), t.high.max(1.1 * z));
    let step = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0]
        .into_iter()
        .find(|s| (top - low) / s <= 6.0)
        .unwrap_or(1000.0);
    let (low, top) = ((low / step).floor() * step, (top / step).ceil() * step);
    let p = ui.painter_at(rect);
    let px = |q: f64| r.left() + r.width() * ((q - a) / (b - a).max(1e-9)) as f32;
    let py = |v: f64| r.top() + r.height() * ((top - v) / (top - low)) as f32;
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let weak = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(11.0);
    let mut v = low;
    while v <= top + 1e-9 {
        p.line_segment(
            [egui::pos2(r.left(), py(v)), egui::pos2(r.right(), py(v))],
            grid,
        );
        p.text(
            egui::pos2(r.left() - 4.0, py(v)),
            egui::Align2::RIGHT_CENTER,
            format!("{v:.0} Ω"),
            font.clone(),
            weak,
        );
        v += step;
    }
    let nought = (0.0, egui::Align2::CENTER_TOP);
    let mid = (0.5 * b, egui::Align2::CENTER_TOP);
    for (q, al) in [nought, mid, (b, egui::Align2::RIGHT_TOP)] {
        let c = egui::pos2(px(q), r.bottom() + 3.0);
        p.text(c, al, format!("{q:.0} ps"), font.clone(), weak);
    }
    let line = (t.t.iter().zip(&t.z))
        .map(|(x, z)| egui::pos2(px(*x), py(*z)))
        .collect();
    let blue = Color32::from_rgb(70, 140, 240);
    p.add(egui::Shape::line(line, Stroke::new(1.9_f32, blue)));
    if let Some(q) = at.hover_pos().filter(|q| r.contains(*q)) {
        let k = ((q.x - r.left()) / r.width() * (t.t.len() - 1) as f32).round() as usize;
        let k = k.min(t.t.len() - 1);
        let x = px(t.t[k]);
        p.line_segment(
            [egui::pos2(x, r.top()), egui::pos2(x, r.bottom())],
            Stroke::new(1.0_f32, weak),
        );
        at.on_hover_text(format!("{:.1} ps there and back: {:.1} Ω", t.t[k], t.z[k]));
    }
}

/// The window for a file.
#[derive(Default)]
pub struct EyeWindow {
    pub open: bool,
    channel: Option<Result<Channel, String>>,
    panel: EyePanel,
}

impl EyeWindow {
    /// `[RATE[,PAM4]:]FILE`. (For screenshots.)
    pub fn open_spec(&mut self, spec: &str) {
        self.open = true;
        let (rate, file) = spec.split_once(':').unwrap_or(("", spec));
        if let Ok(g) = rate.trim_end_matches(",pam4").parse() {
            (self.panel.ask.gbps, self.panel.ask.pam4) = (g, rate.ends_with(",pam4"));
        }
        if !file.is_empty() {
            self.read(std::path::Path::new(file));
        }
    }

    fn read(&mut self, p: &std::path::Path) {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        self.channel =
            Some(trace_core::touchstone::read(p).and_then(|n| Channel::from_file(&n, &name)));
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        let mut open = true;
        egui::Window::new("Eye diagram and TDR")
            .open(&mut open)
            .default_size([780.0, 800.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if ui.button("Open a Touchstone file…").clicked() {
                                let ask = rfd::FileDialog::new()
                                    .add_filter("Touchstone", &["s2p", "s4p", "S2P", "S4P"]);
                                if let Some(p) = ask.pick_file() {
                                    self.read(&p);
                                }
                            }
                            if let Some(Ok(c)) = &self.channel {
                                ui.strong(&c.name);
                            }
                        });
                        match &self.channel {
                            Some(Ok(c)) => self.panel.show(ui, c),
                            Some(Err(e)) => {
                                ui.colored_label(ui.visuals().warn_fg_color, e.as_str());
                            }
                            None => {
                                let t = "A cable, connector or trace as measured or solved: one \
                                         line (.s2p) or a pair (.s4p; which ports belong \
                                         together is found out). From as near 0 GHz as there \
                                         is, up to about the data rate.";
                                ui.add(egui::Label::new(egui::RichText::new(t).weak()).wrap());
                            }
                        }
                    });
            });
        self.open = open;
    }
}
