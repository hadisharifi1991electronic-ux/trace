//! The load pull window (`trace_core::loadpull`): a transistor's model, its
//! power and efficiency into every load, the amplifier made from that, and
//! what it does when driven harder and harder.

use crate::antwin::card;
use crate::matchwin::{smith_paper, COLORS};
use eframe::egui::{self, Color32, Pos2, Stroke};
use std::sync::mpsc;
use trace_core::loadpull::{self, Bench, Bias, Device, Field, Goal, Made, Point, Pulled};
use trace_core::matching::{self, Style};

/// An amplifier with what the list and the plots show of it.
struct Shown {
    made: Made,
    /// Least power and efficiency, most that comes back.
    worst: [f64; 3],
    /// Where it oscillates by itself, GHz.
    wild: Option<f64>,
}

struct Found {
    pulled: Pulled,
    /// Power and efficiency over the loads.
    fields: [Field; 2],
    list: Vec<Shown>,
}

type Sizes = Vec<(String, String)>;
type Detail = ([Sizes; 2], Vec<Point>);

pub struct PullWindow {
    pub open: bool,
    path: Option<std::path::PathBuf>,
    /// Which transistor of the file, if it has several.
    part: String,
    device: Option<Device>,
    bias: Bias,
    steady: f64,
    drive: f64,
    goal: Goal,
    ask: matching::Ask,
    found: Option<Found>,
    pick: usize,
    old: bool,
    detail: Option<Detail>,
    detailing: Option<mpsc::Receiver<Detail>>,
    job: Option<mpsc::Receiver<Result<Found, String>>>,
    note: Option<String>,
    writing: Option<mpsc::Receiver<String>>,
    go: bool,
}

impl Default for PullWindow {
    fn default() -> Self {
        PullWindow {
            open: false,
            path: None,
            part: String::new(),
            device: None,
            bias: Bias { vcc: 3.0, ic: 0.03 },
            steady: 10.0,
            drive: 0.0,
            goal: Goal::Both,
            ask: matching::Ask {
                lo: 2.4,
                hi: 2.5,
                most: 3,
                ..Default::default()
            },
            found: None,
            pick: 0,
            old: false,
            detail: None,
            detailing: None,
            job: None,
            note: None,
            writing: None,
            go: false,
        }
    }
}

fn find(
    b: Bias,
    d: Device,
    steady: f64,
    drive: f64,
    goal: Goal,
    a: &matching::Ask,
) -> Result<Found, String> {
    let bench = Bench::new(d, b, a.mid(), steady)?;
    let pulled = bench.load_pull(drive, goal, 7)?;
    let list = loadpull::design(&pulled, a)?
        .into_iter()
        .filter_map(|made| {
            Some(Shown {
                worst: made.worst().ok()?,
                wild: made.oscillates().ok()?,
                made,
            })
        })
        .collect();
    let fields = [
        Field::new(&pulled.tried, |p| p.out),
        Field::new(&pulled.tried, |p| p.pae),
    ];
    Ok(Found {
        pulled,
        fields,
        list,
    })
}

impl PullWindow {
    /// `LO/HI/OHM/DRIVE/PATH`: done at once. (For screenshots.)
    pub fn open_spec(&mut self, spec: &str) {
        self.open = true;
        let v: Vec<&str> = spec.splitn(5, '/').collect();
        if let [lo, hi, ohm, drive, path] = v[..] {
            self.ask.lo = lo.parse().unwrap_or(self.ask.lo);
            self.ask.hi = hi.parse().unwrap_or(self.ask.hi);
            self.steady = ohm.parse().unwrap_or(self.steady);
            self.drive = drive.parse().unwrap_or(self.drive);
            self.path = Some(path.into());
            self.take();
            self.go = true;
        }
    }

    fn take(&mut self) {
        let Some(p) = &self.path else {
            return;
        };
        let part = self.part.trim();
        match Device::read(p, (!part.is_empty()).then_some(part)) {
            Ok(d) => {
                (self.device, self.note, self.found) = (Some(d), None, None);
            }
            Err(e) => (self.device, self.note) = (None, Some(e)),
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let Some(d) = self.device.clone() else {
            return;
        };
        let (b, r, p, g) = (self.bias, self.steady, self.drive, self.goal);
        let (a, c) = (self.ask.clone(), ctx.clone());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(find(b, d, r, p, g, &a));
            c.request_repaint();
        });
        (self.job, self.note, self.old) = (Some(rx), None, false);
    }

    fn choose(&mut self, k: usize, ctx: &egui::Context) {
        self.pick = k;
        (self.detail, self.detailing) = (None, None);
        let Some(m) = self.found.as_ref().and_then(|f| f.list.get(k)) else {
            return;
        };
        // (Both take about a second.)
        let (m, c) = (m.made.clone(), ctx.clone());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let swept = m.sweep(m.input.ask.mid(), &m.drives()).unwrap_or_default();
            let _ = tx.send(([m.input.sizes(), m.output.sizes()], swept));
            c.request_repaint();
        });
        self.detailing = Some(rx);
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        if let Some(t) = self.writing.as_ref().and_then(|w| w.try_recv().ok()) {
            (self.note, self.writing) = (Some(t), None);
        }
        if std::mem::take(&mut self.go) {
            self.start(ctx);
        }
        if let Some(r) = self.job.as_ref().and_then(|j| match j.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err("The work stopped unexpectedly.".into())),
        }) {
            self.job = None;
            match r {
                Ok(f) => {
                    self.found = Some(f);
                    self.choose(0, ctx);
                }
                Err(e) => self.note = Some(e),
            }
        }
        if let Some(s) = self.detailing.as_ref().and_then(|j| j.try_recv().ok()) {
            (self.detail, self.detailing) = (Some(s), None);
        }
        let mut open = self.open;
        egui::Window::new("Load pull")
            .open(&mut open)
            .default_size([1180.0, 860.0])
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
                .button("Model…")
                .on_hover_text("A bipolar transistor's Gummel-Poon model with its package: an ADS netlist (.net) or a SPICE file")
                .clicked()
            {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("Models", &["net", "lib", "mod", "cir", "sp", "spi", "inc", "txt"])
                    .pick_file()
                {
                    self.path = Some(p);
                    self.part.clear();
                    self.take();
                }
            }
            if self.path.is_some() {
                ui.horizontal(|ui| {
                    ui.label("Which one")
                        .on_hover_text("Its name, if the file has several");
                    let e = egui::TextEdit::singleline(&mut self.part).desired_width(120.0);
                    if ui.add(e).lost_focus() {
                        self.take();
                    }
                });
            }
            if let Some(d) = &self.device {
                let t = format!("{}, {} parts of its package", d.name, d.parts.len());
                ui.label(t);
            }
        });
        if self.device.is_none() {
            if let Some(n) = &self.note {
                ui.colored_label(ui.visuals().warn_fg_color, n);
            }
            return;
        }
        let old = &mut self.old;
        let mut drag = |ui: &mut egui::Ui, n: &str, h: &str, v: &mut f64, r: [f64; 2], d: usize| {
            ui.label(n).on_hover_text(h);
            let by = 0.002 * v.abs().max(2.0);
            let e = egui::DragValue::new(v)
                .range(r[0]..=r[1])
                .speed(by)
                .max_decimals(d);
            *old |= ui.add(e).changed();
            ui.end_row();
        };
        let (b, a) = (&mut self.bias, &mut self.ask);
        card(ui, "How it is used", |ui| {
            egui::Grid::new("pull-ask").num_columns(2).show(ui, |ui| {
                drag(
                    ui,
                    "Supply (V)",
                    "At the collector, through a coil",
                    &mut b.vcc,
                    [0.2, 100.0],
                    2,
                );
                let mut ma = b.ic * 1e3;
                drag(
                    ui,
                    "Current without a signal (mA)",
                    "",
                    &mut ma,
                    [0.01, 1e4],
                    2,
                );
                b.ic = ma * 1e-3;
                drag(
                    ui,
                    "Resistor at the base (Ω)",
                    "In series: less gain, and less that can make it oscillate",
                    &mut self.steady,
                    [0.0, 1e3],
                    1,
                );
                drag(
                    ui,
                    "Drive (dBm)",
                    "What the source can give",
                    &mut self.drive,
                    [-60.0, 60.0],
                    1,
                );
                drag(ui, "From (GHz)", "", &mut a.lo, [1e-3, 200.0], 3);
                drag(ui, "To (GHz)", "", &mut a.hi, [1e-3, 200.0], 3);
            });
        });
        card(ui, "The load is for", |ui| {
            for (_, g, n) in Goal::ALL {
                *old |= ui.radio_value(&mut self.goal, g, n).changed();
            }
        });
        card(ui, "Networks", |ui| {
            for (_, s, n) in Style::ALL {
                *old |= ui.radio_value(&mut a.style, s, n).changed();
            }
            egui::Grid::new("pull-net").num_columns(2).show(ui, |ui| {
                ui.label("Parts on each side, at most");
                let e = egui::DragValue::new(&mut a.most).range(1..=4).speed(0.03);
                *old |= ui.add(e).changed();
                ui.end_row();
                let mut one = |ui: &mut egui::Ui, n: &str, v: &mut f64, d: usize| {
                    ui.label(n);
                    let by = 0.005 * v.abs().max(0.1);
                    let e = egui::DragValue::new(v)
                        .range(0.001..=1e4)
                        .speed(by)
                        .max_decimals(d);
                    *old |= ui.add(e).changed();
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
                ui.label("Trying the loads and networks");
            });
        } else if ui
            .add_sized([300.0, 32.0], egui::Button::new("Pull and design"))
            .clicked()
        {
            self.go = true;
            ui.ctx().request_repaint();
        }
        if self.old && self.found.is_some() {
            ui.label(egui::RichText::new("Changed since what is shown.").weak());
        }
        if let Some(n) = &self.note {
            ui.colored_label(ui.visuals().warn_fg_color, n);
        }
    }

    fn answer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(f) = &self.found else {
            ui.add_space(120.0);
            ui.vertical_centered(|ui| {
                let t = if self.device.is_none() {
                    "Open a transistor's model."
                } else {
                    "Pull and design: the loads, then the amplifier."
                };
                ui.label(egui::RichText::new(t).weak().size(16.0));
            });
            return;
        };
        let half = (ui.available_width() / 2.0 - 12.0).max(280.0);
        let shown = f.list.get(self.pick);
        ui.horizontal_top(|ui| {
            for (k, t) in ["Power out, dBm", "Efficiency (PAE), %"].iter().enumerate() {
                ui.vertical(|ui| {
                    ui.set_width(half);
                    card(ui, t, |ui| plane(ui, f, k, shown.map(|s| &s.made)));
                });
            }
        });
        let Some(m) = shown else {
            return;
        };
        let mut pick = None;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(half);
                card(ui, "Amplifiers, worst in the band", |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("pull-list")
                        .max_height(210.0)
                        .show(ui, |ui| {
                            egui::Grid::new("pull-list-grid").num_columns(5).striped(true).show(ui, |ui| {
                                for h in ["", "dBm", "PAE", "Input", ""] {
                                    ui.label(egui::RichText::new(h).weak());
                                }
                                ui.end_row();
                                for (i, s) in f.list.iter().enumerate() {
                                    let (a, b) = (&s.made.input, &s.made.output);
                                    let t = format!("{}: {} + {} parts", i + 1, a.parts.len(), b.parts.len());
                                    let name = format!("{}  |  {}", a.name(), b.name());
                                    if ui.selectable_label(i == self.pick, t).on_hover_text(name).clicked() {
                                        pick = Some(i);
                                    }
                                    for v in s.worst {
                                        ui.label(format!("{v:.1}"));
                                    }
                                    match s.wild {
                                        Some(f) => ui.colored_label(BAD, "⚠ oscillates").on_hover_text(format!("By itself, near {f:.3} GHz")),
                                        None => ui.label("✔ stable").on_hover_text("Between 50 ohm, from 1 kHz to 100 GHz"),
                                    };
                                    ui.end_row();
                                }
                            });
                        });
                });
                card(ui, "From the source to the load", |ui| {
                    let Some(([i, o], _)) = &self.detail else {
                        ui.label(egui::RichText::new("Finding the sizes…").weak());
                        return;
                    };
                    egui::Grid::new("pull-sizes").num_columns(2).show(ui, |ui| {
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
                    let t = format!("Between them: 1 µF, {} Ω at the base, and a 1 µH coil from each supply. The base's supply is {:.3} V.", f.pulled.bench.steady, f.pulled.bench.vbb);
                    ui.label(egui::RichText::new(t).weak());
                });
            });
            ui.vertical(|ui| {
                card(ui, "Driven harder and harder", |ui| {
                    let Some((_, s)) = &self.detail else {
                        ui.spinner();
                        return;
                    };
                    driven(ui, s);
                });
                use crate::dividerwin::{file, put};
                if ui
                    .button("Keysight ADS…")
                    .on_hover_text("A .bat: a double click on a PC with ADS does the same load pull and drives the same amplifier there, and says how both compare")
                    .clicked()
                {
                    if let Some(p) = file("ADS starter", "bat", "loadpull.bat") {
                        let (q, c) = (m.made.clone(), ctx.clone());
                        let (tx, rx) = mpsc::channel();
                        std::thread::spawn(move || {
                            let name = p.file_stem().unwrap_or_default().to_string_lossy();
                            let t = match q.ads(&name) {
                                Ok(t) => put(&p, &t),
                                Err(e) => e,
                            };
                            let _ = tx.send(t);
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

const BAD: Color32 = Color32::from_rgb(214, 60, 60);

/// Loads with lines of equal power (0) or efficiency (1), the best ones, and
/// what the output network shows the transistor over the band.
fn plane(ui: &mut egui::Ui, f: &Found, k: usize, m: Option<&Made>) {
    let (p, c, r) = smith_paper(ui);
    let to = |g: loadpull::c64| Pos2::new(c.x + g.re as f32 * r, c.y - g.im as f32 * r);
    let of = |q: &Point| if k == 0 { q.out } else { q.pae };
    let best = f.pulled.best[k];
    let (top, step) = (of(&best.1), if k == 0 { 1.0 } else { 5.0 });
    let back = ui.visuals().window_fill;
    let ink = ui.visuals().text_color();
    let first = ((top - 0.02 * step) / step).floor() * step;
    for i in 0..7 {
        let level = first - step * f64::from(i);
        if k == 1 && level <= 0.0 {
            break;
        }
        let l = f.fields[k].at(level);
        let s = Stroke::new(1.5_f32, COLORS[0].gamma_multiply(1.0 - 0.09 * i as f32));
        for [a, b] in &l {
            p.line_segment([to(*a), to(*b)], s);
        }
        // Its number at its lowest point.
        let foot = l.iter().map(|q| q[0]);
        if let Some(at) = foot.min_by(|a, b| a.im.total_cmp(&b.im)) {
            let g = p.layout_no_wrap(format!("{level}"), egui::FontId::proportional(10.0), ink);
            let q = egui::Rect::from_center_size(to(at), g.size());
            p.rect_filled(q, 0.0, back);
            p.galley(q.min, g, ink);
        }
    }
    let mark = |g: loadpull::c64, col: Color32| {
        p.circle(to(g), 4.5, col, Stroke::new(1.5_f32, back));
    };
    mark(best.0, COLORS[2]);
    mark(f.pulled.best[2].0, COLORS[1]);
    if let Some(m) = m {
        let (lo, hi) = (m.input.ask.lo, m.input.ask.hi);
        let pts = (0..=30)
            .map(|i| {
                let at = lo + (hi - lo) * f64::from(i) / 30.0;
                let [_, l] = m.sides(at);
                to(l.seen())
            })
            .collect();
        let strong = ui.visuals().strong_text_color();
        p.add(egui::Shape::line(pts, Stroke::new(3.0_f32, strong)));
    }
    let ohm = |g| {
        let z = loadpull::ohm(g);
        format!("{:.0}{:+.0}j Ω", z.re, z.im)
    };
    let unit = if k == 0 { "dBm" } else { "%" };
    let t = format!("Best {top:.1} {unit} into {}", ohm(best.0));
    ui.colored_label(COLORS[2], t);
    let q = f.pulled.best[2];
    let t = format!("Chosen {}: {:.1} {unit}", ohm(q.0), of(&q.1));
    ui.colored_label(COLORS[1], t);
    ui.label(egui::RichText::new("Heavy: what the output network shows it over the band.").weak());
}

fn driven(ui: &mut egui::Ui, s: &[Point]) {
    let x: Vec<f64> = s.iter().map(|p| p.drive).collect();
    let of = |f: fn(&Point) -> f64| s.iter().map(f).collect::<Vec<f64>>();
    curves(
        ui,
        "dBm in",
        &x,
        &[
            ("Power out, dBm", COLORS[0], of(|p| p.out)),
            ("Gain, dB", COLORS[1], of(|p| p.gain)),
        ],
    );
    curves(
        ui,
        "dBm in",
        &x,
        &[("Efficiency (PAE), %", COLORS[2], of(|p| p.pae))],
    );
    if let Some([d, o]) = loadpull::compression(s) {
        ui.label(format!(
            "Its gain is 1 dB less at {d:.1} dBm in, {o:.1} dBm out."
        ));
    }
    if let Some(p) = s.iter().max_by(|a, b| a.ic.total_cmp(&b.ic)) {
        ui.label(format!(
            "The collector takes up to {:.0} mA: see what the transistor allows.",
            p.ic * 1e3
        ));
    }
}

/// Curves in one unit over what `x` is, in `unit`.
pub(crate) fn curves(ui: &mut egui::Ui, unit: &str, x: &[f64], all: &[(&str, Color32, Vec<f64>)]) {
    let (Some(&a), Some(&b)) = (x.first(), x.last()) else {
        return;
    };
    let v = || all.iter().flat_map(|c| &c.2);
    let low = (v().copied().fold(0.0, f64::min) / 5.0).floor() * 5.0;
    let top = v().copied().fold(f64::MIN, f64::max);
    // (All below nought, decibels lost or sent back: nought is the top.)
    let top = if top <= 0.0 {
        0.0
    } else {
        (top.max(5.0) / 5.0).ceil() * 5.0
    };
    // (As many places as tell the ends apart.)
    let places = (1.0 - (b - a).max(1e-9).log10()).ceil().clamp(0.0, 4.0) as usize;
    let w = ui.available_width().clamp(260.0, 700.0);
    let (rect, at) = ui.allocate_exact_size(egui::vec2(w, 165.0), egui::Sense::hover());
    let r = egui::Rect::from_min_max(
        rect.min + egui::vec2(30.0, 8.0),
        rect.max - egui::vec2(10.0, 34.0),
    );
    let p = ui.painter_at(rect);
    let px = |q: f64| r.left() + r.width() * ((q - a) / (b - a).max(1e-9)) as f32;
    let py = |d: f64| r.top() + r.height() * ((top - d) / (top - low)) as f32;
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let weak = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(11.0);
    let step = if top - low > 30.0 { 10.0 } else { 5.0 };
    let mut d = low;
    while d <= top + 1e-9 {
        p.line_segment(
            [egui::pos2(r.left(), py(d)), egui::pos2(r.right(), py(d))],
            grid,
        );
        let c = egui::pos2(r.left() - 4.0, py(d));
        p.text(
            c,
            egui::Align2::RIGHT_CENTER,
            format!("{d}"),
            font.clone(),
            weak,
        );
        d += step;
    }
    for (q, al) in [
        (a, egui::Align2::LEFT_TOP),
        (0.5 * (a + b), egui::Align2::CENTER_TOP),
        (b, egui::Align2::RIGHT_TOP),
    ] {
        let c = egui::pos2(px(q), r.bottom() + 2.0);
        p.text(c, al, format!("{q:.places$} {unit}"), font.clone(), weak);
    }
    let mut key = egui::pos2(r.left(), rect.bottom() - 1.0);
    for (n, c, y) in all {
        let pts: Vec<Pos2> = (x.iter().zip(y))
            .map(|(x, y)| egui::pos2(px(*x), py(*y)))
            .collect();
        p.add(egui::Shape::line(pts, Stroke::new(1.9_f32, *c)));
        let big = egui::FontId::proportional(12.0);
        key.x = p.text(key, egui::Align2::LEFT_BOTTOM, n, big, *c).right() + 12.0;
    }
    if let Some(q) = at.hover_pos().filter(|q| r.contains(*q)) {
        let k = ((q.x - r.left()) / r.width() * (x.len() - 1) as f32).round() as usize;
        let k = k.min(x.len() - 1);
        p.line_segment(
            [
                egui::pos2(px(x[k]), r.top()),
                egui::pos2(px(x[k]), r.bottom()),
            ],
            Stroke::new(1.0_f32, weak),
        );
        let mut t = format!("{:.*} {unit}", places.max(1), x[k]);
        for (n, _, y) in all {
            t += &format!("\n{n}: {:.2}", y[k]);
        }
        at.on_hover_text(t);
    }
}
