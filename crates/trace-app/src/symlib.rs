//! Schematic symbol libraries: the window that lists the symbols of the
//! open `.SchLib` files, with a preview, for placing one on a sheet.

use crate::canvas::View;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke};
use std::path::{Path, PathBuf};
use trace_core::footprint::Footprint;
use trace_core::stdparts;
use trace_core::{Drawing, LibSymbol, SchGeom, SymbolLib};

/// Where the list of opened libraries is kept between runs.
pub const STORE_KEY: &str = "symbol_libraries";

/// Whether `p` stands for the built-in library, which has no file.
fn is_own(p: &Path) -> bool {
    p.as_os_str() == stdparts::NAME
}

#[derive(Default)]
pub struct Libraries {
    pub open: bool,
    pub libs: Vec<(PathBuf, SymbolLib)>,
    /// Footprints of the open integrated libraries, by library.
    footprints: Vec<(PathBuf, Vec<Footprint>)>,
    /// Libraries to read the first time the window opens.
    pending: Vec<PathBuf>,
    filter: String,
    /// The picked symbol: (library, symbol).
    pick: Option<(usize, usize)>,
    note: Option<String>,
    /// A library and component to open in the symbol editor.
    pub edit_request: Option<(PathBuf, String)>,
}

impl Libraries {
    pub fn new(stored: Option<String>) -> Self {
        let own = PathBuf::from(stdparts::NAME);
        Libraries {
            libs: vec![(own.clone(), stdparts::symbols())],
            footprints: vec![(own, stdparts::footprints())],
            pending: stored
                .unwrap_or_default()
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(PathBuf::from)
                .collect(),
            ..Default::default()
        }
    }

    pub fn to_store(&self) -> String {
        self.libs
            .iter()
            .filter(|(p, _)| !is_own(p))
            .map(|(p, _)| p.display().to_string())
            .chain(self.pending.iter().map(|p| p.display().to_string()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Reads a library (`.SchLib`, or `.IntLib` with its footprints), or
    /// reads it again if it is open already.
    pub fn load(&mut self, path: &Path) -> Result<(), String> {
        let path = &crate::libfiles::whole(path);
        let int = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("intlib"));
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if matches!(ext.as_str(), "pcblib" | "tracelib" | "kicad_mod" | "pretty") {
            // Footprints only: the symbols' footprint names find them.
            let fl = crate::libfiles::footprints(path)?;
            let n = fl.footprints.len();
            self.footprints.retain(|(p, _)| p != path);
            self.footprints.push((path.to_path_buf(), fl.footprints));
            self.note = Some(format!("{n} footprints from {}", path.display()));
            return Ok(());
        }
        let lib = if ext == "schdoc" || ext == "prjpcb" {
            sheet_library(path)?
        } else if int {
            let il = trace_altium::read_intlib(path).map_err(|e| e.to_string())?;
            self.footprints.retain(|(p, _)| p != path);
            if !il.footprints.footprints.is_empty() {
                self.footprints
                    .push((path.to_path_buf(), il.footprints.footprints));
            }
            il.symbols
        } else if ext.starts_with("kicad") {
            crate::libfiles::symbols(path)?.symbol_lib()
        } else {
            trace_altium::read_schlib(path).map_err(|e| e.to_string())?
        };
        match self.libs.iter().position(|(p, _)| p == path) {
            Some(i) => self.libs[i].1 = lib,
            None => self.libs.push((path.to_path_buf(), lib)),
        }
        Ok(())
    }

    /// Reads the libraries an Altium project lists, quietly.
    pub fn load_quietly(&mut self, paths: &[PathBuf]) {
        for p in paths {
            if p.exists() && !self.libs.iter().any(|(q, _)| q == p) {
                let _ = self.load(p);
            }
        }
    }

    /// Whether an open integrated library brought footprints.
    pub fn has_footprints(&self) -> bool {
        !self.footprints.is_empty()
    }

    /// The footprints of the open integrated libraries.
    pub fn footprints(&self) -> impl Iterator<Item = &Footprint> {
        self.footprints.iter().flat_map(|(_, f)| f)
    }

    /// The same by library, each with its name.
    pub fn footprint_groups(&self) -> impl Iterator<Item = (String, &Vec<Footprint>)> {
        self.footprints.iter().map(|(p, f)| {
            let name = p.file_name().unwrap_or(p.as_os_str());
            (name.to_string_lossy().into_owned(), f)
        })
    }

    pub fn symbol(&self, at: (usize, usize)) -> Option<&LibSymbol> {
        self.libs.get(at.0)?.1.symbols.get(at.1)
    }

    /// The window; returns the symbol to place, when Place is pressed.
    pub fn window(&mut self, ctx: &egui::Context) -> Option<(usize, usize)> {
        if !self.open {
            return None;
        }
        if !self.pending.is_empty() {
            for p in std::mem::take(&mut self.pending) {
                if p.exists() {
                    let _ = self.load(&p);
                }
            }
        }
        let mut open = self.open;
        let mut place = None;
        egui::Window::new("Place symbol")
            .open(&mut open)
            .default_size([560.0, 420.0])
            .resizable(true)
            .show(ctx, |ui| place = self.contents(ui));
        self.open = open && place.is_none();
        place
    }

    fn contents(&mut self, ui: &mut egui::Ui) -> Option<(usize, usize)> {
        let mut place = None;
        ui.horizontal(|ui| {
            if ui
                .button("Open library…")
                .on_hover_text(
                    "Add Altium components: a schematic library (.SchLib), integrated library (.IntLib), footprint library (.PcbLib), or the parts used on Altium sheets (.SchDoc, .PrjPcb). Or KiCad's symbols (.kicad_sym) and footprints (any .kicad_mod of a .pretty folder opens them all)",
                )
                .clicked()
            {
                if let Some(paths) = rfd::FileDialog::new()
                    .add_filter(
                        "Symbol libraries",
                        &[
                            "SchLib", "schlib", "IntLib", "intlib", "PcbLib", "pcblib", "SchDoc",
                            "schdoc", "PrjPcb", "prjpcb", "tracelib", "kicad_sym", "kicad_mod",
                        ],
                    )
                    .pick_files()
                {
                    for p in paths {
                        if let Err(e) = self.load(&p) {
                            self.note = Some(format!("Could not read {}: {e}", p.display()));
                        }
                    }
                }
            }
            ui.label("Find");
            ui.add(egui::TextEdit::singleline(&mut self.filter).desired_width(160.0));
        });
        if let Some(n) = &self.note {
            ui.label(RichText::new(n).weak().small());
        }
        if self.libs.is_empty() {
            ui.label(
                RichText::new(
                    "No libraries yet. Open a .SchLib, .IntLib, .PcbLib or .kicad_sym, or an Altium .SchDoc/.PrjPcb to place the parts it uses; the libraries of an Altium project open by themselves.",
                )
                .weak(),
            );
            return None;
        }
        let want = self.filter.trim().to_ascii_lowercase();
        let mut close_lib = None;
        ui.columns(2, |cols| {
            egui::ScrollArea::vertical()
                .id_salt("symbols")
                .auto_shrink([false, false])
                .show(&mut cols[0], |ui| {
                    for (li, (path, lib)) in self.libs.iter().enumerate() {
                        let head = egui::CollapsingHeader::new(
                            RichText::new(format!("{} ({})", lib.name, lib.symbols.len())).strong(),
                        )
                        .id_salt(path)
                        .default_open(true);
                        let r = head.show(ui, |ui| {
                            for (si, s) in lib.symbols.iter().enumerate() {
                                let title = s.title();
                                if !want.is_empty()
                                    && !title.to_ascii_lowercase().contains(&want)
                                    && !s.symbol.description.to_ascii_lowercase().contains(&want)
                                {
                                    continue;
                                }
                                let r = ui
                                    .selectable_label(self.pick == Some((li, si)), title)
                                    .on_hover_text(&s.symbol.description);
                                if r.clicked() {
                                    self.pick = Some((li, si));
                                }
                                if r.double_clicked() {
                                    place = Some((li, si));
                                }
                            }
                        });
                        if !is_own(path) {
                            r.header_response.context_menu(|ui| {
                                if ui.button("Close library").clicked() {
                                    close_lib = Some(li);
                                    ui.close_menu();
                                }
                            });
                        }
                    }
                });
            let ui = &mut cols[1];
            match self.pick.and_then(|p| self.symbol(p)) {
                Some(s) => {
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 220.0),
                        Sense::hover(),
                    );
                    paint_preview(ui.painter_at(rect), rect, &s.drawing);
                    ui.label(RichText::new(s.title()).strong());
                    if !s.symbol.description.is_empty() {
                        ui.label(RichText::new(&s.symbol.description).weak().small());
                    }
                    ui.label(format!(
                        "{} pins · footprint {}",
                        s.drawing.pins.len(),
                        if s.symbol.footprint.is_empty() {
                            "none"
                        } else {
                            &s.symbol.footprint
                        }
                    ));
                    if ui
                        .button("Place")
                        .on_hover_text("The symbol follows the pointer: click to drop it, Space turns it, Esc cancels")
                        .clicked()
                    {
                        place = self.pick;
                    }
                    let li = self.pick.map(|p| p.0).unwrap_or(0);
                    let path = self.libs.get(li).map(|l| l.0.clone());
                    let schlib = path.as_ref().is_some_and(|p| {
                        p.extension().is_some_and(|e| e.eq_ignore_ascii_case("schlib"))
                    });
                    if ui
                        .add_enabled(schlib, egui::Button::new("Edit…"))
                        .on_hover_text("Open this symbol in the symbol editor (.SchLib only)")
                        .clicked()
                    {
                        if let Some(p) = path {
                            self.edit_request = Some((p, s.name.clone()));
                        }
                    }
                }
                None => {
                    ui.label(RichText::new("Pick a symbol to see it.").weak());
                }
            }
        });
        if let Some(li) = close_lib {
            let (path, _) = self.libs.remove(li);
            self.footprints.retain(|(p, _)| p != &path);
            self.pick = None;
        }
        place
    }
}

/// The parts used on Altium sheets (a .SchDoc, or every sheet of a
/// .PrjPcb) as a library: one entry per library reference and unit, drawn
/// as on the sheet, with its footprint and description.
pub fn sheet_library(path: &Path) -> Result<SymbolLib, String> {
    let sheets: Vec<PathBuf> = if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("prjpcb"))
    {
        let dir = path.parent().unwrap_or(Path::new("."));
        let text = std::fs::read(path).map_err(|e| e.to_string())?;
        String::from_utf8_lossy(&text)
            .lines()
            .filter_map(|l| l.trim().strip_prefix("DocumentPath="))
            .map(|d| dir.join(d.replace('\\', "/")))
            .filter(|p| {
                p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("schdoc"))
            })
            .collect()
    } else {
        vec![path.to_path_buf()]
    };
    let mut out = SymbolLib {
        name: path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        symbols: Vec::new(),
    };
    let mut seen = std::collections::HashSet::new();
    for sp in sheets {
        let Ok(sheet) = trace_altium::read_schdoc(&sp) else {
            continue;
        };
        let d = &sheet.drawing;
        for (i, q) in d.parts.iter().enumerate() {
            let Some(sym) = sheet.symbols.get(q.symbol) else {
                continue;
            };
            let name = if sym.library_ref.is_empty() {
                q.designator.clone()
            } else {
                sym.library_ref.clone()
            };
            if !seen.insert((name.clone(), q.gate)) {
                continue;
            }
            let units = d
                .parts
                .iter()
                .filter(|o| o.designator == q.designator)
                .map(|o| o.gate)
                .max()
                .unwrap_or(0);
            let o = q.min;
            let sh = |p: [f64; 2]| [p[0] - o[0], p[1] - o[1]];
            let me = Some(i as u32);
            let mut g = Drawing::default();
            g.parts.push(trace_core::schematic::SchPart {
                designator: q.designator.clone(),
                symbol: 0,
                min: [0.0, 0.0],
                max: sh(q.max),
                gate: q.gate,
            });
            let xf = trace_core::sch_edit::Xf::Shift([-o[0], -o[1]]);
            for s in d.shapes.iter().filter(|s| s.part == me) {
                let mut s = s.clone();
                xf.geom(&mut s.geom);
                s.part = Some(0);
                g.shapes.push(s);
            }
            for t in d.texts.iter().filter(|t| t.part == me) {
                let mut t = t.clone();
                t.at = sh(t.at);
                t.part = Some(0);
                g.texts.push(t);
            }
            for p in d.pins.iter().filter(|p| p.part == i as u32) {
                let mut p = p.clone();
                p.at = sh(p.at);
                p.base = sh(p.base);
                p.part = 0;
                g.pins.push(p);
            }
            let mut symbol = sym.clone();
            let prefix: String = q
                .designator
                .chars()
                .take_while(|c| c.is_ascii_alphabetic())
                .collect();
            symbol.designator = format!("{prefix}?");
            out.symbols.push(LibSymbol {
                name,
                part: q.gate.max(1),
                parts: units.max(1),
                symbol,
                drawing: g,
            });
        }
    }
    if out.symbols.is_empty() {
        return Err("no parts found on the sheets".into());
    }
    out.symbols
        .sort_by(|a, b| a.name.cmp(&b.name).then(a.part.cmp(&b.part)));
    Ok(out)
}

/// Draws a symbol's graphics fitted into `rect`.
pub fn paint_preview(painter: egui::Painter, rect: Rect, d: &Drawing) {
    painter.rect_filled(rect, 4.0, Color32::from_rgb(255, 252, 240));
    let Some(q) = d.parts.first() else { return };
    let mut b = [q.min[0], q.min[1], q.max[0], q.max[1]];
    for t in &d.texts {
        b = [
            b[0].min(t.at[0]),
            b[1].min(t.at[1]),
            b[2].max(t.at[0]),
            b[3].max(t.at[1]),
        ];
    }
    let mut view = View {
        rect,
        ..Default::default()
    };
    view.fit_rect(
        [
            b[0] as f32 - 60.0,
            b[1] as f32 - 60.0,
            b[2] as f32 + 60.0,
            b[3] as f32 + 60.0,
        ],
        0.9,
    );
    paint_drawing(&painter, &view, d);
}

/// Draws a drawing's shapes and texts through `view`.
pub fn paint_drawing(painter: &egui::Painter, view: &View, d: &Drawing) {
    let to = |p: &[f64; 2]| view.to_screen(p[0] as f32, p[1] as f32);
    let px = |w: f64| ((w as f32) * view.scale).max(1.0);
    let rgb = |c: [u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
    let mut shapes = Vec::new();
    for sh in &d.shapes {
        let stroke = sh
            .stroke
            .map(|c| Stroke::new(px(sh.width), rgb(c)))
            .unwrap_or(Stroke::NONE);
        let fill = sh.fill.map(rgb);
        match &sh.geom {
            SchGeom::Line(v) => shapes.push(Shape::line(v.iter().map(to).collect(), stroke)),
            SchGeom::Poly(v) => {
                let pts: Vec<Pos2> = v.iter().map(to).collect();
                if let Some(f) = fill {
                    let mut mesh = egui::epaint::Mesh::default();
                    for &p in &pts {
                        mesh.colored_vertex(p, f);
                    }
                    for t in crate::schview::triangulate(&pts) {
                        mesh.add_triangle(t[0] as u32, t[1] as u32, t[2] as u32);
                    }
                    shapes.push(Shape::mesh(mesh));
                }
                shapes.push(Shape::closed_line(pts, stroke));
            }
            SchGeom::Rect { min, max, .. } => {
                let r = Rect::from_two_pos(to(min), to(max));
                if let Some(f) = fill {
                    shapes.push(Shape::rect_filled(r, 0.0, f));
                }
                shapes.push(Shape::rect_stroke(r, 0.0, stroke));
            }
            SchGeom::Arc { c, r, start, end } => {
                let n = 32;
                let pts: Vec<Pos2> = (0..=n)
                    .map(|i| {
                        let a = (start + (end - start) * i as f64 / n as f64).to_radians();
                        to(&[c[0] + r[0] * a.cos(), c[1] + r[1] * a.sin()])
                    })
                    .collect();
                shapes.push(Shape::line(pts, stroke));
            }
        }
    }
    for t in &d.texts {
        let size = t.size as f32 * view.scale;
        if size < 3.0 {
            continue;
        }
        let galley = painter.layout_no_wrap(
            t.text.clone(),
            FontId::proportional(size * 0.92),
            rgb(t.color),
        );
        let (w, h) = (galley.size().x, galley.size().y);
        let fx = [0.0, 0.5, 1.0][(t.just % 3) as usize];
        let fy = [1.0, 0.5, 0.0][(t.just / 3).min(2) as usize];
        let (ox, oy) = (-w * fx, -h * fy);
        let angle = -(t.rot as f32) * std::f32::consts::FRAC_PI_2;
        let (s, c) = angle.sin_cos();
        let pos = to(&t.at) + egui::vec2(ox * c - oy * s, ox * s + oy * c);
        shapes.push(Shape::Text(
            egui::epaint::TextShape::new(pos, galley, rgb(t.color)).with_angle(angle),
        ));
    }
    painter.extend(shapes);
}

#[cfg(test)]
mod tests {
    #[test]
    fn parts_on_altium_sheets_become_a_library() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../sdr-card-final/Imported SDR_Card/SDR_Card.PrjPcb");
        if !p.exists() {
            return; // the private design is not here
        }
        let lib = super::sheet_library(&p).unwrap();
        assert!(lib.symbols.len() > 50, "{}", lib.symbols.len());
        let s = lib
            .symbols
            .iter()
            .find(|s| s.name.contains("TPS62913"))
            .unwrap();
        assert_eq!(s.drawing.parts.len(), 1);
        assert!(s.drawing.pins.len() >= 10);
        assert!(s.symbol.designator.ends_with('?'));
    }
}
