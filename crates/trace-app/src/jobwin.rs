//! The Output Job window (Altium's OutJob editor): the board's job, each
//! output on or off with its folder and choices, add and remove outputs,
//! the variant, a zip, then Run. Jobs load from and save to .traceoutjob
//! files too.

use eframe::egui::{self, RichText};
use trace_core::outjob::{Output, OutputJob, OutputKind};
use trace_core::Board;

#[derive(Default)]
pub struct JobWindow {
    pub open: bool,
    /// The job being edited (from the board when the window opens).
    job: Option<OutputJob>,
    add: usize,
    /// What the last run made, a line per output.
    pub last: Vec<(String, bool)>,
}

/// What the window asks the app to do.
pub enum JobAct {
    /// Keep the job with the board.
    Keep(OutputJob),
    /// Run it.
    Run(OutputJob),
}

impl JobWindow {
    pub fn open_for(&mut self, board: &Board) {
        self.open = true;
        self.job = Some(board.output_job.clone().unwrap_or_default());
    }

    pub fn show(&mut self, ctx: &egui::Context, board: &Board) -> Option<JobAct> {
        if !self.open {
            return None;
        }
        let mut out = None;
        let mut open = self.open;
        let job = self
            .job
            .get_or_insert_with(|| board.output_job.clone().unwrap_or_default());
        egui::Window::new("Output Job")
            .open(&mut open)
            .default_width(560.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut job.name);
                });
                ui.horizontal(|ui| {
                    ui.label("Folder")
                        .on_hover_text("Beside the board file when relative");
                    ui.text_edit_singleline(&mut job.folder);
                    ui.checkbox(&mut job.zip, "and a zip of it all");
                });
                ui.horizontal(|ui| {
                    ui.label("Variant");
                    let shown = job.variant.clone().unwrap_or("(as designed)".into());
                    egui::ComboBox::from_id_salt("job_variant")
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut job.variant, None, "(as designed)");
                            for v in &board.variants {
                                ui.selectable_value(
                                    &mut job.variant,
                                    Some(v.name.clone()),
                                    &v.name,
                                );
                            }
                        });
                });
                ui.separator();
                let mut remove = None;
                egui::Grid::new("job_outputs")
                    .striped(true)
                    .num_columns(4)
                    .show(ui, |ui| {
                        ui.label(RichText::new("Output").strong());
                        ui.label(RichText::new("Folder").strong());
                        ui.label(RichText::new("Choices").strong());
                        ui.label("");
                        ui.end_row();
                        for (i, o) in job.outputs.iter_mut().enumerate() {
                            ui.checkbox(&mut o.enabled, o.kind.label());
                            ui.add_sized([100.0, 20.0], egui::TextEdit::singleline(&mut o.folder));
                            ui.horizontal(|ui| match &mut o.kind {
                                OutputKind::Gerber { x2 } => {
                                    ui.checkbox(x2, "X2");
                                }
                                OutputKind::Drill { inch, merge } => {
                                    ui.checkbox(inch, "inch");
                                    ui.checkbox(merge, "PTH+NPTH in one");
                                }
                                OutputKind::Step { models, vias } => {
                                    ui.checkbox(models, "part models");
                                    ui.checkbox(vias, "via holes");
                                }
                                OutputKind::AssemblyPdf { a4 }
                                | OutputKind::FabDrawingPdf { a4 } => {
                                    ui.checkbox(a4, "A4");
                                }
                                _ => {}
                            });
                            if ui.small_button("Remove").clicked() {
                                remove = Some(i);
                            }
                            ui.end_row();
                        }
                    });
                if let Some(i) = remove {
                    job.outputs.remove(i);
                }
                ui.horizontal(|ui| {
                    let all = OutputKind::all();
                    self.add = self.add.min(all.len() - 1);
                    egui::ComboBox::from_id_salt("job_add")
                        .selected_text(all[self.add].label())
                        .show_ui(ui, |ui| {
                            for (i, k) in all.iter().enumerate() {
                                ui.selectable_value(&mut self.add, i, k.label());
                            }
                        });
                    if ui.button("Add output").clicked() {
                        let kind = all[self.add].clone();
                        job.outputs.push(Output {
                            folder: kind.usual_folder().into(),
                            kind,
                            enabled: true,
                        });
                    }
                    if ui
                        .button("Every output")
                        .on_hover_text("Start again from the default job")
                        .clicked()
                    {
                        *job = OutputJob::default();
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .button(RichText::new("Run").strong())
                        .on_hover_text("Make every output that is on")
                        .clicked()
                    {
                        out = Some(JobAct::Run(job.clone()));
                    }
                    let kept = board.output_job.as_ref() == Some(job);
                    if ui
                        .add_enabled(!kept, egui::Button::new("Keep with the board"))
                        .on_hover_text("Saved in the board file")
                        .clicked()
                    {
                        out = Some(JobAct::Keep(job.clone()));
                    }
                    if ui.button("Open…").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Output Job", &["traceoutjob"])
                            .pick_file()
                        {
                            match std::fs::read_to_string(&p)
                                .map_err(|e| e.to_string())
                                .and_then(|t| OutputJob::from_json(&t))
                            {
                                Ok(j) => *job = j,
                                Err(e) => self.last = vec![(e, true)],
                            }
                        }
                    }
                    if ui.button("Save as…").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Output Job", &["traceoutjob"])
                            .set_file_name(format!("{}.traceoutjob", job.name))
                            .save_file()
                        {
                            if let Err(e) = std::fs::write(&p, job.to_json()) {
                                self.last = vec![(e.to_string(), true)];
                            }
                        }
                    }
                });
                for (line, bad) in &self.last {
                    let t = RichText::new(line);
                    ui.label(if *bad {
                        t.color(egui::Color32::from_rgb(220, 90, 80))
                    } else {
                        t
                    });
                }
            });
        self.open = open;
        out
    }
}
