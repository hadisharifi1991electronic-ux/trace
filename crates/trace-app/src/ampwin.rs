//! The amplifier window (`trace_core::amp`): a transistor's stability, gain
//! and noise on two Smith charts, a resistor that makes it stable, and the
//! matching networks round it, designed and tuned together.

use crate::antwin::card;
use crate::matchwin::{smith_paper, COLORS};
use eframe::egui::{self, Color32, Pos2, Stroke};
use std::sync::mpsc;
use trace_core::amp::{self, Ask, Circle, Device, Made, Place, Steady};
use trace_core::matching::Style;

type Sizes = Vec<(String, String)>;

pub struct AmpWindow {
    pub open: bool,
    ask: Ask,
    /// As read, and with its resistor.
    raw: Option<Device>,
    device: Option<Device>,
    steady: Option<Steady>,
    offered: Vec<Steady>,
    /// Where the charts look, GHz.
    at: f64,
    gain: Option<f64>,
    noise: Option<f64>,
    list: Vec<Made>,
    pick: usize,
    /// The device and wishes the list is of have changed since.
    old: bool,
    sizes: Option<[Sizes; 2]>,
    sizing: Option<mpsc::Receiver<[Sizes; 2]>>,
    job: Option<mpsc::Receiver<Result<Vec<Made>, String>>>,
    note: Option<String>,
    /// An ADS file on its way: what became of it.
    writing: Option<std::sync::mpsc::Receiver<String>>,
    go: bool,
}

impl Default for AmpWindow {
    fn default() -> Self {
        AmpWindow {
            open: false,
            ask: Ask::default(),
            raw: None,
            device: None,
            steady: None,
            offered: Vec::new(),
            at: 2.45,
            gain: None,
            noise: None,
            list: Vec::new(),
            pick: 0,
            old: false,
            sizes: None,
            sizing: None,
            job: None,
            note: None,
            writing: None,
            go: false,
        }
    }
}

impl AmpWindow {
    /// `LO/HI/GIVE/PATH`: designed at once, with the first resistor to
    /// ground at the output if one is needed. (For screenshots.)
    pub fn open_spec(&mut self, spec: &str) {
        self.open = true;
        let v: Vec<&str> = spec.splitn(4, '/').collect();
        if let [lo, hi, give, path] = v[..] {
            self.take(std::path::Path::new(path));
            self.ask.lo = lo.parse().unwrap_or(self.ask.lo);
            self.ask.hi = hi.parse().unwrap_or(self.ask.hi);
            self.ask.give = give.parse().unwrap_or(0.0);
            self.at = 0.5 * (self.ask.lo + self.ask.hi);
            self.steady = (self.offered.iter())
                .find(|r| r.place == Place::ShuntOut)
                .copied();
            self.fit();
            self.go = true;
        }
    }

    fn take(&mut self, p: &std::path::Path) {
        match Device::read(p) {
            Ok(d) => {
                let (a, b) = (d.f[0], d.f[d.f.len() - 1]);
                if self.ask.lo < a || self.ask.hi > b {
                    (self.ask.lo, self.ask.hi) = (a + 0.45 * (b - a), a + 0.5 * (b - a));
                }
                self.at = 0.5 * (self.ask.lo + self.ask.hi);
                self.offered = if d.worst().0 > 1.0 {
                    Vec::new()
                } else {
                    d.steadied()
                };
                (self.steady, self.note) = (None, None);
                self.raw = Some(d);
                self.list.clear();
                self.fit();
            }
            Err(e) => self.note = Some(e),
        }
    }

    fn fit(&mut self) {
        self.device = self.raw.as_ref().map(|d| match self.steady {
            Some(r) => d.with(r.place, r.ohm),
            None => d.clone(),
        });
        self.old = true;
    }

    fn choose(&mut self, k: usize, ctx: &egui::Context) {
        self.pick = k;
        (self.sizes, self.sizing) = (None, None);
        // (A line's width takes a second to find.)
        if let Some(m) = self.list.get(k).cloned() {
            let (tx, rx) = mpsc::channel();
            let c = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send([m.input.sizes(), m.output.sizes()]);
                c.request_repaint();
            });
            self.sizing = Some(rx);
        }
    }

    fn design(&mut self, ctx: &egui::Context) {
        let Some(d) = self.device.clone() else {
            return;
        };
        (self.ask.gain, self.ask.noise) = (self.gain, self.noise);
        let (a, c) = (self.ask.clone(), ctx.clone());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(amp::design(&d, &a));
            c.request_repaint();
        });
        (self.job, self.note, self.old) = (Some(rx), None, false);
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        if let Some(t) = self.writing.as_ref().and_then(|w| w.try_recv().ok()) {
            (self.note, self.writing) = (Some(t), None);
        }
        if std::mem::take(&mut self.go) {
            self.design(ctx);
        }
        if let Some(r) = self.job.as_ref().and_then(|j| match j.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err("The work stopped unexpectedly.".into())),
        }) {
            self.job = None;
            match r {
                Ok(l) => {
                    self.list = l;
                    self.choose(0, ctx);
                }
                Err(e) => self.note = Some(e),
            }
        }
        if let Some(s) = self.sizing.as_ref().and_then(|j| j.try_recv().ok()) {
            (self.sizes, self.sizing) = (Some(s), None);
        }
        let mut open = self.open;
        egui::Window::new("Amplifier")
            .open(&mut open)
            .default_size([1180.0, 820.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(300.0);
                                self.asked(ui);
                            });
                            ui.vertical(|ui| self.answer(ui, ctx));
                        });
                    });
            });
        self.open = open;
    }

    fn asked(&mut self, ui: &mut egui::Ui) {
        card(ui, "Transistor", |ui| {
            if ui
                .button("Touchstone file…")
                .on_hover_text("Its .s2p at the bias you will use, with noise data if there is any")
                .clicked()
            {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("Touchstone", &["s2p"])
                    .pick_file()
                {
                    self.take(&p);
                }
            }
            if let Some(d) = &self.raw {
                ui.label(&d.name);
                let noise = if d.noise.is_empty() {
                    "no noise data"
                } else {
                    "with noise data"
                };
                let t = format!("{} to {} GHz, {noise}", d.f[0], d.f[d.f.len() - 1]);
                ui.label(egui::RichText::new(t).weak());
            }
        });
        let Some(raw) = &self.raw else {
            if let Some(n) = &self.note {
                ui.colored_label(ui.visuals().warn_fg_color, n);
            }
            return;
        };
        let (mut change, mid) = (false, self.at);
        card(ui, "Stability", |ui| {
            let (m, f) = raw.worst();
            if m > 1.0 {
                ui.label(
                    "✔ Stable with any passive source and load, at every frequency of its data.",
                );
                return;
            }
            ui.label(format!("Some sources or loads make it oscillate, worst at {f} GHz. One resistor prevents it:"));
            change |= ui.radio(self.steady.is_none(), "None").clicked() && {
                self.steady = None;
                true
            };
            for r in &self.offered {
                let on = self.steady.is_some_and(|s| s.place == r.place);
                let e = raw.with(r.place, r.ohm).at(mid);
                let t = format!(
                    "{}: {:.0} Ω, {:.1} dB",
                    r.place.label(),
                    r.ohm,
                    amp::most(&e)
                );
                if ui
                    .radio(on, t)
                    .on_hover_text(format!(
                        "The mildest that does it, and the gain left at {mid:.3} GHz"
                    ))
                    .clicked()
                {
                    (self.steady, change) = (Some(*r), true);
                }
            }
            if let Some(s) = &mut self.steady {
                ui.horizontal(|ui| {
                    ui.label("Resistor");
                    let v = egui::DragValue::new(&mut s.ohm)
                        .range(0.1..=1e5)
                        .speed(0.5)
                        .max_decimals(1)
                        .suffix(" Ω");
                    change |= ui.add(v).changed();
                });
                let m = raw.with(s.place, s.ohm).worst().0;
                if m <= 1.0 {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        format!("⚠ Not enough: mu is {m:.2}, it must be above 1."),
                    );
                }
            }
        });
        if change {
            self.fit();
        }
        let a = &mut self.ask;
        card(ui, "Wanted", |ui| {
            egui::Grid::new("amp-ask").num_columns(2).show(ui, |ui| {
                let mut drag = |ui: &mut egui::Ui, n: &str, h: &str, v: &mut f64, r: [f64; 2], d: usize| {
                    ui.label(n).on_hover_text(h);
                    let by = 0.002 * v.abs().max(2.0);
                    let e = egui::DragValue::new(v).range(r[0]..=r[1]).speed(by).fixed_decimals(d);
                    self.old |= ui.add(e).changed();
                    ui.end_row();
                };
                drag(ui, "From (GHz)", "", &mut a.lo, [1e-4, 500.0], 3);
                drag(ui, "To (GHz)", "", &mut a.hi, [1e-4, 500.0], 3);
                drag(ui, "Gain given up (dB)", "For less noise: the source is taken from where the transistor makes the least at that gain. 0 matches both sides", &mut a.give, [0.0, 20.0], 1);
                drag(ui, "Input reflection (dB down)", "", &mut a.back[0], [0.0, 40.0], 0);
                drag(ui, "Output reflection (dB down)", "", &mut a.back[1], [0.0, 40.0], 0);
            });
            for (n, v, start) in [
                ("Gain at least", &mut self.gain, 12.0),
                ("Noise figure at most", &mut self.noise, 1.5),
            ] {
                ui.horizontal(|ui| {
                    let mut on = v.is_some();
                    if ui
                        .checkbox(&mut on, n)
                        .on_hover_text("If not set: what the transistor can do")
                        .changed()
                    {
                        *v = on.then_some(start);
                        self.old = true;
                    }
                    if let Some(v) = v {
                        self.old |= ui
                            .add(
                                egui::DragValue::new(v)
                                    .speed(0.05)
                                    .range(0.1..=60.0)
                                    .fixed_decimals(1)
                                    .suffix(" dB"),
                            )
                            .changed();
                    }
                });
            }
        });
        let a = &mut a.parts;
        card(ui, "Networks", |ui| {
            for (_, s, n) in Style::ALL {
                self.old |= ui.radio_value(&mut a.style, s, n).changed();
            }
            egui::Grid::new("amp-net").num_columns(2).show(ui, |ui| {
                ui.label("Parts on each side, at most");
                let e = egui::DragValue::new(&mut a.most).range(1..=5).speed(0.03);
                self.old |= ui.add(e).changed();
                ui.end_row();
                let mut one = |ui: &mut egui::Ui, n: &str, v: &mut f64, d: usize| {
                    ui.label(n);
                    let by = 0.005 * v.abs().max(0.1);
                    let e = egui::DragValue::new(v)
                        .range(0.001..=1e4)
                        .speed(by)
                        .max_decimals(d);
                    self.old |= ui.add(e).changed();
                    ui.end_row();
                };
                if a.style != Style::Lines {
                    one(ui, "Quality of inductors", &mut a.ql, 0);
                    one(ui, "Quality of capacitors", &mut a.qc, 0);
                }
                if a.style != Style::Lumped {
                    one(ui, "Permittivity", &mut a.sub.er, 2);
                    one(ui, "Laminate (mm)", &mut a.sub.h, 3);
                }
            });
        });
        ui.add_space(6.0);
        if self.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Trying the networks");
            });
        } else if ui
            .add_sized([300.0, 32.0], egui::Button::new("Design"))
            .clicked()
        {
            self.go = true;
            ui.ctx().request_repaint();
        }
        if self.old && !self.list.is_empty() {
            ui.label(egui::RichText::new("Changed since the amplifiers shown.").weak());
        }
        if let Some(n) = &self.note {
            ui.colored_label(ui.visuals().warn_fg_color, n);
        }
    }

    fn answer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(d) = self.device.clone() else {
            ui.add_space(120.0);
            ui.vertical_centered(|ui| {
                let t = egui::RichText::new("Open a transistor's Touchstone file.");
                ui.label(t.weak().size(16.0));
            });
            return;
        };
        let (a, b) = (d.f[0], d.f[d.f.len() - 1]);
        ui.horizontal(|ui| {
            ui.label("Charts at");
            ui.spacing_mut().slider_width = 260.0;
            ui.add(
                egui::Slider::new(&mut self.at, a..=b)
                    .fixed_decimals(3)
                    .suffix(" GHz"),
            );
        });
        let s = d.at(self.at);
        let n = d.noise_at(self.at);
        let (mu, most) = (amp::mu(&s), amp::most(&s));
        let mut t = format!("K {:.2}, mu {mu:.2}: ", amp::k(&s));
        t += &if mu > 1.0 {
            format!("stable here with any source and load; {most:.1} dB of gain at most")
        } else {
            format!(
                "only stable with some sources and loads; {most:.1} dB of gain once made stable"
            )
        };
        if let Some(n) = n {
            t += &format!(
                ", {:.2} dB of noise at least, from {}",
                10.0 * n.least.log10(),
                amp::polar(n.best)
            );
        }
        ui.label(t);
        let m = self.list.get(self.pick).filter(|_| !self.old).cloned();
        ui.horizontal_top(|ui| {
            let half = (ui.available_width() / 2.0 - 12.0).max(280.0);
            for load in [false, true] {
                ui.vertical(|ui| {
                    ui.set_width(half);
                    let t = if load { "Load" } else { "Source" };
                    card(ui, t, |ui| plane(ui, &d, self.at, load, m.as_ref()));
                });
            }
        });
        let Some(m) = self.list.get(self.pick).cloned() else {
            return;
        };
        let mut pick = None;
        ui.horizontal_top(|ui| {
            let half = (ui.available_width() / 2.0 - 12.0).max(280.0);
            ui.vertical(|ui| {
                ui.set_width(half);
                card(ui, "Amplifiers, worst in the band", |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("amp-list")
                        .max_height(210.0)
                        .show(ui, |ui| {
                            egui::Grid::new("amp-list-grid").num_columns(5).striped(true).show(ui, |ui| {
                                for h in ["", "Gain", "Input", "Output", "Noise"] {
                                    ui.label(egui::RichText::new(h).weak());
                                }
                                ui.end_row();
                                for (i, m) in self.list.iter().enumerate() {
                                    let ([g, x, y], n) = m.worst();
                                    let name = format!("{}  |  {}", m.input.name(), m.output.name());
                                    let t = format!("{} + {} parts", m.input.parts.len(), m.output.parts.len());
                                    if ui.selectable_label(i == self.pick, format!("{}: {t}", i + 1)).on_hover_text(name).clicked() {
                                        pick = Some(i);
                                    }
                                    for v in [Some(g), Some(x), Some(y), n] {
                                        ui.label(v.map_or("–".into(), |v| format!("{v:.1}")));
                                    }
                                    ui.end_row();
                                }
                            });
                        });
                });
                card(ui, "From the source to the load", |ui| {
                    let Some([i, o]) = &self.sizes else {
                        ui.label(egui::RichText::new("Finding the sizes…").weak());
                        return;
                    };
                    egui::Grid::new("amp-sizes").num_columns(2).show(ui, |ui| {
                        for (t, l) in [("Input", i), ("Output", o)] {
                            ui.label(egui::RichText::new(t).strong());
                            ui.end_row();
                            for (k, v) in l {
                                ui.label(k);
                                ui.label(egui::RichText::new(v).monospace());
                                ui.end_row();
                            }
                        }
                    });
                    ui.label(egui::RichText::new("Bias is not in it: a coil to ground needs a large capacitor under it, a line from port to port one in it.").weak());
                });
            });
            ui.vertical(|ui| {
                card(ui, "Response", |ui| plot(ui, &m));
                use crate::dividerwin::{file, put};
                if ui.button("Touchstone…").on_hover_text("The whole amplifier").clicked() {
                    if let Some(p) = file("Touchstone", "s2p", "amplifier.s2p") {
                        self.note = Some(put(&p, &m.touchstone()));
                    }
                }
            if ui
                .button("Keysight ADS…")
                .on_hover_text("A .bat: a double click on a PC with ADS simulates this, says how it compares with Trace, and draws the schematic")
                .clicked()
            {
                if let Some(p) = file("ADS starter", "bat", "amplifier.bat") {
                    let (q, c) = (m.clone(), ctx.clone());
                    let (tx, rx) = std::sync::mpsc::channel();
                    std::thread::spawn(move || {
                        let name = p.file_stem().unwrap_or_default().to_string_lossy();
                        let _ = tx.send(put(&p, &trace_core::ads::amplifier(&q, &name)));
                        c.request_repaint();
                    });
                    self.writing = Some(rx);
                }
            }
            });
        });
        if let Some(k) = pick {
            self.choose(k, ctx);
        }
    }
}

const GAIN: Color32 = COLORS[0];
const NOISE: Color32 = COLORS[1];
const BAD: Color32 = Color32::from_rgb(214, 60, 60);

/// The sources, or the loads: where it howls, how much gain and noise each
/// gives, and what the amplifier picked shows it over the band.
fn plane(ui: &mut egui::Ui, d: &Device, f: f64, load: bool, m: Option<&Made>) {
    let (p, c, r) = smith_paper(ui);
    let p = p.with_clip_rect(egui::Rect::from_center_size(
        c,
        egui::vec2(2.16 * r, 2.16 * r),
    ));
    let s = d.at(f);
    let to = |g: [f64; 2]| Pos2::new(c.x + g[0] as f32 * r, c.y - g[1] as f32 * r);
    let small = egui::FontId::proportional(10.0);
    // (Gain's names at the left of its circles, noise's at the foot.)
    let round = |q: &Circle, col: Color32, from: f64, t: String| {
        p.circle_stroke(
            to([q.c.re, q.c.im]),
            q.r as f32 * r,
            Stroke::new(1.2_f32, col),
        );
        // Its label where it is in the chart.
        let at = (0..24)
            .map(|i| q.at(15.0 * f64::from(i) + from))
            .find(|g| g.norm_sqr() < 0.8);
        if let Some(g) = at {
            p.text(
                to([g.re, g.im]),
                egui::Align2::CENTER_BOTTOM,
                t,
                small.clone(),
                col,
            );
        }
    };
    let (q, inside) = if load {
        amp::load_circle(&s)
    } else {
        amp::source_circle(&s)
    };
    // Dots over what makes it howl.
    for i in 0..45 {
        for k in 0..45 {
            let g = [f64::from(i) / 22.0 - 1.0, f64::from(k) / 22.0 - 1.0];
            let held = (g[0] - q.c.re).hypot(g[1] - q.c.im) < q.r;
            if g[0].hypot(g[1]) < 1.0 && held != inside {
                p.circle_filled(to(g), 1.3, BAD.gamma_multiply(0.7));
            }
        }
    }
    p.circle_stroke(
        to([q.c.re, q.c.im]),
        q.r as f32 * r,
        Stroke::new(1.5_f32, BAD),
    );
    let most = amp::most(&s);
    for less in [1.0, 2.0, 3.0] {
        let g = most - less;
        let q = if load {
            amp::load_gain_circle(&s, g)
        } else {
            amp::gain_circle(&s, g)
        };
        if let Some(q) = q {
            round(&q, GAIN, 165.0, format!("{g:.1} dB"));
        }
    }
    if let (false, Some(n)) = (load, d.noise_at(f)) {
        let least = 10.0 * n.least.log10();
        for more in [0.25, 0.5, 1.0] {
            if let Some(q) = n.circle(least + more) {
                round(&q, NOISE, 270.0, format!("{:.2} dB", least + more));
            }
        }
        p.circle_filled(to([n.best.re, n.best.im]), 3.5, NOISE);
    }
    if let Some(b) = amp::matched(&s) {
        let g = b[usize::from(load)];
        p.circle_filled(to([g.re, g.im]), 3.5, GAIN);
    }
    if let Some(m) = m {
        let (lo, hi) = (m.ask.lo, m.ask.hi);
        let strong = ui.visuals().strong_text_color();
        let pts: Vec<Pos2> = (0..=40)
            .map(|i| {
                // What the network shows the device.
                let f = lo + (hi - lo) * f64::from(i) / 40.0;
                let g = if load {
                    m.output.s(f, d.z0)[0]
                } else {
                    m.input.s(f, d.z0)[2]
                };
                to([g.re, g.im])
            })
            .collect();
        p.add(egui::Shape::line(pts, Stroke::new(3.0_f32, strong)));
    }
    let what = if load {
        "Gain blue. Red dots: loads that can make it oscillate. Heavy: what the output network shows it over the band."
    } else {
        "Gain blue, noise orange, their best points filled. Red dots: sources that can make it oscillate. Heavy: what the input network shows it over the band."
    };
    ui.label(egui::RichText::new(what).weak());
}

fn plot(ui: &mut egui::Ui, m: &Made) {
    let s = m.swept();
    let (Some(a), Some(b)) = (s.first(), s.last()) else {
        return;
    };
    let (fa, fb) = (a.f, b.f.max(a.f + 1e-9));
    let top = (s.iter().map(|a| a.told()[0]).fold(0.0, f64::max) / 5.0).ceil() * 5.0;
    let low = -30.0;
    let w = ui.available_width().clamp(260.0, 700.0);
    let (rect, at) = ui.allocate_exact_size(egui::vec2(w, 260.0), egui::Sense::hover());
    let r = egui::Rect::from_min_max(
        rect.min + egui::vec2(30.0, 8.0),
        rect.max - egui::vec2(10.0, 34.0),
    );
    let p = ui.painter_at(rect);
    let x = |q: f64| r.left() + r.width() * ((q - fa) / (fb - fa)) as f32;
    let y = |d: f64| r.top() + r.height() * ((top - d.clamp(low, top)) / (top - low)) as f32;
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let weak = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(11.0);
    let band = egui::Rect::from_min_max(
        egui::pos2(x(m.ask.lo), r.top()),
        egui::pos2(x(m.ask.hi).max(x(m.ask.lo) + 1.0), r.bottom()),
    );
    p.rect_filled(band, 0.0, COLORS[0].gamma_multiply(0.1));
    let mut d = low;
    while d <= top {
        p.line_segment(
            [egui::pos2(r.left(), y(d)), egui::pos2(r.right(), y(d))],
            grid,
        );
        let c = egui::pos2(r.left() - 4.0, y(d));
        let al = egui::Align2::RIGHT_CENTER;
        p.text(c, al, format!("{d}"), font.clone(), weak);
        d += 5.0;
    }
    for (q, al) in [
        (fa, egui::Align2::LEFT_TOP),
        (0.5 * (fa + fb), egui::Align2::CENTER_TOP),
        (fb, egui::Align2::RIGHT_TOP),
    ] {
        let c = egui::pos2(x(q), r.bottom() + 2.0);
        p.text(c, al, format!("{q:.3} GHz"), font.clone(), weak);
    }
    let mut key = egui::pos2(r.left(), rect.bottom() - 1.0);
    type Curve = (&'static str, Color32, fn(&amp::At) -> Option<f64>);
    let of: [Curve; 4] = [
        ("Gain, dB", COLORS[0], |a| Some(a.told()[0])),
        ("Input", COLORS[2], |a| Some(a.told()[1])),
        ("Output", COLORS[3], |a| Some(a.told()[2])),
        ("Noise", COLORS[1], |a| a.noise),
    ];
    for (n, c, g) in of {
        let pts: Vec<Pos2> = (s.iter())
            .filter_map(|a| Some(egui::pos2(x(a.f), y(g(a)?))))
            .collect();
        if pts.is_empty() {
            continue;
        }
        p.add(egui::Shape::line(pts, Stroke::new(1.9_f32, c)));
        let big = egui::FontId::proportional(12.0);
        key.x = p.text(key, egui::Align2::LEFT_BOTTOM, n, big, c).right() + 12.0;
    }
    if let Some(q) = at.hover_pos().filter(|q| r.contains(*q)) {
        let g = fa + (fb - fa) * f64::from((q.x - r.left()) / r.width());
        let a = m.at(g);
        let [v, i, o] = a.told();
        p.line_segment(
            [egui::pos2(q.x, r.top()), egui::pos2(q.x, r.bottom())],
            Stroke::new(1.0_f32, weak),
        );
        let n = (a.noise).map_or(String::new(), |n| format!("\nNoise figure {n:.2} dB"));
        at.on_hover_text(format!(
            "{g:.3} GHz\nGain {v:.2} dB\nInput {i:.1} dB\nOutput {o:.1} dB{n}"
        ));
    }
    let ([g, i, o], n) = m.worst();
    let n = n.map_or(String::new(), |n| {
        format!(", noise figure {n:.2} dB at most")
    });
    ui.label(format!(
        "In the band: gain {g:.1} dB at least{n}; {i:.1} dB comes back at the input at most, {o:.1} dB at the output."
    ));
}
