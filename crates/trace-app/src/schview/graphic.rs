//! The properties of drawn lines, boxes and free texts: a form in the
//! Navigator and Properties panels, and a window on a double click.

use super::*;
use trace_core::sch_graphic::set_words;
use trace_core::schematic::{SchShape, SchText};

/// Altium's four line widths, in mil.
const WIDTHS: [(f64, &str); 4] = [
    (0.0, "Smallest"),
    (10.0, "Small"),
    (30.0, "Medium"),
    (50.0, "Large"),
];

const ANCHORS: [&str; 9] = [
    "Bottom left",
    "Bottom centre",
    "Bottom right",
    "Centre left",
    "Centre",
    "Centre right",
    "Top left",
    "Top centre",
    "Top right",
];

/// What the form keeps between frames.
#[derive(Default)]
pub struct Form {
    /// The window a double click opens.
    pub open: bool,
    /// The words being typed, and the sheet and text they are for.
    words: String,
    words_for: Option<(usize, usize)>,
    /// The last change (field, undo steps after it, time), so typing or
    /// dragging a number is one undo step.
    last: Option<(u8, usize, f64)>,
}

/// One change, to every selected shape or text.
enum Change {
    Shape(u8, Box<dyn Fn(&mut SchShape)>),
    Text(u8, Box<dyn Fn(&mut SchText)>),
}

fn color_button(ui: &mut egui::Ui, c: [u8; 3]) -> Option<[u8; 3]> {
    let mut c = c;
    ui.color_edit_button_srgb(&mut c).changed().then_some(c)
}

impl Schematics {
    /// Whether the selection is drawn graphics and free texts only.
    pub fn graphics_selected(&self) -> bool {
        let n = self.sel.shapes.len() + self.sel.texts.len();
        n > 0 && n == self.sel.len()
    }

    /// The form for the selected graphics; `at` tells its copies apart.
    pub fn graphic_form(&mut self, ui: &mut egui::Ui, at: &str) {
        if !self.graphics_selected() {
            return;
        }
        let cur = self.current;
        let Some(d) = self
            .slots
            .get(cur)
            .and_then(|s| s.sheet.as_ref())
            .map(|s| &s.drawing)
        else {
            return;
        };
        let shape = self.sel.shapes.first().and_then(|&i| d.shapes.get(i));
        let text = self.sel.texts.first().and_then(|&i| d.texts.get(i));
        let (shape, text) = (shape.cloned(), text.cloned());
        let mut change = None;
        ui.push_id(at, |ui| {
            if let Some(s) = &shape {
                change = shape_fields(ui, s);
            }
            if let Some(t) = &text {
                let one = (self.sel.texts.len() == 1).then(|| (cur, self.sel.texts[0]));
                change = text_fields(ui, t, one, &mut self.graphic).or(change.take());
            }
        });
        let Some(change) = change else { return };
        // The same field changed again within a second goes with the last
        // undo step.
        let field = match &change {
            Change::Shape(f, _) | Change::Text(f, _) => *f,
        };
        let sel = self.sel.clone();
        let apply = |s: &mut Sheet| match &change {
            Change::Shape(_, f) => sel
                .shapes
                .iter()
                .for_each(|&i| s.drawing.shapes.get_mut(i).into_iter().for_each(f)),
            Change::Text(_, f) => sel
                .texts
                .iter()
                .for_each(|&i| s.drawing.texts.get_mut(i).into_iter().for_each(f)),
        };
        let now = ui.input(|i| i.time);
        self.edit_run(field, now, apply);
    }

    /// An edit of `field` that goes with the last undo step when that was
    /// the same field less than a second ago.
    pub(super) fn edit_run(&mut self, field: u8, now: f64, apply: impl FnOnce(&mut Sheet)) {
        let goes_on = self
            .graphic
            .last
            .is_some_and(|(f, n, t)| f == field && n == self.undo.len() && now - t < 1.0);
        let cur = self.current;
        if goes_on && self.redo.is_empty() {
            if let Some(s) = self.slots.get_mut(cur).and_then(|s| s.sheet.as_mut()) {
                apply(s);
            }
            self.after_edit(cur);
        } else {
            self.edit(apply);
        }
        self.graphic.last = Some((field, self.undo.len(), now));
    }

    /// The form in a window of its own, from a double click.
    pub fn graphic_window(&mut self, ctx: &egui::Context) {
        if !self.graphic.open {
            return;
        }
        if !self.graphics_selected() {
            self.graphic.open = false;
            return;
        }
        let mut open = true;
        egui::Window::new("Graphic properties")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(260.0)
            .show(ctx, |ui| self.graphic_form(ui, "window"));
        self.graphic.open = open;
    }
}

fn shape_fields(ui: &mut egui::Ui, s: &SchShape) -> Option<Change> {
    let mut out = None;
    ui.label(RichText::new("Line or box").strong());
    egui::Grid::new("shape").num_columns(2).show(ui, |ui| {
        ui.label("Width");
        // The nearest of the four, as they are saved to Altium.
        let near = WIDTHS
            .iter()
            .min_by(|a, b| (a.0 - s.width).abs().total_cmp(&(b.0 - s.width).abs()))
            .map_or("", |w| w.1);
        egui::ComboBox::from_id_salt("width")
            .selected_text(near)
            .show_ui(ui, |ui| {
                for (w, n) in WIDTHS {
                    if ui.selectable_label(n == near, n).clicked() {
                        out = Some(Change::Shape(0, Box::new(move |s| s.width = w)));
                    }
                }
            });
        ui.end_row();
        ui.label("Line");
        ui.horizontal(|ui| {
            if let Some(c) = color_button(ui, s.stroke.unwrap_or([0, 0, 0])) {
                out = Some(Change::Shape(1, Box::new(move |s| s.stroke = Some(c))));
            }
            let mut dashed = s.dashed;
            if ui.checkbox(&mut dashed, "Dashed").changed() {
                out = Some(Change::Shape(2, Box::new(move |s| s.dashed = dashed)));
            }
        });
        ui.end_row();
        // An open line or arc has no inside.
        let closed = match &s.geom {
            SchGeom::Line(_) => false,
            SchGeom::Poly(_) | SchGeom::Rect { .. } => true,
            SchGeom::Arc { start, end, .. } => end - start >= 359.99 || s.fill.is_some(),
        };
        if closed {
            ui.label("Fill");
            ui.horizontal(|ui| {
                let mut on = s.fill.is_some();
                if ui.checkbox(&mut on, "").changed() {
                    let f = on.then_some([255, 255, 176]);
                    out = Some(Change::Shape(3, Box::new(move |s| set_fill(s, f))));
                }
                if let Some(c) = s.fill.and_then(|f| color_button(ui, f)) {
                    out = Some(Change::Shape(4, Box::new(move |s| set_fill(s, Some(c)))));
                }
            });
            ui.end_row();
        }
    });
    ui.label(
        RichText::new("Drag a square handle on the sheet to reshape it.")
            .weak()
            .small(),
    );
    out
}

/// Fills a closed shape; an open line in the same selection stays open.
fn set_fill(s: &mut SchShape, f: Option<[u8; 3]>) {
    if !matches!(s.geom, SchGeom::Line(_)) {
        s.fill = f;
    }
}

fn text_fields(
    ui: &mut egui::Ui,
    t: &SchText,
    one: Option<(usize, usize)>,
    form: &mut Form,
) -> Option<Change> {
    let mut out = None;
    ui.label(RichText::new("Text").strong());
    if one.is_some() {
        let id = ui.id().with("words");
        // What is typed is kept while it is typed in, so it can be cleared
        // and written anew; an empty text is not applied, as it could not
        // be found again.
        if form.words_for != one || !ui.memory(|m| m.has_focus(id)) {
            form.words_for = one;
            form.words = t.text.clone();
        }
        let r = ui.add(
            egui::TextEdit::multiline(&mut form.words)
                .id(id)
                .desired_rows(2)
                .desired_width(240.0),
        );
        if r.changed() && !form.words.trim().is_empty() {
            let w = form.words.clone();
            out = Some(Change::Text(10, Box::new(move |t| set_words(t, &w))));
        }
    }
    egui::Grid::new("text").num_columns(2).show(ui, |ui| {
        ui.label("Size");
        let mut size = t.size;
        // Altium's fonts come in whole points, 10 mil each here.
        let drag = egui::DragValue::new(&mut size)
            .range(10.0..=2000.0)
            .speed(2.0)
            .suffix(" mil");
        if ui.add(drag).changed() {
            let size = (size / 10.0).round() * 10.0;
            if size != t.size {
                out = Some(Change::Text(11, Box::new(move |t| t.size = size)));
            }
        }
        ui.end_row();
        ui.label("Style");
        ui.horizontal(|ui| {
            if let Some(c) = color_button(ui, t.color) {
                out = Some(Change::Text(12, Box::new(move |t| t.color = c)));
            }
            let (mut b, mut i) = (t.bold, t.italic);
            if ui.checkbox(&mut b, "Bold").changed() {
                out = Some(Change::Text(13, Box::new(move |t| t.bold = b)));
            }
            if ui.checkbox(&mut i, "Italic").changed() {
                out = Some(Change::Text(14, Box::new(move |t| t.italic = i)));
            }
        });
        ui.end_row();
        ui.label("Anchor");
        egui::ComboBox::from_id_salt("anchor")
            .selected_text(ANCHORS[t.just.min(8) as usize])
            .show_ui(ui, |ui| {
                for (k, n) in ANCHORS.iter().enumerate() {
                    // Several lines hang from their top, as Altium saves them.
                    if t.text.contains('\n') && k < 6 {
                        continue;
                    }
                    if ui.selectable_label(k == t.just as usize, *n).clicked() {
                        let k = k as u8;
                        out = Some(Change::Text(15, Box::new(move |t| t.just = k)));
                    }
                }
            });
        ui.end_row();
    });
    out
}
