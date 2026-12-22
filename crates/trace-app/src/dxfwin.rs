//! File > Import > DXF: a mechanical drawing as the board's shape, or as
//! lines on a layer.

use crate::linetool::layer_box;
use eframe::egui::{self, Color32, Pos2, RichText, Stroke};
use std::path::Path;
use trace_core::dxf::{self, Drawing, Item};
use trace_core::edit::Edit;
use trace_core::{Board, LayerRef};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    AsDrawn,
    Corner,
    Centre,
}

pub struct DxfWin {
    pub open: bool,
    name: String,
    drawing: Drawing,
    /// Each layer of the file, how much is on it, and whether to take it.
    layers: Vec<(String, usize, bool)>,
    unit: f64,
    /// Make the board's shape; else draw lines on `layer`.
    shape: bool,
    layer: LayerRef,
    width: f64,
    place: Place,
    by: [f64; 2],
}

impl Default for DxfWin {
    fn default() -> Self {
        DxfWin {
            open: false,
            name: String::new(),
            drawing: Drawing::default(),
            layers: Vec::new(),
            unit: 1.0,
            shape: true,
            layer: LayerRef::Mechanical(1),
            width: 6.0,
            place: Place::AsDrawn,
            by: [0.0; 2],
        }
    }
}

const UNITS: [(&str, f64); 5] = [
    ("mm", 1.0),
    ("inch", 25.4),
    ("mil", 0.0254),
    ("cm", 10.0),
    ("m", 1000.0),
];

impl DxfWin {
    pub fn load(&mut self, path: &Path) -> Result<(), String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let d = dxf::read(&bytes)?;
        self.unit = d.unit_mm.unwrap_or(1.0);
        self.layers = d.layers().into_iter().map(|(l, n)| (l, n, true)).collect();
        self.name = path
            .file_name()
            .map_or(String::new(), |n| n.to_string_lossy().into_owned());
        self.drawing = d;
        self.open = true;
        Ok(())
    }

    /// The pieces chosen, in mil, where they go on the board.
    fn items(&self, board: &Board) -> Vec<Item> {
        let on = |l: &str| self.layers.iter().any(|x| x.2 && x.0 == l);
        let k = self.unit / 0.0254;
        let raw = self.drawing.take(on, k, [0.0; 2]);
        let Some(b) = dxf::extent(&raw) else {
            return raw;
        };
        let mid = |b: [f64; 4]| [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
        let mut by = match self.place {
            Place::AsDrawn => [0.0, 0.0],
            Place::Corner => [-b[0], -b[1]],
            Place::Centre => {
                let o = board.geometry.outline.iter();
                let o = o.fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
                    let (x, y) = (p.x.mil(), p.y.mil());
                    [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)]
                });
                let (to, from) = (if o[0] <= o[2] { mid(o) } else { [0.0; 2] }, mid(b));
                [to[0] - from[0], to[1] - from[1]]
            }
        };
        by[0] += self.by[0];
        by[1] += self.by[1];
        self.drawing.take(on, k, by)
    }

    /// The window. Returns edits, or what is wrong with none.
    pub fn show(&mut self, ctx: &egui::Context, board: &Board) -> Option<(String, Vec<Edit>)> {
        if !self.open {
            return None;
        }
        let items = self.items(board);
        let mut out = None;
        let mut open = true;
        egui::Window::new("Import DXF")
            .open(&mut open)
            .default_width(430.0)
            .show(ctx, |ui| {
                ui.strong(&self.name);
                if let Some(b) = dxf::extent(&items) {
                    let (w, h) = ((b[2] - b[0]) * 0.0254, (b[3] - b[1]) * 0.0254);
                    ui.label(format!("{} pieces, {w:.2} × {h:.2} mm", items.len()));
                    preview(ui, &items, b);
                } else {
                    ui.label("No layer chosen.");
                }
                ui.horizontal(|ui| {
                    ui.label("One unit is");
                    let shown = UNITS.iter().find(|u| u.1 == self.unit);
                    egui::ComboBox::from_id_salt("dxf_unit")
                        .width(70.0)
                        .selected_text(shown.map_or("other", |u| u.0))
                        .show_ui(ui, |ui| {
                            for (n, v) in UNITS {
                                ui.selectable_value(&mut self.unit, v, n);
                            }
                        });
                    if self.drawing.unit_mm.is_none() {
                        ui.label(RichText::new("The file does not say: check the size.").weak());
                    }
                });
                ui.label("Layers of the file");
                egui::ScrollArea::vertical()
                    .max_height(130.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (name, n, on) in &mut self.layers {
                            ui.checkbox(on, format!("{name}  ({n})"));
                        }
                    });
                if !self.drawing.left.is_empty() {
                    let left: Vec<String> = (self.drawing.left.iter())
                        .map(|(k, n)| format!("{n} {k}"))
                        .collect();
                    let left = format!("Left out: {}", left.join(", "));
                    ui.label(RichText::new(left).weak());
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Use as");
                    ui.radio_value(&mut self.shape, true, "Board shape and cutouts")
                        .on_hover_text("The biggest closed ring is the board; the rings inside it are holes milled through it");
                    ui.radio_value(&mut self.shape, false, "Lines on a layer");
                });
                if !self.shape {
                    ui.horizontal(|ui| {
                        layer_box(ui, "dxf_layer", &mut self.layer);
                        ui.label("Width");
                        ui.add(
                            egui::DragValue::new(&mut self.width)
                                .speed(0.1)
                                .range(0.1..=1000.0)
                                .suffix(" mil"),
                        );
                    });
                }
                ui.horizontal(|ui| {
                    ui.label("Place");
                    ui.radio_value(&mut self.place, Place::AsDrawn, "As drawn");
                    ui.radio_value(&mut self.place, Place::Corner, "Lower left at 0, 0");
                    ui.radio_value(&mut self.place, Place::Centre, "Centred on the board");
                });
                ui.horizontal(|ui| {
                    ui.label("Move by");
                    for (n, v) in ["X", "Y"].into_iter().zip(&mut self.by) {
                        ui.label(n);
                        ui.add(egui::DragValue::new(v).speed(1.0).suffix(" mil"));
                    }
                });
                ui.separator();
                let go = egui::Button::new("Import");
                if ui.add_enabled(!items.is_empty(), go).clicked() {
                    out = Some(if self.shape {
                        match dxf::board_shape(board, &items) {
                            Ok((e, 0)) => ("Board shape from a DXF".to_string(), e),
                            Ok((e, n)) => (format!("Board shape and {n} cutouts from a DXF"), e),
                            Err(why) => (why, Vec::new()),
                        }
                    } else {
                        let e = dxf::drawn(board, &items, &self.layer, self.width);
                        (format!("Imported {} lines from a DXF", e.len()), e)
                    });
                }
            });
        let done = out.as_ref().is_some_and(|o| !o.1.is_empty());
        self.open = open && !done;
        out
    }

    /// The layer the lines went on, to show it.
    pub fn drawn_on(&self) -> Option<LayerRef> {
        (!self.shape).then(|| self.layer.clone())
    }
}

fn preview(ui: &mut egui::Ui, items: &[Item], b: [f64; 4]) {
    let size = egui::vec2(ui.available_width().min(430.0), 170.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 3.0, Color32::from_gray(16));
    let (w, h) = ((b[2] - b[0]).max(1e-6), (b[3] - b[1]).max(1e-6));
    let k = ((rect.width() as f64 - 16.0) / w).min((rect.height() as f64 - 16.0) / h);
    let c = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
    let at = |q: [f64; 2]| {
        Pos2::new(
            rect.center().x + ((q[0] - c[0]) * k) as f32,
            rect.center().y - ((q[1] - c[1]) * k) as f32,
        )
    };
    let pen = Stroke::new(1.2_f32, Color32::from_rgb(236, 170, 90));
    // A drawing with more than this is only sampled here.
    let step = items.len() / 20_000 + 1;
    for i in items.iter().step_by(step) {
        let pts: Vec<Pos2> = i.points(0.5 / k).into_iter().map(at).collect();
        p.add(egui::Shape::line(pts, pen));
    }
}
