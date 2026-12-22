//! The Part labels window: designators of one size, put beside their
//! parts clear of pads, silkscreen and one another.

use eframe::egui::{self, RichText};
use std::collections::BTreeSet;
use trace_core::edit::Edit;
use trace_core::part_text::{self, Layout};
use trace_core::Board;

pub struct LabelWindow {
    pub open: bool,
    how: Layout,
    /// One size for all, kept while the box is off.
    size: (f64, f64),
    resize: bool,
    all: bool,
    last: Option<String>,
}

impl Default for LabelWindow {
    fn default() -> Self {
        LabelWindow {
            open: false,
            how: Layout::default(),
            size: (40.0, 6.0),
            resize: false,
            all: true,
            last: None,
        }
    }
}

impl LabelWindow {
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        board: &Board,
        selected: &BTreeSet<usize>,
    ) -> Option<(String, Vec<Edit>)> {
        let mut open = self.open;
        let mut out = None;
        egui::Window::new("Part labels")
            .open(&mut open)
            .resizable(false)
            .default_width(320.0)
            .show(ctx, |ui| {
                if selected.is_empty() {
                    self.all = true;
                }
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.all, true, "All parts");
                    ui.add_enabled_ui(!selected.is_empty(), |ui| {
                        let n = selected.len();
                        ui.radio_value(&mut self.all, false, format!("The {n} selected"));
                    });
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.resize, "Make them all");
                    ui.add_enabled_ui(self.resize, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut self.size.0)
                                .speed(1.0)
                                .range(10.0..=500.0)
                                .suffix(" mil high"),
                        );
                        ui.add(
                            egui::DragValue::new(&mut self.size.1)
                                .speed(0.2)
                                .range(2.0..=50.0)
                                .suffix(" mil stroke"),
                        );
                    });
                });
                ui.horizontal(|ui| {
                    ui.label("Gap");
                    ui.add(
                        egui::DragValue::new(&mut self.how.gap)
                            .speed(0.5)
                            .range(0.0..=100.0)
                            .suffix(" mil"),
                    );
                    ui.checkbox(&mut self.how.upright, "May stand upright");
                });
                if ui
                    .button("Place labels")
                    .on_hover_text(
                        "Moves each designator beside its part. Hidden ones stay hidden.",
                    )
                    .clicked()
                {
                    self.how.size = self.resize.then_some(self.size);
                    let parts = if self.all {
                        (0..board.components.len()).collect()
                    } else {
                        selected.clone()
                    };
                    let (edits, done) = part_text::arrange(board, &parts, &self.how);
                    let left = match done.crowded {
                        0 => "all are clear".to_string(),
                        1 => "1 has no clear room".into(),
                        n => format!("{n} have no clear room"),
                    };
                    self.last = Some(format!("{} labels moved; {left}.", done.moved));
                    out = Some((format!("Placed {} part labels", done.moved), edits));
                }
                if let Some(t) = &self.last {
                    ui.label(RichText::new(t).weak());
                }
            });
        self.open = open;
        out
    }
}
