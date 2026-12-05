//! Find Text on the schematic (Altium's Ctrl+F): searches the texts of
//! the current sheet or every sheet (designators, values, net labels,
//! power ports, ports, pin names, notes), lists the hits, and jumps to
//! one: its sheet opens, the view frames it and it is outlined. F3 and
//! Shift+F3 step through the hits.

use eframe::egui::{self, Color32, RichText, Stroke};
use trace_core::schematic::{Drawing, SchText, TagKind};

#[derive(Clone, Debug)]
pub struct Hit {
    pub sheet: usize,
    pub sheet_name: String,
    pub text: String,
    pub what: &'static str,
    /// Box in sheet mil: x0, y0, x1, y1.
    pub b: [f32; 4],
    /// The part, when the hit is its designator.
    pub part: Option<usize>,
}

#[derive(Default)]
pub struct Find {
    pub open: bool,
    pub text: String,
    pub case: bool,
    pub whole: bool,
    pub current_only: bool,
    pub hits: Vec<Hit>,
    pub at: Option<usize>,
    /// Focus the text field on the next frame.
    focus: bool,
    /// Search on the next frame (TRACE_OPEN=find:TEXT).
    pending: bool,
    /// Searched for (text and options), so Enter steps on instead.
    done: Option<(String, bool, bool, bool)>,
}

/// What a click or key asks the sheet view to do.
pub enum Go {
    To(Hit),
}

fn text_box(t: &SchText) -> [f32; 4] {
    let w = t.text.chars().count() as f64 * 0.6 * t.size;
    let h = t.size;
    let (col, row) = (f64::from(t.just % 3), f64::from((t.just / 3).min(2)));
    let (x, y) = (t.at[0], t.at[1]);
    let b = match t.rot % 4 {
        0 => [
            x - col * w / 2.0,
            y - row * h / 2.0,
            x - col * w / 2.0 + w,
            y - row * h / 2.0 + h,
        ],
        2 => [
            x + col * w / 2.0 - w,
            y + row * h / 2.0 - h,
            x + col * w / 2.0,
            y + row * h / 2.0,
        ],
        _ => [
            x - h + row * h / 2.0 - h / 2.0,
            y - col * w / 2.0,
            x + row * h / 2.0,
            y - col * w / 2.0 + w,
        ],
    };
    b.map(|v| v as f32)
}

fn matches(hay: &str, needle: &str, case: bool, whole: bool) -> bool {
    let (h, n) = if case {
        (hay.to_string(), needle.to_string())
    } else {
        (hay.to_lowercase(), needle.to_lowercase())
    };
    if n.is_empty() {
        return false;
    }
    if !whole {
        return h.contains(&n);
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    h.match_indices(&n).any(|(i, _)| {
        let before = h[..i].chars().next_back().is_none_or(|c| !word(c));
        let after = h[i + n.len()..].chars().next().is_none_or(|c| !word(c));
        before && after
    })
}

/// The hits on one sheet.
pub fn search_sheet(
    d: &Drawing,
    sheet: usize,
    name: &str,
    needle: &str,
    case: bool,
    whole: bool,
    out: &mut Vec<Hit>,
) {
    for (k, t) in d.texts.iter().enumerate() {
        if !matches(&t.text, needle, case, whole) {
            continue;
        }
        let tag = d
            .tags
            .iter()
            .find(|g| g.graphic == Some(k as u32))
            .map(|g| g.kind);
        let part = t.part.map(|p| p as usize).filter(|&p| {
            d.parts
                .get(p)
                .is_some_and(|q| t.text.starts_with(&q.designator))
        });
        let what = match (tag, t.part, part) {
            (Some(TagKind::Label), ..) => "Net label",
            (Some(TagKind::Power), ..) => "Power port",
            (Some(TagKind::Port), ..) => "Port",
            (Some(TagKind::SheetEntry), ..) => "Sheet entry",
            (Some(TagKind::Directive), ..) => "Directive",
            (None, Some(_), Some(_)) => "Designator",
            (None, Some(_), None) => "Part text",
            (None, None, _) => "Text",
        };
        let b = match part {
            Some(p) => {
                let q = &d.parts[p];
                [q.min[0], q.min[1], q.max[0], q.max[1]].map(|v| v as f32)
            }
            None => text_box(t),
        };
        out.push(Hit {
            sheet,
            sheet_name: name.to_string(),
            text: t.text.clone(),
            what,
            b,
            part,
        });
    }
}

impl Find {
    /// Opens with `text` searched (for screenshots).
    pub fn preset(&mut self, text: &str) {
        self.open = true;
        self.text = text.to_string();
        self.pending = true;
    }

    pub fn show_box(&mut self) {
        self.open = true;
        self.focus = true;
    }

    /// The hit to show after stepping `by` (1 next, -1 previous).
    pub fn step(&mut self, by: i64) -> Option<Hit> {
        if self.hits.is_empty() {
            return None;
        }
        let n = self.hits.len() as i64;
        let i = match self.at {
            Some(i) => (i as i64 + by).rem_euclid(n),
            None if by < 0 => n - 1,
            None => 0,
        } as usize;
        self.at = Some(i);
        Some(self.hits[i].clone())
    }

    /// The Find Text window. `sheets` are (name, drawing) per slot (None
    /// while a sheet is still being read).
    pub fn window(
        &mut self,
        ctx: &egui::Context,
        current: usize,
        sheets: &[(String, Option<&Drawing>)],
    ) -> Option<Go> {
        if !self.open {
            return None;
        }
        let mut go = None;
        let mut open = true;
        let mut search = false;
        egui::Window::new("Find Text")
            .collapsible(false)
            .resizable(true)
            .default_width(380.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Text to find");
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.text)
                            .desired_width(220.0)
                            .hint_text("designator, net, value…"),
                    );
                    if self.focus {
                        r.request_focus();
                        self.focus = false;
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        search = true;
                        r.request_focus();
                    }
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.case, "Case sensitive");
                    ui.checkbox(&mut self.whole, "Whole words only");
                });
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.current_only, false, "All sheets");
                    ui.radio_value(&mut self.current_only, true, "Current sheet");
                });
                ui.horizontal(|ui| {
                    if ui.button("Find").clicked() {
                        search = true;
                    }
                    let n = self.hits.len();
                    if ui
                        .add_enabled(n > 0, egui::Button::new("◀ Previous"))
                        .on_hover_text("Shift+F3")
                        .clicked()
                    {
                        go = self.step(-1).map(Go::To);
                    }
                    if ui
                        .add_enabled(n > 0, egui::Button::new("Next ▶"))
                        .on_hover_text("F3")
                        .clicked()
                    {
                        go = self.step(1).map(Go::To);
                    }
                    if self.done.is_some() {
                        ui.label(match (n, self.at) {
                            (0, _) => "no matches".to_string(),
                            (n, Some(i)) => format!("{} of {n}", i + 1),
                            (n, None) => format!("{n} found"),
                        });
                    }
                });
                if !self.hits.is_empty() {
                    ui.separator();
                    let mut pick = None;
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .auto_shrink([false, true])
                        .show_rows(ui, 18.0, self.hits.len(), |ui, rows| {
                            for i in rows {
                                let h = &self.hits[i];
                                let line =
                                    format!("{:<12} {:<11} {}", h.sheet_name, h.what, h.text);
                                let r = ui.selectable_label(
                                    self.at == Some(i),
                                    RichText::new(line).monospace(),
                                );
                                if r.clicked() {
                                    pick = Some(i);
                                }
                            }
                        });
                    if let Some(i) = pick {
                        self.at = Some(i);
                        go = Some(Go::To(self.hits[i].clone()));
                    }
                }
                ui.label(
                    RichText::new("Enter finds (again: next), F3 / Shift+F3 step, Esc closes.")
                        .weak()
                        .small(),
                );
            });
        let ready = sheets.iter().all(|(_, d)| d.is_some());
        if self.pending && ready {
            self.pending = false;
            search = true;
        }
        let key = (self.text.clone(), self.case, self.whole, self.current_only);
        if search {
            if self.done.as_ref() == Some(&key) {
                go = self.step(1).map(Go::To);
            } else {
                self.hits.clear();
                let needle = self.text.trim();
                for (i, (name, d)) in sheets.iter().enumerate() {
                    if self.current_only && i != current {
                        continue;
                    }
                    if let Some(d) = d {
                        search_sheet(d, i, name, needle, self.case, self.whole, &mut self.hits);
                    }
                }
                self.at = None;
                self.done = Some(key);
                go = self.step(1).map(Go::To);
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
        self.open = open;
        go
    }

    /// Outlines the hit being shown, when it is on this sheet.
    pub fn paint(
        &self,
        painter: &egui::Painter,
        sheet: usize,
        to: impl Fn(f32, f32) -> egui::Pos2,
    ) {
        let Some(h) = self.at.and_then(|i| self.hits.get(i)) else {
            return;
        };
        if h.sheet != sheet || !self.open {
            return;
        }
        let r = egui::Rect::from_two_pos(
            to(h.b[0] - 25.0, h.b[1] - 25.0),
            to(h.b[2] + 25.0, h.b[3] + 25.0),
        );
        let c = Color32::from_rgb(255, 170, 0);
        painter.rect_filled(r, 2.0, c.gamma_multiply(0.18));
        painter.rect_stroke(r, 2.0, Stroke::new(2.0_f32, c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_words_and_case() {
        assert!(matches("1P0V_EN", "en", false, false));
        assert!(!matches("1P0V_EN", "en", true, false));
        assert!(!matches("1P0V_EN", "EN", false, true));
        assert!(matches("R3213", "r3213", false, true));
        assert!(matches("VIN 12V", "12V", false, true));
        assert!(!matches("C32", "C3", false, true));
    }
}
