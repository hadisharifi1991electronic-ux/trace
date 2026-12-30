//! The Pin delays window (`trace_core::pindelay`): how long a signal takes
//! inside a part, pin by pin; it counts when lengths are matched.

use eframe::egui;
use trace_core::edit::Edit;
use trace_core::{pindelay, Board};

#[derive(Default)]
pub struct PinDelayWindow {
    pub open: bool,
    part: Option<usize>,
    /// The table is of this part, as the board then was.
    of: Option<(usize, u64)>,
    rows: Vec<(String, Option<u32>, f64)>,
    /// From a solved connector: contacts and ps.
    offered: Vec<(String, f64)>,
    note: Option<String>,
    apply: Option<(String, Vec<Edit>)>,
}

impl PinDelayWindow {
    /// Delays of a solved connector, to put on the part that is one.
    pub fn offer(&mut self, list: Vec<(String, f64)>) {
        (self.open, self.part, self.note) = (true, None, None);
        self.offered = list;
    }

    pub fn take_apply(&mut self) -> Option<(String, Vec<Edit>)> {
        self.apply.take()
    }

    pub fn show(&mut self, ctx: &egui::Context, board: Option<&Board>, generation: u64) {
        if !self.open {
            return;
        }
        let mut open = true;
        egui::Window::new("Pin delays")
            .open(&mut open)
            .default_size([420.0, 560.0])
            .show(ctx, |ui| match board {
                Some(b) => self.table(ui, b, generation),
                None => {
                    ui.label("Open the board the part is on.");
                    for (n, ps) in &self.offered {
                        ui.label(format!("{n}: {ps:.1} ps"));
                    }
                }
            });
        self.open = open;
    }

    fn table(&mut self, ui: &mut egui::Ui, b: &Board, generation: u64) {
        // The part with the most of the contacts offered.
        if self.part.is_none_or(|p| p >= b.components.len()) {
            let fit = |i: &usize| pindelay::every_other(b, *i, &self.offered).len();
            self.part = (0..b.components.len())
                .filter(|_| !self.offered.is_empty())
                .max_by_key(fit)
                .filter(|i| fit(i) > 0);
        }
        ui.label(
            egui::RichText::new(
                "How long a signal takes inside the part to each pad. It counts in the net's \
                 length and delay, so length and pair tuning evens it out on the board.",
            )
            .weak(),
        );
        ui.horizontal(|ui| {
            ui.label("Part");
            let name = |i: usize| b.components[i].designator.clone();
            egui::ComboBox::from_id_salt("pindelay-part")
                .selected_text(self.part.map_or("choose".into(), name))
                .show_ui(ui, |ui| {
                    let mut all: Vec<usize> = (0..b.components.len()).collect();
                    all.sort_by_key(|i| {
                        let d = &b.components[*i].designator;
                        let n = d.trim_start_matches(|c: char| !c.is_ascii_digit());
                        (
                            d[..d.len() - n.len()].to_string(),
                            n.parse::<u32>().unwrap_or(0),
                        )
                    });
                    for i in all {
                        ui.selectable_value(&mut self.part, Some(i), name(i));
                    }
                });
        });
        let Some(part) = self.part else {
            return;
        };
        if self.of != Some((part, generation)) {
            self.rows = pindelay::of_part(b, part);
            self.of = Some((part, generation));
        }
        let mut put: Option<Vec<(String, f64)>> = None;
        ui.horizontal_wrapped(|ui| {
            if !self.offered.is_empty() {
                let all = pindelay::every_other(b, part, &self.offered);
                let t = format!("From the connector solved ({} pins)", all.len());
                if (ui.add_enabled(!all.is_empty(), egui::Button::new(t)))
                    .on_hover_text(
                        "Every other column of the connector is alike: a column solved stands \
                         for those too",
                    )
                    .clicked()
                {
                    put = Some(all);
                }
            }
            if (ui.button("From a file…"))
                .on_hover_text("Lines of a pin and its delay in ps (CSV or text)")
                .clicked()
            {
                let ask = rfd::FileDialog::new().add_filter("Pin and ps", &["csv", "txt"]);
                if let Some(p) = ask.pick_file() {
                    let r = std::fs::read_to_string(&p).map_err(|e| e.to_string());
                    match r.and_then(|t| pindelay::read(&t)) {
                        Ok(v) => put = Some(v),
                        Err(e) => self.note = Some(e),
                    }
                }
            }
            if ui.button("None").clicked() {
                put = Some(self.rows.iter().map(|r| (r.0.clone(), 0.0)).collect());
            }
        });
        if let Some(n) = &self.note {
            ui.label(n);
        }
        let rows = &mut self.rows;
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("pindelay-rows")
                .num_columns(4)
                .striped(true)
                .spacing([18.0, 4.0])
                .show(ui, |ui| {
                    for h in ["Pin", "Net", "Inside", "Net's length"] {
                        ui.label(egui::RichText::new(h).weak());
                    }
                    ui.end_row();
                    for (n, net, ps) in rows.iter_mut() {
                        ui.label(n.as_str());
                        let of = net.and_then(|n| b.nets.get(n as usize));
                        ui.label(of.map_or("", |n| n.name.as_str()));
                        let r = ui.add(
                            egui::DragValue::new(ps)
                                .range(0.0..=5000.0)
                                .speed(0.1)
                                .max_decimals(2)
                                .suffix(" ps"),
                        );
                        if (r.lost_focus() || r.drag_stopped()) && put.is_none() {
                            put = Some(vec![(n.clone(), *ps)]);
                        }
                        ui.label(of.map_or(String::new(), |n| {
                            format!("{:.2} mm", n.total_length().mm())
                        }));
                        ui.end_row();
                    }
                });
        });
        if let Some(to) = put {
            let (edit, missing) = pindelay::set(b, part, &to);
            self.note = (!missing.is_empty())
                .then(|| format!("No pad of this name here: {}", missing.join(", ")));
            if let Some(e) = edit {
                self.apply = Some(("Pin delays set".into(), vec![e]));
            }
        }
    }
}
