//! The SPICE window: the open sheets as a SPICE deck, written to a file
//! or run in ngspice, and the chosen node voltages plotted (AC sweeps in
//! dB against a log frequency axis).

use super::Schematics;
use eframe::egui::{self, Color32, Pos2, Stroke};
use std::sync::mpsc::{channel, Receiver};
use trace_core::spice::{self, Analysis, Results};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Op,
    Tran,
    Ac,
}

pub struct SpiceState {
    pub open: bool,
    kind: Kind,
    step: String,
    stop: String,
    per_decade: String,
    start: String,
    end: String,
    skipped: Vec<(String, String)>,
    elements: usize,
    running: Option<Receiver<Result<Results, String>>>,
    results: Option<Results>,
    shown: Vec<bool>,
    note: Option<(String, bool)>,
}

impl Default for SpiceState {
    fn default() -> Self {
        SpiceState {
            open: false,
            kind: Kind::Ac,
            step: "1u".into(),
            stop: "1m".into(),
            per_decade: "20".into(),
            start: "10".into(),
            end: "100meg".into(),
            skipped: Vec::new(),
            elements: 0,
            running: None,
            results: None,
            shown: Vec::new(),
            note: None,
        }
    }
}

const COLORS: [Color32; 6] = [
    Color32::from_rgb(80, 160, 255),
    Color32::from_rgb(240, 140, 40),
    Color32::from_rgb(90, 200, 110),
    Color32::from_rgb(230, 80, 90),
    Color32::from_rgb(180, 120, 230),
    Color32::from_rgb(220, 200, 70),
];

impl SpiceState {
    fn analysis(&self) -> Result<Analysis, String> {
        let n =
            |s: &str, what: &str| spice::number(s).ok_or(format!("{what} {s:?} is not a number"));
        Ok(match self.kind {
            Kind::Op => Analysis::Op,
            Kind::Tran => Analysis::Tran {
                step: n(&self.step, "Step")?,
                stop: n(&self.stop, "Stop")?,
            },
            Kind::Ac => Analysis::Ac {
                per_decade: self
                    .per_decade
                    .trim()
                    .parse()
                    .map_err(|_| "Points a decade must be a whole number")?,
                start: n(&self.start, "Start")?,
                stop: n(&self.end, "Stop")?,
            },
        })
    }
}

impl Schematics {
    pub fn open_spice(&mut self) {
        self.spice.open = true;
    }

    fn spice_deck(&self, a: &Analysis, raw: Option<&std::path::Path>) -> spice::Deck {
        let sheets: Vec<&trace_core::Sheet> =
            self.slots.iter().filter_map(|s| s.sheet.as_ref()).collect();
        let names: Vec<&str> = self
            .slots
            .iter()
            .filter(|s| s.sheet.is_some())
            .map(|s| s.name.as_str())
            .collect();
        let title = self
            .project
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Trace".into());
        spice::deck(&title, &sheets, Some(&names), self.scope, a, raw)
    }

    pub(super) fn spice_window(&mut self, ctx: &egui::Context) {
        if !self.spice.open {
            return;
        }
        if let Some(rx) = &self.spice.running {
            match rx.try_recv() {
                Ok(r) => {
                    self.spice.running = None;
                    match r {
                        Ok(r) => {
                            // Node voltages shown first, a few of them.
                            self.spice.shown = (0..r.names.len())
                                .map(|i| i > 0 && i <= 3 && r.names[i].starts_with("v("))
                                .collect();
                            self.spice.note =
                                Some((format!("{}: {} vectors", r.plot, r.names.len()), false));
                            self.spice.results = Some(r);
                        }
                        Err(e) => self.spice.note = Some((e, true)),
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(200))
                }
                Err(_) => self.spice.running = None,
            }
        }
        let mut open = true;
        let (mut write, mut run) = (false, false);
        let st = &mut self.spice;
        egui::Window::new("SPICE Simulation")
            .open(&mut open)
            .default_size([760.0, 560.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut st.kind, Kind::Op, "Operating point");
                    ui.selectable_value(&mut st.kind, Kind::Tran, "Transient");
                    ui.selectable_value(&mut st.kind, Kind::Ac, "AC sweep");
                });
                ui.horizontal(|ui| match st.kind {
                    Kind::Op => {
                        ui.label("DC voltages and currents at rest.");
                    }
                    Kind::Tran => {
                        ui.label("Step");
                        ui.add(egui::TextEdit::singleline(&mut st.step).desired_width(70.0));
                        ui.label("Stop");
                        ui.add(egui::TextEdit::singleline(&mut st.stop).desired_width(70.0));
                        ui.label("s (1u, 10n, 1m)");
                    }
                    Kind::Ac => {
                        ui.label("Points a decade");
                        ui.add(egui::TextEdit::singleline(&mut st.per_decade).desired_width(40.0));
                        ui.label("from");
                        ui.add(egui::TextEdit::singleline(&mut st.start).desired_width(70.0));
                        ui.label("to");
                        ui.add(egui::TextEdit::singleline(&mut st.end).desired_width(70.0));
                        ui.label("Hz (10k, 2.4g)");
                    }
                });
                ui.label(
                    egui::RichText::new(
                        "Parts: R, C, L by value (4k7, 100nF); D with pins A and K; V and I sources with value DC 5, AC 1 or PULSE(...); any part whose description starts SPICE: gives its own line ({1} = pin 1's node, {D} = designator). GND nets are node 0.",
                    )
                    .small(),
                );
                ui.horizontal(|ui| {
                    if ui.button("Write deck…").clicked() {
                        write = true;
                    }
                    let can = st.running.is_none();
                    if ui
                        .add_enabled(can, egui::Button::new(if can { "Run in ngspice" } else { "Running…" }))
                        .on_hover_text("ngspice from the PATH, C:\\Spice64\\bin, or TRACE_NGSPICE")
                        .clicked()
                    {
                        run = true;
                    }
                    if let Some((t, err)) = &st.note {
                        let c = if *err { Color32::from_rgb(230, 90, 80) } else { ui.visuals().text_color() };
                        ui.colored_label(c, t);
                    }
                });
                if !st.skipped.is_empty() {
                    egui::CollapsingHeader::new(format!(
                        "{} elements written, {} parts left out",
                        st.elements,
                        st.skipped.len()
                    ))
                    .id_salt("spice_skipped")
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
                            for (p, why) in &st.skipped {
                                ui.label(format!("{p}: {why}"));
                            }
                        });
                    });
                }
                ui.separator();
                let Some(r) = &st.results else {
                    return;
                };
                if r.values.first().map_or(0, |v| v.len()) <= 1 {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        egui::Grid::new("spice_op").striped(true).show(ui, |ui| {
                            for (n, v) in r.names.iter().zip(&r.values).skip(1) {
                                ui.label(n);
                                ui.label(format!("{:.6e}", v.first().map_or(0.0, |c| c[0])));
                                ui.end_row();
                            }
                        });
                    });
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    let mut k = 0;
                    for (i, n) in r.names.iter().enumerate().skip(1) {
                        let c = if st.shown[i] {
                            k += 1;
                            COLORS[(k - 1) % COLORS.len()]
                        } else {
                            ui.visuals().text_color()
                        };
                        ui.checkbox(&mut st.shown[i], egui::RichText::new(n).color(c));
                    }
                });
                plot(ui, r, &st.shown);
            });
        if write || run {
            match self.spice.analysis() {
                Err(e) => self.spice.note = Some((e, true)),
                Ok(a) if write => {
                    let d = self.spice_deck(&a, None);
                    self.spice.skipped = d.skipped.clone();
                    self.spice.elements = d.elements;
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("SPICE deck", &["cir", "sp"])
                        .set_file_name("deck.cir")
                        .save_file()
                    {
                        self.spice.note = Some(match std::fs::write(&p, &d.text) {
                            Ok(()) => (format!("Wrote {}", p.display()), false),
                            Err(e) => (format!("{}: {e}", p.display()), true),
                        });
                    }
                }
                Ok(a) => match spice::find_ngspice() {
                    None => {
                        self.spice.note = Some((
                            "ngspice not found: install it from ngspice.sourceforge.io (C:\\Spice64) or set TRACE_NGSPICE".into(),
                            true,
                        ))
                    }
                    Some(exe) => {
                        let dir = std::env::temp_dir().join(format!("trace_spice_{}", std::process::id()));
                        let d = self.spice_deck(&a, Some(&dir.join("out.raw")));
                        self.spice.skipped = d.skipped.clone();
                        self.spice.elements = d.elements;
                        let (tx, rx) = channel();
                        let ctx = ctx.clone();
                        std::thread::spawn(move || {
                            let r = spice::run(&exe, &d.text, &dir).map(|x| x.0);
                            let _ = std::fs::remove_dir_all(&dir);
                            let _ = tx.send(r);
                            ctx.request_repaint();
                        });
                        self.spice.running = Some(rx);
                        self.spice.note = Some(("Running ngspice…".into(), false));
                    }
                },
            }
        }
        self.spice.open = open;
    }
}

/// The shown vectors against the first (time, or frequency on a log axis
/// with values in dB).
fn plot(ui: &mut egui::Ui, r: &Results, shown: &[bool]) {
    let size = egui::vec2(ui.available_width(), ui.available_height().max(200.0));
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let ac = r.complex;
    let xs: Vec<f64> = r.values[0]
        .iter()
        .map(|c| if ac { c[0].max(1e-30).log10() } else { c[0] })
        .collect();
    let y_of = |c: [f64; 2]| {
        if ac {
            20.0 * c[0].hypot(c[1]).max(1e-30).log10()
        } else {
            c[0]
        }
    };
    let pick: Vec<usize> = (1..r.names.len())
        .filter(|&i| shown.get(i) == Some(&true))
        .collect();
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for &i in &pick {
        for &c in &r.values[i] {
            let y = y_of(c);
            if y.is_finite() {
                lo = lo.min(y);
                hi = hi.max(y);
            }
        }
    }
    if pick.is_empty() || xs.len() < 2 || lo > hi {
        return;
    }
    if hi - lo < 1e-9 {
        lo -= 1.0;
        hi += 1.0;
    }
    let pad = 0.05 * (hi - lo);
    let (lo, hi) = (lo - pad, hi + pad);
    let (x0, x1) = (xs[0], *xs.last().unwrap_or(&1.0));
    let m = 44.0;
    let inner = egui::Rect::from_min_max(
        rect.min + egui::vec2(m, 8.0),
        rect.max - egui::vec2(8.0, 22.0),
    );
    let to = |x: f64, y: f64| {
        Pos2::new(
            inner.left() + ((x - x0) / (x1 - x0).max(1e-30)) as f32 * inner.width(),
            inner.bottom() - ((y - lo) / (hi - lo)) as f32 * inner.height(),
        )
    };
    let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let font = egui::FontId::proportional(11.0);
    let tc = ui.visuals().weak_text_color();
    for k in 0..=4 {
        let y = lo + (hi - lo) * k as f64 / 4.0;
        let a = to(x0, y);
        p.line_segment([a, Pos2::new(inner.right(), a.y)], grid);
        p.text(
            Pos2::new(rect.left() + 4.0, a.y),
            egui::Align2::LEFT_CENTER,
            format!("{y:.3}"),
            font.clone(),
            tc,
        );
    }
    for k in 0..=4 {
        let x = x0 + (x1 - x0) * k as f64 / 4.0;
        let a = to(x, lo);
        p.line_segment([Pos2::new(a.x, inner.top()), a], grid);
        let v = if ac { 10f64.powf(x) } else { x };
        p.text(
            Pos2::new(a.x, rect.bottom() - 4.0),
            egui::Align2::CENTER_BOTTOM,
            format!("{v:.3e}"),
            font.clone(),
            tc,
        );
    }
    let unit = if ac { "dB vs Hz" } else { &r.names[0] };
    p.text(inner.right_top(), egui::Align2::RIGHT_TOP, unit, font, tc);
    for (k, &i) in pick.iter().enumerate() {
        let pts: Vec<Pos2> = xs
            .iter()
            .zip(&r.values[i])
            .map(|(&x, &c)| to(x, y_of(c)))
            .collect();
        p.add(egui::Shape::line(
            pts,
            Stroke::new(1.6_f32, COLORS[k % COLORS.len()]),
        ));
    }
}
