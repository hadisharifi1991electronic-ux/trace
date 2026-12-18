//! File > Run Script…: design by script. A script is plain text in
//! sections; each section's lines go to one of Trace's own script
//! languages, in order:
//!
//! - `[pcb]`: placement on the open board (the `trace arrange` plan
//!   commands: outline, from, put, move, clear, pack, chain, hug,
//!   unclash). `reference FILE` (a .PcbDoc or .tracepcb, relative to the
//!   script) gives `from` its board.
//! - `[sch]`: the open sheets (the `trace schedit` commands: dni, value,
//!   delete, copy, text, tidy, attach, redraw, title, box, row…).
//! - `[cmd]`: one command-line command a line (grid, zoom, color…).
//!
//! `#` starts a comment. Each section is one undo step.

use std::path::{Path, PathBuf};

use eframe::egui;

use crate::App;

#[derive(Default)]
pub struct ScriptWin {
    pub open: bool,
    pub text: String,
    pub path: Option<PathBuf>,
    pub log: Vec<(String, bool)>,
}

/// The sections of `text`, in order: (kind, first line number, lines).
/// Lines before any header go to `default`.
pub fn sections<'a>(text: &'a str, default: &'a str) -> Vec<(&'a str, usize, String)> {
    let mut out: Vec<(&str, usize, String)> = Vec::new();
    let mut kind = default;
    for (n, raw) in text.lines().enumerate() {
        let t = raw.trim();
        if let Some(k) = t.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            kind = match k.trim().to_ascii_lowercase().as_str() {
                "pcb" | "board" => "pcb",
                "sch" | "schematic" => "sch",
                "cmd" | "command" => "cmd",
                "update" | "update pcb" | "updatepcb" => "update",
                _ => "?",
            };
            out.push((kind, n + 1, String::new()));
            continue;
        }
        if out.is_empty() {
            out.push((kind, 1, String::new()));
        }
        let last = out.last_mut().unwrap();
        last.2.push_str(raw);
        last.2.push('\n');
    }
    out.retain(|s| {
        s.0 == "?"
            || s.0 == "update"
            || s.2
                .lines()
                .any(|l| !l.split('#').next().unwrap_or("").trim().is_empty())
    });
    out
}

fn read_board(path: &Path) -> Result<trace_core::Board, String> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    match ext.as_deref() {
        Some("pcbdoc") => trace_altium::read_pcbdoc(path).map_err(|e| e.to_string()),
        Some("tracepcb") => trace_core::file::load(path).map_err(|e| e.to_string()),
        _ => Err(format!(
            "{}: a reference is a .PcbDoc or .tracepcb",
            path.display()
        )),
    }
}

impl App {
    /// Runs the script in the window, section by section; stops at the
    /// first error.
    pub(crate) fn run_script(&mut self) {
        let text = self.script.text.clone();
        let dir = self
            .script
            .path
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let default = if self.scene.is_some() { "pcb" } else { "sch" };
        let mut log: Vec<(String, bool)> = Vec::new();
        for (kind, line, body) in sections(&text, default) {
            let r = match kind {
                "pcb" => self.script_pcb(&body, &dir),
                "sch" => self.schem.run_script(&body),
                "cmd" => {
                    let mut out = Vec::new();
                    let mut err = None;
                    for l in body.lines() {
                        let l = l.split('#').next().unwrap_or("").trim();
                        if l.is_empty() {
                            continue;
                        }
                        match self.allegro_command(l) {
                            Ok(s) => out.push(format!("{l}: {s}")),
                            Err(e) => {
                                err = Some(format!("{l}: {e}"));
                                break;
                            }
                        }
                    }
                    match err {
                        Some(e) => Err(e),
                        None => Ok(out),
                    }
                }
                "update" => self.script_update(),
                _ => Err("unknown section: use [pcb], [sch], [update] or [cmd]".into()),
            };
            match r {
                Ok(lines) => {
                    log.push((format!("[{kind}] from line {line}: done"), false));
                    log.extend(lines.into_iter().map(|l| (format!("  {l}"), false)));
                }
                Err(e) => {
                    log.push((format!("[{kind}] from line {line}: {e}"), true));
                    log.push((
                        "Stopped: the sections after this one did not run.".into(),
                        true,
                    ));
                    break;
                }
            }
        }
        if log.is_empty() {
            log.push(("Nothing to run.".into(), true));
        }
        self.script.log = log;
    }

    /// Update PCB from the sheets, as one undo step on the board.
    fn script_update(&mut self) -> Result<Vec<String>, String> {
        let scene = self.scene.as_ref().ok_or("Open a board first.")?;
        if self.schem.is_empty() {
            return Err("Open the sheets first.".into());
        }
        let (text, edits) = self
            .schem
            .update_for_script(scene, &self.fped.lib.footprints);
        if edits.is_empty() {
            return Ok(vec!["The board already matches the sheets.".into()]);
        }
        self.apply_edits("Updated the board from the schematic (script)", edits);
        if let Some(s) = &mut self.scene {
            s.from_sheets = true;
        }
        self.drc.invalidate();
        Ok(text)
    }

    /// A placement section on the open board, as one undo step.
    fn script_pcb(&mut self, body: &str, dir: &Path) -> Result<Vec<String>, String> {
        let scene = self.scene.as_ref().ok_or("Open a board first.")?;
        let old = scene.board.clone();
        let mut reference = None;
        let mut plan = String::new();
        for l in body.lines() {
            let t = l.split('#').next().unwrap_or("").trim();
            if let Some(f) = t.strip_prefix("reference ") {
                let p = Path::new(f.trim());
                let p = if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    dir.join(p)
                };
                reference = Some(read_board(&p)?);
                // Keep the line count so errors name the right line.
                plan.push('\n');
            } else {
                plan.push_str(l);
                plan.push('\n');
            }
        }
        let mut b = old.clone();
        let log = trace_core::arrange::run_with(&mut b, &plan, reference.as_ref(), true)?;
        use trace_core::edit::{Edit, Prims, Shapes};
        let mut edits = vec![Edit::Parts {
            before: Box::new(Prims::of(&old)),
            after: Box::new(Prims::of(&b)),
            area: None,
        }];
        // Vias are not in Prims: new ones appended by `via`/`route`, or
        // (after `unroute`) the whole list replaced.
        // (Via and Pour have no PartialEq: compared as JSON.)
        let (ov, nv) = (&old.geometry.vias, &b.geometry.vias);
        let (oj, nj): (Vec<_>, Vec<_>) = (ov.iter().map(js).collect(), nv.iter().map(js).collect());
        let prefix = nj.starts_with(&oj);
        if oj != nj {
            if !prefix {
                for (index, via) in ov.iter().enumerate().rev() {
                    edits.push(Edit::RemoveVia {
                        index,
                        via: via.clone(),
                    });
                }
            }
            let from = if prefix { ov.len() } else { 0 };
            for (index, via) in nv.iter().enumerate().skip(from) {
                edits.push(Edit::InsertVia {
                    index,
                    via: via.clone(),
                });
            }
        }
        if b.geometry.outline != old.geometry.outline
            || js(&b.geometry.pours) != js(&old.geometry.pours)
        {
            edits.push(Edit::Shapes {
                before: Box::new(Shapes::of(&old)),
                after: Box::new(Shapes::of(&b)),
                area: None,
            });
        }
        self.apply_edits("Script (board)", edits);
        Ok(log)
    }

    pub(crate) fn script_window(&mut self, ctx: &egui::Context) {
        if !self.script.open {
            return;
        }
        let mut open = true;
        let (mut run, mut load, mut save) = (false, false, false);
        egui::Window::new("Run script")
            .open(&mut open)
            .default_size([620.0, 520.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    load = ui.button("Open…").clicked();
                    save = ui.button("Save…").clicked();
                    run = ui
                        .button("▶ Run")
                        .on_hover_text("Run every section in order (Ctrl+Enter)")
                        .clicked();
                    if let Some(p) = &self.script.path {
                        ui.weak(p.display().to_string());
                    }
                });
                ui.weak(
                    "[pcb] placement: outline, from, put, move, pack, chain, hug, unclash (reference FILE for from); copper in mm: track NET LAYER W x y x y…, via NET x y, pour NET LAYER x y x y…, unroute NET, route [NET] · \
                     [sch] sheets: dni, value, delete, copy, text, tidy, attach, redraw, title, box, row; build in mil: newsheet, part REF SHEET X Y [r90] | R|C|L|D|REF|box 1:VIN:L,… VALUE, wire, label SHEET X Y | NET, net NET REF.PIN… · \
                     [update] Update PCB from the sheets · [cmd] command line: grid, zoom, color · # comments · each section is one undo step",
                );
                ui.separator();
                let h = (ui.available_height() - 140.0).max(120.0);
                egui::ScrollArea::vertical()
                    .id_salt("script_text")
                    .max_height(h)
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.script.text)
                                .code_editor()
                                .desired_rows(16)
                                .desired_width(f32::INFINITY),
                        );
                    });
                run |= ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("script_log")
                    .max_height(120.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for (l, bad) in &self.script.log {
                            if *bad {
                                ui.colored_label(egui::Color32::from_rgb(230, 90, 80), l);
                            } else {
                                ui.label(egui::RichText::new(l).monospace());
                            }
                        }
                    });
            });
        if !open {
            self.script.open = false;
        }
        if load {
            if let Some(p) = rfd::FileDialog::new()
                .add_filter("Trace script", &["tracescript", "plan", "txt"])
                .pick_file()
            {
                self.open_script(&p);
            }
        }
        if save {
            if let Some(p) = rfd::FileDialog::new()
                .add_filter("Trace script", &["tracescript"])
                .set_file_name("design.tracescript")
                .save_file()
            {
                match std::fs::write(&p, &self.script.text) {
                    Ok(()) => self.script.path = Some(p),
                    Err(e) => self.script.log = vec![(format!("Not saved: {e}"), true)],
                }
            }
        }
        if run {
            self.run_script();
        }
    }

    /// Opens a script file into the window.
    pub(crate) fn open_script(&mut self, p: &Path) {
        match std::fs::read_to_string(p) {
            Ok(t) => {
                self.script.text = t;
                self.script.path = Some(p.to_path_buf());
                self.script.log.clear();
                self.script.open = true;
            }
            Err(e) => self.script.log = vec![(format!("{}: {e}", p.display()), true)],
        }
    }
}

/// A value as JSON, to compare types without `PartialEq`.
fn js<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_split_in_order() {
        let s = sections(
            "outline 50 40\n[sch]\ndni R1 # gone\n\n[cmd]\ngrid 5\n[pcb]\n# only a note\n",
            "pcb",
        );
        let kinds: Vec<&str> = s.iter().map(|x| x.0).collect();
        assert_eq!(kinds, ["pcb", "sch", "cmd"]);
        assert_eq!(s[1].1, 2);
        assert!(s[1].2.contains("dni R1"));
        assert_eq!(sections("[foo]\nx\n", "pcb")[0].0, "?");
    }
}
