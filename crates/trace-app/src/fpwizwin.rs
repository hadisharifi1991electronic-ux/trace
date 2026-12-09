//! The footprint wizard's form (in the footprint editor's side panel):
//! package family, IPC-7351 density and the package's dimensions from the
//! datasheet; makes an IPC-named footprint with pads, silk, courtyard,
//! assembly outline and 3D body.

use eframe::egui::{self, RichText};
use trace_core::footprint::Footprint;
use trace_core::fpwizard::{self, ChipKind, Density, Package, Tol};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Chip,
    Soic,
    Qfp,
    Qfn,
    Dfn,
    Bga,
}

impl Family {
    const ALL: [Family; 6] = [
        Family::Chip,
        Family::Soic,
        Family::Qfp,
        Family::Qfn,
        Family::Dfn,
        Family::Bga,
    ];

    fn label(self) -> &'static str {
        match self {
            Family::Chip => "Chip (R, C, L)",
            Family::Soic => "SOIC / SOP",
            Family::Qfp => "QFP",
            Family::Qfn => "QFN",
            Family::Dfn => "DFN",
            Family::Bga => "BGA",
        }
    }

    /// A common part of the family to start from.
    fn example(self) -> Package {
        match self {
            Family::Chip => Package::Chip {
                kind: ChipKind::Resistor,
                l: Tol::new(1.45, 1.75),
                w: Tol::new(0.65, 0.95),
                t: Tol::new(0.15, 0.45),
                h: 0.55,
            },
            Family::Soic => Package::GullWing {
                pins: 8,
                four_sides: false,
                pitch: 1.27,
                span: Tol::new(5.8, 6.2),
                span2: Tol::new(5.8, 6.2),
                b: Tol::new(0.31, 0.51),
                t: Tol::new(0.4, 1.27),
                d: 4.9,
                e: 3.9,
                h: 1.75,
            },
            Family::Qfp => Package::GullWing {
                pins: 48,
                four_sides: true,
                pitch: 0.5,
                span: Tol::new(8.8, 9.2),
                span2: Tol::new(8.8, 9.2),
                b: Tol::new(0.17, 0.27),
                t: Tol::new(0.45, 0.75),
                d: 7.0,
                e: 7.0,
                h: 1.6,
            },
            Family::Qfn | Family::Dfn => Package::NoLead {
                nx: if self == Family::Qfn { 4 } else { 0 },
                ny: 4,
                pitch: 0.5,
                d: Tol::new(2.95, 3.05),
                e: Tol::new(2.95, 3.05),
                b: Tol::new(0.18, 0.30),
                t: Tol::new(0.3, 0.5),
                exposed: Some([1.7, 1.7]),
                h: 0.9,
            },
            Family::Bga => Package::Bga {
                rows: 10,
                cols: 10,
                pitch: 0.8,
                ball: 0.4,
                d: 9.0,
                e: 9.0,
                h: 1.2,
            },
        }
    }
}

pub struct Wizard {
    family: Family,
    pkg: Package,
    density: Density,
}

impl Default for Wizard {
    fn default() -> Self {
        Wizard {
            family: Family::Chip,
            pkg: Family::Chip.example(),
            density: Density::Nominal,
        }
    }
}

fn mm(ui: &mut egui::Ui, label: &str, v: &mut f64, hint: &str) {
    ui.label(label).on_hover_text(hint);
    ui.add(
        egui::DragValue::new(v)
            .speed(0.01)
            .range(0.0..=200.0)
            .max_decimals(3)
            .suffix(" mm"),
    );
    ui.end_row();
}

fn tol(ui: &mut egui::Ui, label: &str, t: &mut Tol, hint: &str) {
    ui.label(label).on_hover_text(hint);
    ui.horizontal(|ui| {
        ui.add(
            egui::DragValue::new(&mut t.min)
                .speed(0.01)
                .range(0.0..=200.0)
                .max_decimals(3),
        );
        ui.label("to");
        ui.add(
            egui::DragValue::new(&mut t.max)
                .speed(0.01)
                .range(0.0..=200.0)
                .max_decimals(3)
                .suffix(" mm"),
        );
    });
    ui.end_row();
}

fn count(ui: &mut egui::Ui, label: &str, v: &mut u32, hint: &str) {
    ui.label(label).on_hover_text(hint);
    ui.add(egui::DragValue::new(v).range(0..=2000));
    ui.end_row();
}

impl Wizard {
    /// The form set to a family by name (chip, soic, qfp, qfn, dfn, bga),
    /// with its example part.
    pub fn for_family(name: &str) -> Wizard {
        let family = Family::ALL
            .into_iter()
            .find(|f| {
                f.label()
                    .to_ascii_lowercase()
                    .starts_with(&name.to_ascii_lowercase())
            })
            .unwrap_or(Family::Chip);
        Wizard {
            family,
            pkg: family.example(),
            density: Density::Nominal,
        }
    }

    /// The footprint the form gives now.
    pub fn make(&self) -> Result<Footprint, String> {
        fpwizard::make(&self.pkg, self.density)
    }

    /// The form; returns a new footprint when Make is pressed, or an
    /// error to show.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<Result<Footprint, String>> {
        let mut out = None;
        ui.label(RichText::new("Footprint wizard (IPC-7351B)").strong());
        ui.horizontal(|ui| {
            let before = self.family;
            egui::ComboBox::from_id_salt("fpw_family")
                .selected_text(self.family.label())
                .show_ui(ui, |ui| {
                    for f in Family::ALL {
                        ui.selectable_value(&mut self.family, f, f.label());
                    }
                });
            if self.family != before {
                self.pkg = self.family.example();
            }
            egui::ComboBox::from_id_salt("fpw_density")
                .selected_text(self.density.label())
                .show_ui(ui, |ui| {
                    for d in Density::ALL {
                        ui.selectable_value(&mut self.density, d, d.label());
                    }
                })
                .response
                .on_hover_text(
                    "Most: large lands for hand work and wave solder; Least: dense boards",
                );
        });
        egui::Grid::new("fpw_dims")
            .num_columns(2)
            .show(ui, |ui| match &mut self.pkg {
                Package::Chip { kind, l, w, t, h } => {
                    ui.label("Kind");
                    ui.horizontal(|ui| {
                        for k in ChipKind::ALL {
                            ui.radio_value(kind, k, k.label());
                        }
                    });
                    ui.end_row();
                    tol(
                        ui,
                        "Length L",
                        l,
                        "Body length, terminal end to terminal end",
                    );
                    tol(ui, "Width W", w, "Body (terminal) width");
                    tol(ui, "Terminal T", t, "Length of each terminal");
                    mm(ui, "Height", h, "Body height (largest)");
                }
                Package::GullWing {
                    pins,
                    four_sides,
                    pitch,
                    span,
                    span2,
                    b,
                    t,
                    d,
                    e,
                    h,
                } => {
                    count(ui, "Pins", pins, "All pins");
                    mm(ui, "Pitch", pitch, "Pin to pin");
                    tol(
                        ui,
                        "Lead span",
                        span,
                        "Toe to toe across the rows (E on a datasheet)",
                    );
                    if *four_sides {
                        tol(ui, "Lead span 2", span2, "Toe to toe the other way (D)");
                    }
                    tol(ui, "Lead width b", b, "Width of a lead");
                    tol(
                        ui,
                        "Foot length L",
                        t,
                        "Length of a lead's foot on the board",
                    );
                    mm(ui, "Body length", d, "Along the pin rows (D)");
                    mm(ui, "Body width", e, "Across (E1)");
                    mm(ui, "Height", h, "Body height (largest, A)");
                }
                Package::NoLead {
                    nx,
                    ny,
                    pitch,
                    d,
                    e,
                    b,
                    t,
                    exposed,
                    h,
                } => {
                    if self.family == Family::Qfn {
                        count(
                            ui,
                            "Pins top/bottom",
                            nx,
                            "On each of the top and bottom sides",
                        );
                    }
                    count(
                        ui,
                        "Pins left/right",
                        ny,
                        "On each of the left and right sides",
                    );
                    mm(ui, "Pitch", pitch, "Pin to pin");
                    tol(ui, "Body D", d, "Body width (x)");
                    tol(ui, "Body E", e, "Body height (y)");
                    tol(ui, "Terminal width b", b, "Width of a terminal");
                    tol(
                        ui,
                        "Terminal length L",
                        t,
                        "Length of a terminal from the body edge in",
                    );
                    ui.label("Exposed pad");
                    ui.horizontal(|ui| {
                        let mut has = exposed.is_some();
                        ui.checkbox(&mut has, "");
                        if has && exposed.is_none() {
                            *exposed = Some([d.nom() * 0.55, e.nom() * 0.55]);
                        }
                        if !has {
                            *exposed = None;
                        }
                        if let Some([x, y]) = exposed {
                            ui.add(
                                egui::DragValue::new(x)
                                    .speed(0.01)
                                    .range(0.0..=100.0)
                                    .suffix(" mm"),
                            );
                            ui.label("x");
                            ui.add(
                                egui::DragValue::new(y)
                                    .speed(0.01)
                                    .range(0.0..=100.0)
                                    .suffix(" mm"),
                            );
                        }
                    });
                    ui.end_row();
                    mm(ui, "Height", h, "Body height (largest, A)");
                }
                Package::Bga {
                    rows,
                    cols,
                    pitch,
                    ball,
                    d,
                    e,
                    h,
                } => {
                    count(ui, "Rows", rows, "Rows of balls (A, B, ...)");
                    count(ui, "Columns", cols, "Columns (1, 2, ...)");
                    mm(ui, "Pitch", pitch, "Ball to ball");
                    mm(ui, "Ball", ball, "Nominal ball diameter");
                    mm(ui, "Body D", d, "Body width");
                    mm(ui, "Body E", e, "Body height");
                    mm(ui, "Height", h, "Seated height (largest, A)");
                }
            });
        let name = fpwizard::ipc_name(&self.pkg, self.density);
        ui.horizontal(|ui| {
            ui.label(RichText::new(&name).monospace());
            if ui
                .button("Make footprint")
                .on_hover_text("Add it to the library: pads, silk, courtyard (mechanical 15), assembly outline (mechanical 13), 3D body")
                .clicked()
            {
                out = Some(fpwizard::make(&self.pkg, self.density));
            }
        });
        out
    }
}
