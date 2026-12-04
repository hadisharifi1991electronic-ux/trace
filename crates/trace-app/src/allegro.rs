//! The Allegro look for the PCB view (View > Allegro look): solid layer
//! colours on black, grid dots, Allegro's function keys (F2 fit, F10
//! grid, F11 / F12 zoom), a Find panel for what clicks pick, a command
//! line (`x 100 200`, `ix 50`, `zoom fit`, `done`, `oops`) and Done, Oops
//! and Cancel on the right-click menu while routing.

use crate::canvas::View;
use crate::{App, Tool};
use eframe::egui::{self, Color32, Pos2, RichText, Shape};

/// The command line's state.
#[derive(Default)]
pub struct Cmd {
    pub text: String,
    /// A point typed (`x`, `ix`, `iy`), to be taken as a click on the
    /// board next frame.
    pub pick: Option<[f32; 2]>,
    /// The last point picked, for relative picks.
    pub last: Option<[f32; 2]>,
    /// What the last command said, and whether it was an error.
    pub said: Option<(String, bool)>,
    history: Vec<String>,
    back: usize,
}

/// The background of the Allegro look.
pub const BLACK: Color32 = Color32::from_rgb(0, 0, 0);

/// Grid dots over `rect`: every `step` mil, coarsened until they are at
/// least 8 px apart, with a brighter dot every fifth line.
pub fn draw_grid(shapes: &mut Vec<Shape>, view: &View, rect: egui::Rect, step: f32) {
    let mut s = step;
    while s * view.scale < 8.0 {
        s *= 2.0;
    }
    let [x0, y0, x1, y1] = view.visible();
    let (lo_x, hi_x) = (x0.min(x1), x0.max(x1));
    let (lo_y, hi_y) = (y0.min(y1), y0.max(y1));
    let (i0, i1) = ((lo_x / s).floor() as i64, (hi_x / s).ceil() as i64);
    let (j0, j1) = ((lo_y / s).floor() as i64, (hi_y / s).ceil() as i64);
    if (i1 - i0) * (j1 - j0) > 40_000 {
        return;
    }
    let dim = Color32::from_gray(70);
    let bright = Color32::from_gray(130);
    for i in i0..=i1 {
        for j in j0..=j1 {
            let p: Pos2 = view.to_screen(i as f32 * s, j as f32 * s);
            if !rect.contains(p) {
                continue;
            }
            let major = i % 5 == 0 && j % 5 == 0;
            shapes.push(Shape::rect_filled(
                egui::Rect::from_center_size(p, egui::vec2(1.0, 1.0)),
                0.0,
                if major { bright } else { dim },
            ));
        }
    }
}

/// A number in the board's units (mil, or mm when the app shows mm).
fn parse_len(s: &str, mm: bool) -> Option<f32> {
    let t = s.trim().to_ascii_lowercase();
    let (num, unit) = match t.find(|c: char| c.is_ascii_alphabetic()) {
        Some(i) => (&t[..i], &t[i..]),
        None => (t.as_str(), if mm { "mm" } else { "mil" }),
    };
    let v: f32 = num.trim().parse().ok()?;
    match unit {
        "mil" => Some(v),
        "mm" => Some(v / 0.0254),
        "in" | "inch" => Some(v * 1000.0),
        _ => None,
    }
}

impl App {
    /// Allegro's function keys, in the Allegro look: F2 zoom fit, F10 grid
    /// on and off, F11 zoom in, F12 zoom out, F9 cancel, F6 done.
    pub(crate) fn allegro_keys(&mut self, ctx: &egui::Context) {
        if !self.studio.allegro || self.scene.is_none() || self.mode_sch || self.mode_fp {
            return;
        }
        let k = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        if k(egui::Key::F2) {
            self.needs_fit = true;
        }
        if k(egui::Key::F10) {
            self.grid_dots = !self.grid_dots;
        }
        if k(egui::Key::F11) {
            self.zoom_by(1.5);
        }
        if k(egui::Key::F12) {
            self.zoom_by(1.0 / 1.5);
        }
        if k(egui::Key::F6) {
            self.route_done();
        }
        if k(egui::Key::F9) {
            self.router.cancel();
        }
    }

    /// Finishes the route being drawn (Allegro's Done).
    pub(crate) fn route_done(&mut self) {
        let Some(scene) = self.scene.as_ref() else {
            return;
        };
        if let Some(edits) = self.router.finish(&scene.board) {
            self.apply_edits("Routed a track", edits);
        }
    }

    /// Runs one command, Allegro's way. Returns what to show.
    pub(crate) fn allegro_command(&mut self, line: &str) -> Result<String, String> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let mm = self.studio.mm;
        let len = |i: usize| -> Result<f32, String> {
            words
                .get(i)
                .and_then(|w| parse_len(w, mm))
                .ok_or_else(|| format!("{}: a number is missing", words[0]))
        };
        let Some(first) = words.first().map(|w| w.to_ascii_lowercase()) else {
            return Ok(String::new());
        };
        let pick = |app: &mut App, p: [f32; 2]| {
            app.cmd.pick = Some(p);
            app.cmd.last = Some(p);
            Ok(format!("Pick at {:.2}, {:.2}", p[0], p[1]))
        };
        let last = self.cmd.last.or(self.cursor).unwrap_or([0.0, 0.0]);
        match first.as_str() {
            "x" => {
                let p = [len(1)?, len(2)?];
                pick(self, p)
            }
            "ix" => pick(self, [last[0] + len(1)?, last[1]]),
            "iy" => pick(self, [last[0], last[1] + len(1)?]),
            "ixy" => pick(self, [last[0] + len(1)?, last[1] + len(2)?]),
            "zoom" => match words.get(1).map(|w| w.to_ascii_lowercase()).as_deref() {
                Some("fit") | None => {
                    self.needs_fit = true;
                    Ok("Zoom fit".into())
                }
                Some("in") => {
                    self.zoom_by(1.5);
                    Ok("Zoom in".into())
                }
                Some("out") => {
                    self.zoom_by(1.0 / 1.5);
                    Ok("Zoom out".into())
                }
                Some("center") => {
                    let p = [len(2)?, len(3)?];
                    self.view.center_on(p, self.view.scale);
                    Ok(format!("Centred on {:.2}, {:.2}", p[0], p[1]))
                }
                Some(w) => Err(format!("zoom {w}: not known (fit, in, out, center X Y)")),
            },
            "grid" => {
                self.grid_dots = match words.get(1).map(|w| w.to_ascii_lowercase()).as_deref() {
                    Some("on") => true,
                    Some("off") => false,
                    _ => !self.grid_dots,
                };
                Ok(format!("Grid {}", if self.grid_dots { "on" } else { "off" }))
            }
            "done" => {
                self.route_done();
                Ok("Done".into())
            }
            "oops" => {
                self.router.back();
                Ok("Oops".into())
            }
            "cancel" => {
                self.router.cancel();
                Ok("Cancelled".into())
            }
            "add" if words.get(1).is_some_and(|w| w.eq_ignore_ascii_case("connect")) => {
                self.set_tool(Tool::Route);
                Ok("Add connect: click a pin, via or track to route from".into())
            }
            "measure" | "show" => {
                self.set_tool(Tool::Measure);
                Ok("Measure: click two points".into())
            }
            "select" | "idle" => {
                self.set_tool(Tool::Select);
                Ok("Select".into())
            }
            "undo" => {
                self.undo();
                Ok("Undo".into())
            }
            "help" | "?" => Ok("x X Y · ix D · iy D · ixy DX DY · zoom fit|in|out|center X Y · grid [on|off] · add connect · done · oops · cancel · measure · select · undo".into()),
            w => Err(format!("{w}: not a command (help lists them)")),
        }
    }

    /// The command line under the board, Allegro's console.
    pub(crate) fn command_line(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Command >")
                    .monospace()
                    .color(Color32::from_gray(200)),
            );
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.cmd.text)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(320.0)
                    .hint_text("x 100 200 · zoom fit · help"),
            );
            if r.has_focus() {
                let (up, down) = ui.input(|i| {
                    (
                        i.key_pressed(egui::Key::ArrowUp),
                        i.key_pressed(egui::Key::ArrowDown),
                    )
                });
                let h = &self.cmd.history;
                if up && self.cmd.back < h.len() {
                    self.cmd.back += 1;
                    self.cmd.text = h[h.len() - self.cmd.back].clone();
                }
                if down && self.cmd.back > 0 {
                    self.cmd.back -= 1;
                    self.cmd.text = if self.cmd.back == 0 {
                        String::new()
                    } else {
                        h[h.len() - self.cmd.back].clone()
                    };
                }
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let line = std::mem::take(&mut self.cmd.text);
                if !line.trim().is_empty() {
                    self.cmd.history.push(line.trim().to_string());
                    self.cmd.back = 0;
                    self.cmd.said = Some(match self.allegro_command(&line) {
                        Ok(s) => (s, false),
                        Err(e) => (e, true),
                    });
                }
                r.request_focus();
            }
            if let Some((s, err)) = &self.cmd.said {
                let c = if *err {
                    Color32::from_rgb(255, 110, 100)
                } else {
                    Color32::from_gray(170)
                };
                ui.label(RichText::new(s).monospace().color(c));
            }
        });
    }

    /// The Find panel: which kinds of object a click picks.
    pub(crate) fn find_pane(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Clicks on the board pick only what is ticked.")
                .weak()
                .small(),
        );
        let f = &mut self.find;
        let any = f.comps || f.pins || f.vias || f.clines || f.shapes;
        ui.horizontal(|ui| {
            if ui.button("All on").clicked() {
                *f = crate::scene::Find::default();
            }
            if ui.add_enabled(any, egui::Button::new("All off")).clicked() {
                *f = crate::scene::Find {
                    comps: false,
                    pins: false,
                    vias: false,
                    clines: false,
                    shapes: false,
                };
            }
        });
        ui.checkbox(&mut f.comps, "Comps")
            .on_hover_text("Parts, picked by their pads; dragging one moves it");
        ui.checkbox(&mut f.pins, "Pins")
            .on_hover_text("Pads alone: their net, when Comps is off");
        ui.checkbox(&mut f.vias, "Vias");
        ui.checkbox(&mut f.clines, "Clines")
            .on_hover_text("Tracks and arcs");
        ui.checkbox(&mut f.shapes, "Shapes")
            .on_hover_text("Copper pours and planes");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_take_the_board_units() {
        assert_eq!(parse_len("100", false), Some(100.0));
        assert!((parse_len("2.54", true).unwrap() - 100.0).abs() < 1e-3);
        assert_eq!(parse_len("1in", true), Some(1000.0));
        assert_eq!(parse_len("abc", false), None);
    }
}
