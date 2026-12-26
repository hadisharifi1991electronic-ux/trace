//! The fields window: E, H, energy density and copper current on cut planes
//! of a solved antenna, at any phase of the cycle, and beside HFSS's.

use crate::fieldview::FieldView;
use eframe::egui::{self, Color32};
use trace_core::emfield::FieldMap;
use trace_core::fem3d::PlaneAsk;
use trace_core::fieldmap;

#[derive(Default)]
pub struct FieldWindow {
    pub open: bool,
    map: Vec<FieldMap>,
    view: FieldView,
    /// HFSS's fields, for a solve still to come on the same planes.
    want: Option<FieldMap>,
    note: Option<String>,
}

impl FieldWindow {
    /// The planes the next solve is to keep, when HFSS's fields wait for it.
    pub fn wanted(&self) -> Option<Vec<PlaneAsk>> {
        self.want.as_ref().map(fieldmap::same_planes)
    }

    /// A new solve's fields.
    pub fn set(&mut self, mut m: FieldMap) {
        self.note = None;
        if let Some(w) = self.want.take() {
            match m.set_reference(w) {
                Ok(_) => self.open = true,
                Err(e) => self.note = Some(e),
            }
        }
        self.map = vec![m];
    }

    pub fn has(&self) -> bool {
        !self.map.is_empty()
    }

    /// Opens a saved map, or HFSS's fields to compare with.
    pub fn load(&mut self, path: &std::path::Path, f_ghz: f64) {
        self.open = true;
        self.note = None;
        match trace_export::fields::open(path, f_ghz) {
            Err(e) => self.note = Some(e),
            Ok(m) if m.title != "HFSS" => self.map = vec![m],
            Ok(m) => {
                let done = self
                    .map
                    .first_mut()
                    .is_some_and(|a| a.set_reference(m.clone()).is_ok());
                if !done {
                    self.want = Some(m);
                }
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, f_ghz: f64) {
        let mut open = self.open;
        egui::Window::new("Fields")
            .open(&mut open)
            .default_pos([240.0, 110.0])
            .default_size([1080.0, 640.0])
            .vscroll(true)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button("Open…")
                        .on_hover_text(
                            "A field map saved here (.tracefield), or HFSS's fields to compare \
                             with: the .zip or one of the .fld files its export script wrote",
                        )
                        .clicked()
                    {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Fields", &["tracefield", "zip", "fld"])
                            .pick_file()
                        {
                            self.load(&p, f_ghz);
                        }
                    }
                    if let Some(m) = self.map.first() {
                        if ui.button("Save…").clicked() {
                            if let Some(p) = rfd::FileDialog::new()
                                .add_filter("Trace fields", &["tracefield"])
                                .set_file_name("fields.tracefield")
                                .save_file()
                            {
                                let r = m
                                    .to_bytes()
                                    .and_then(|b| std::fs::write(&p, b).map_err(|e| e.to_string()));
                                self.note = Some(match r {
                                    Ok(()) => format!("Saved {}", p.display()),
                                    Err(e) => format!("Could not save: {e}"),
                                });
                            }
                        }
                    }
                });
                if let Some(w) = &self.want {
                    ui.colored_label(
                        Color32::from_rgb(230, 170, 60),
                        format!(
                            "HFSS's fields are read ({} planes). Solve the antenna: Trace then \
                             keeps its own on the same points and shows both.",
                            w.planes.len()
                        ),
                    );
                }
                if let Some(n) = &self.note {
                    ui.weak(n);
                }
                if self.map.is_empty() {
                    ui.weak("Solve an antenna to see its fields here, or open a saved map.");
                }
                self.view.show(ui, ctx, &self.map);
            });
        self.open = open;
    }

    /// The view set up from the start (screenshots): quantity, plane, phase.
    pub fn preset(&mut self, spec: &str) {
        self.view.preset(spec);
    }
}
