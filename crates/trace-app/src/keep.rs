//! Keeping work: Save (Ctrl+S), the question before edits would be lost
//! (closing, or opening another file over them), and copies of unsaved
//! work made every minute, offered again after a crash.

use crate::scene::Scene;
use crate::App;
use eframe::egui::{self, RichText};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant, SystemTime};

/// Something open that can hold unsaved edits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Doc {
    Board,
    Sheets,
    Symbols,
    Footprints,
}

impl Doc {
    /// The kept copy's file name.
    fn file(self) -> &'static str {
        match self {
            Doc::Board => "board.tracepcb",
            Doc::Sheets => "sheets.tracesch",
            Doc::Footprints => "footprints.tracelib",
            Doc::Symbols => "",
        }
    }

    fn what(self) -> &'static str {
        match self {
            Doc::Board => "Board",
            Doc::Sheets => "Schematic",
            Doc::Symbols => "Symbol library",
            Doc::Footprints => "Footprint library",
        }
    }
}

/// What waits for the answer about unsaved edits.
#[derive(Clone, Debug)]
pub enum Leave {
    Close,
    Open(Vec<PathBuf>),
    /// Several Gerber and drill files, as one board.
    Files(Vec<PathBuf>),
    /// A new document in its place.
    New(crate::newdoc::New),
}

/// Where a kept copy came from.
#[derive(serde::Serialize, serde::Deserialize, Default, Clone)]
struct Origin {
    path: Option<PathBuf>,
    /// The file it saves to.
    file: Option<PathBuf>,
    /// The sheets' own files.
    sheets: Vec<PathBuf>,
}

/// A copy left by a session that ended without closing.
struct Found {
    doc: Doc,
    copy: PathBuf,
    origin: Origin,
    age: Duration,
}

pub struct Keeper {
    root: Option<PathBuf>,
    /// This session's folder and its lock, made at the first copy.
    dir: Option<(PathBuf, std::fs::File)>,
    last: Instant,
    every: Duration,
    /// The board edit count, and the sheets' and footprints' hashes, last
    /// written; `None` with no copy.
    board: Option<u64>,
    sheets: Option<u64>,
    fps: Option<u64>,
    /// Changes to constraints and impedance settings seen so far.
    settings: u64,
    job: Option<Receiver<Done>>,
    found: Vec<Found>,
}

/// What a round of copying wrote: a document and its hash, or why not.
type Done = Vec<(Doc, Result<u64, String>)>;

impl Default for Keeper {
    fn default() -> Self {
        let root = eframe::storage_dir("Trace").map(|d| d.join("recovery"));
        let secs = std::env::var("TRACE_KEEP_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(60);
        Keeper {
            found: root.as_deref().map(left_over).unwrap_or_default(),
            root,
            dir: None,
            last: Instant::now(),
            every: Duration::from_secs(secs),
            board: None,
            sheets: None,
            fps: None,
            settings: 0,
            job: None,
        }
    }
}

/// The copies in `root` whose session is gone: its lock is free.
fn left_over(root: &Path) -> Vec<Found> {
    let mut out = Vec::new();
    let Ok(dirs) = std::fs::read_dir(root) else {
        return out;
    };
    for d in dirs.flatten().map(|d| d.path()) {
        let Ok(lock) = std::fs::File::open(d.join("lock")) else {
            continue;
        };
        if lock.try_lock().is_err() {
            continue;
        }
        let mut any = false;
        for doc in [Doc::Board, Doc::Sheets, Doc::Footprints] {
            let copy = d.join(doc.file());
            let Ok(meta) = copy.metadata() else { continue };
            any = true;
            let origin = std::fs::read(origin_of(&copy))
                .ok()
                .and_then(|t| serde_json::from_slice(&t).ok())
                .unwrap_or_default();
            let age = (meta.modified().ok())
                .and_then(|t| SystemTime::now().duration_since(t).ok())
                .unwrap_or_default();
            out.push(Found {
                doc,
                copy,
                origin,
                age,
            });
        }
        drop(lock);
        if !any {
            tidy(&d);
        }
    }
    out.sort_by_key(|f| f.age);
    out
}

fn origin_of(copy: &Path) -> PathBuf {
    copy.with_extension("json")
}

/// Removes a copy and the note of where it came from.
fn forget(copy: &Path) {
    let _ = std::fs::remove_file(copy);
    let _ = std::fs::remove_file(origin_of(copy));
}

/// Removes a session's folder once it holds no copy.
fn tidy(dir: &Path) {
    let _ = std::fs::remove_file(dir.join("lock"));
    let _ = std::fs::remove_dir(dir);
}

fn ago(d: Duration) -> String {
    let m = d.as_secs() / 60;
    let n = |n: u64, w: &str| format!("{n} {w}{} ago", if n == 1 { "" } else { "s" });
    match m {
        0 => "less than a minute ago".into(),
        1..=59 => n(m, "minute"),
        60..=1439 => n(m / 60, "hour"),
        _ => n(m / 1440, "day"),
    }
}

fn hash(b: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

/// Writes a copy, its origin first, unless it is the same as the last one.
fn write(copy: &Path, origin: &Origin, text: &[u8], was: Option<u64>) -> Result<u64, String> {
    let h = hash(text);
    if was != Some(h) {
        // Whole paths: the next session may start in another folder.
        let full = |p: &PathBuf| std::path::absolute(p).unwrap_or_else(|_| p.clone());
        let origin = Origin {
            path: origin.path.as_ref().map(full),
            file: origin.file.as_ref().map(full),
            sheets: origin.sheets.iter().map(full).collect(),
        };
        let o = serde_json::to_vec(&origin).map_err(|e| e.to_string())?;
        trace_core::file::write_whole(&origin_of(copy), &o)?;
        trace_core::file::write_whole(copy, text)?;
    }
    Ok(h)
}

impl Keeper {
    /// This session's folder, made and locked when first needed.
    fn folder(&mut self) -> Option<PathBuf> {
        if self.dir.is_none() {
            let t = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .ok()?;
            let root = self.root.as_ref()?;
            std::fs::create_dir_all(root).ok()?;
            let (t, pid) = (t.as_millis(), std::process::id());
            let dir = (0..100)
                .map(|n| root.join(format!("{t}-{pid}-{n}")))
                .find(|d| std::fs::create_dir(d).is_ok())?;
            let lock = std::fs::File::create(dir.join("lock")).ok()?;
            lock.try_lock().ok()?;
            self.dir = Some((dir, lock));
        }
        self.dir.as_ref().map(|d| d.0.clone())
    }

    fn slot(&mut self, doc: Doc) -> &mut Option<u64> {
        match doc {
            Doc::Board => &mut self.board,
            Doc::Sheets => &mut self.sheets,
            _ => &mut self.fps,
        }
    }

    /// The session closes properly: its copies go.
    pub fn end(&mut self) {
        if let Some(rx) = self.job.take() {
            let _ = rx.recv_timeout(Duration::from_secs(10));
        }
        if let Some((dir, lock)) = self.dir.take() {
            for doc in [Doc::Board, Doc::Sheets, Doc::Footprints] {
                forget(&dir.join(doc.file()));
            }
            drop(lock);
            tidy(&dir);
        }
    }
}

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn ext(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

impl App {
    /// The board's name: the file it is saved in, else the one it was
    /// read from.
    pub(crate) fn board_name(&self) -> Option<String> {
        let s = self.scene.as_ref()?;
        Some(name_of(self.board_file.as_ref().unwrap_or(&s.path)))
    }

    /// Saves the board in its Trace file; asks for one the first time. The
    /// design file it was read from is never written.
    pub(crate) fn save_board(&mut self) -> bool {
        match self.board_file.clone() {
            Some(p) => self.save_board_to(p),
            None => self.save_as(),
        }
    }

    pub(crate) fn save_as(&mut self) -> bool {
        let Some(scene) = &self.scene else {
            return false;
        };
        let stem = scene
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "board".into());
        let mut ask = rfd::FileDialog::new()
            .add_filter("Trace board", &[trace_core::file::EXTENSION])
            .set_file_name(format!("{stem}.{}", trace_core::file::EXTENSION));
        let at = self.board_file.as_ref().unwrap_or(&scene.path);
        if let Some(d) = at.parent().filter(|d| d.is_dir()) {
            ask = ask.set_directory(d);
        }
        match ask.save_file() {
            Some(p) => self.save_board_to(p),
            None => false,
        }
    }

    /// Puts the constraints and impedance settings in the board, so its
    /// file has them on another computer too.
    fn stamp(&mut self) {
        if let Some(s) = &mut self.scene {
            s.board.constraints = self.cm.kept();
            s.board.impedance = self.imp.kept();
        }
    }

    fn save_board_to(&mut self, path: PathBuf) -> bool {
        self.stamp();
        let Some(scene) = &self.scene else {
            return false;
        };
        let result = trace_core::file::save(&scene.board, &path);
        let ok = result.is_ok();
        self.message = Some(match result {
            Ok(()) => (format!("Saved {}", path.display()), false),
            Err(e) => (format!("Could not save: {e}"), true),
        });
        if ok {
            // Constraints and stack-up settings are kept by file name.
            let key = path.display().to_string();
            self.cm.also_for(key.clone());
            self.imp.also_for(key);
            self.recent.retain(|p| p != &path);
            self.recent.insert(0, path.clone());
            self.recent.truncate(8);
            self.board_file = Some(path);
            self.dirty = false;
        }
        ok
    }

    /// Everything open with unsaved edits.
    fn unsaved(&self) -> Vec<(Doc, String)> {
        let mut out = Vec::new();
        if self.dirty {
            out.push((Doc::Board, self.board_name().unwrap_or_default()));
        }
        if self.schem.dirty {
            let name = self.schem.save_path().map(|p| name_of(&p));
            out.push((Doc::Sheets, name.unwrap_or_default()));
        }
        if self.schem.symedit.dirty {
            out.push((Doc::Symbols, self.schem.symedit.name()));
        }
        if self.fped.dirty {
            out.push((Doc::Footprints, self.fped.source.clone()));
        }
        out
    }

    fn save_doc(&mut self, d: Doc) -> bool {
        match d {
            Doc::Board => self.save_board(),
            Doc::Sheets => {
                let r = self.schem.save();
                if let Err(e) = &r {
                    self.message = Some((format!("Could not save the schematic: {e}"), true));
                }
                r.is_ok()
            }
            Doc::Symbols => self.schem.symedit.save(false).is_some(),
            Doc::Footprints => {
                if let Some(crate::fpview::Pick::Message(m, true)) = self.fped.save(false) {
                    self.message = Some((m, true));
                }
                !self.fped.dirty
            }
        }
    }

    /// Whether opening `path` takes the place of something unsaved.
    fn replaces_unsaved(&self, path: &Path) -> bool {
        let u: Vec<Doc> = self.unsaved().into_iter().map(|u| u.0).collect();
        if u.is_empty() {
            return false;
        }
        let sheets = u.contains(&Doc::Sheets) || u.contains(&Doc::Symbols);
        match ext(path).as_str() {
            "pcblib" | "tracelib" | "intlib" | "kicad_mod" | "pretty" => {
                u.contains(&Doc::Footprints)
            }
            "schlib" | "kicad_sym" | "kicad_symdir" => u.contains(&Doc::Symbols),
            "schdoc" | "tracesch" => sheets,
            "prjpcb" | "kicad_sch" => {
                sheets
                    || (u.contains(&Doc::Board)
                        && crate::schview::project_boards(path)
                            .iter()
                            .any(|b| b.exists()))
            }
            _ => {
                let prj = crate::schview::find_project(path);
                u.contains(&Doc::Board) || (sheets && prj.is_some() && prj != self.schem.project)
            }
        }
    }

    /// Asks first when opening `path` would lose edits. True when it asks.
    pub(crate) fn hold_open(&mut self, path: &Path) -> bool {
        if std::mem::take(&mut self.let_open) {
            return false;
        }
        // One waiting already: the rest of what was opened with it waits too.
        if let Some(Leave::Open(v)) = &mut self.leaving {
            v.push(path.to_path_buf());
            return true;
        }
        if !self.replaces_unsaved(path) {
            return false;
        }
        self.leaving = Some(Leave::Open(vec![path.to_path_buf()]));
        true
    }

    fn go_on(&mut self, leave: Leave, ctx: &egui::Context) {
        match leave {
            Leave::Close => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Leave::Open(paths) => {
                for p in paths {
                    self.let_open = true;
                    self.open(p);
                    self.let_open = false;
                }
            }
            Leave::Files(paths) => {
                self.let_open = true;
                self.open_files(paths);
                self.let_open = false;
            }
            Leave::New(what) => {
                self.let_open = true;
                self.new_doc(what);
                self.let_open = false;
            }
        }
    }

    /// The question before edits are lost, and what a crash left.
    pub(crate) fn keep_windows(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && !self.unsaved().is_empty()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.leaving = Some(Leave::Close);
        }
        if let Some(leave) = self.leaving.clone() {
            self.leave_window(ctx, leave);
        }
        if !self.keeper.found.is_empty() {
            self.found_window(ctx);
        }
    }

    fn leave_window(&mut self, ctx: &egui::Context, leave: Leave) {
        let mut list = self.unsaved();
        // A new document only takes the place of its own kind.
        match &leave {
            Leave::New(crate::newdoc::New::Board(_)) => list.retain(|d| d.0 == Doc::Board),
            Leave::New(_) => list.retain(|d| d.0 == Doc::Sheets),
            _ => {}
        }
        if list.is_empty() {
            self.leaving = None;
            self.go_on(leave, ctx);
            return;
        }
        let closing = matches!(leave, Leave::Close);
        let (mut save, mut drop, mut cancel) = (false, false, false);
        egui::Window::new("Unsaved changes")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(if closing {
                    "These have edits that are not saved:"
                } else {
                    "This replaces what is open. Not saved yet:"
                });
                for (d, name) in &list {
                    ui.label(RichText::new(format!("{}  {name}", d.what())).strong());
                }
                ui.label(RichText::new("Altium and Allegro files are never written over: a board saves as a Trace board.").weak());
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    save = ui.button("Save").clicked();
                    let without = if closing {
                        "Close without saving"
                    } else {
                        "Go on without saving"
                    };
                    drop = ui.button(without).clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        cancel |= ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if save {
            self.leaving = None;
            if list.iter().all(|(d, _)| self.save_doc(*d)) {
                self.go_on(leave, ctx);
            }
        } else if drop {
            self.leaving = None;
            self.go_on(leave, ctx);
        } else if cancel {
            self.leaving = None;
        }
    }

    fn found_window(&mut self, ctx: &egui::Context) {
        let mut act: Option<(usize, bool)> = None;
        let mut later = false;
        let busy = |d: Doc| match d {
            Doc::Board => self.dirty,
            Doc::Sheets => self.schem.dirty || self.schem.symedit.dirty,
            _ => self.fped.dirty,
        };
        egui::Window::new("Work from last time")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label("Trace ended without closing. These edits were not saved:");
                egui::Grid::new("found").num_columns(4).show(ui, |ui| {
                    for (i, f) in self.keeper.found.iter().enumerate() {
                        let from = (f.origin.file.as_ref()).or(f.origin.path.as_ref());
                        let name = from.map_or_else(|| "not named".into(), |p| name_of(p));
                        let r = ui.label(RichText::new(name).strong());
                        if let Some(p) = from {
                            r.on_hover_text(p.display().to_string());
                        }
                        ui.label(format!("{}, {}", f.doc.what(), ago(f.age)));
                        let open = ui.add_enabled(!busy(f.doc), egui::Button::new("Open"));
                        if open
                            .on_disabled_hover_text("Save what is open in its place first.")
                            .clicked()
                        {
                            act = Some((i, true));
                        }
                        if ui.button("Delete").clicked() {
                            act = Some((i, false));
                        }
                        ui.end_row();
                    }
                });
                ui.add_space(4.0);
                later = ui
                    .button("Later")
                    .on_hover_text("They are offered again next time.")
                    .clicked();
            });
        if later {
            self.keeper.found.clear();
        }
        let Some((i, open)) = act else { return };
        if open {
            if let Err(e) = self.open_found(i) {
                self.message = Some((format!("Could not open the kept copy: {e}"), true));
                return;
            }
        }
        // Opened copies are kept again in this session's folder first.
        let f = self.keeper.found.remove(i);
        forget(&f.copy);
        if let Some(d) = f.copy.parent() {
            if !self.keeper.found.iter().any(|o| o.copy.parent() == Some(d)) {
                tidy(d);
            }
        }
    }

    /// Opens a kept copy as the unsaved document it was.
    fn open_found(&mut self, i: usize) -> Result<(), String> {
        let f = &self.keeper.found[i];
        let (doc, copy, origin) = (f.doc, f.copy.clone(), f.origin.clone());
        let dir = self.keeper.folder().ok_or("no folder for the copy")?;
        let mine = dir.join(doc.file());
        match doc {
            Doc::Board => {
                let board = trace_core::file::load(&copy)?;
                let path = origin.path.clone().unwrap_or_else(|| copy.clone());
                self.take_scene(Scene::from_board(path, board));
                self.board_file = origin.file.clone();
                self.go_board();
                self.dirty = true;
            }
            Doc::Sheets => {
                self.schem.open_saved(&copy, origin.path.clone())?;
                self.schem.kept(origin.file.clone(), origin.sheets.clone());
                self.go_schematic();
            }
            _ => {
                self.fped.open_file(&copy)?;
                self.fped.kept(origin.file.clone());
                self.studio.home = false;
                self.mode_fp = true;
                self.mode3d = false;
            }
        }
        std::fs::copy(&copy, &mine).map_err(|e| e.to_string())?;
        let _ = std::fs::copy(origin_of(&copy), origin_of(&mine));
        *self.keeper.slot(doc) = Some(u64::MAX);
        self.message = Some((
            "Opened the work from last time. It is not saved yet: Ctrl+S saves it.".into(),
            false,
        ));
        Ok(())
    }

    /// Copies unsaved work, on a thread, once a minute; drops the copies
    /// of what has been saved.
    pub(crate) fn keep_tick(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.keeper.job {
            match rx.try_recv() {
                Ok(done) => {
                    self.keeper.job = None;
                    for (doc, r) in done {
                        match r {
                            Ok(h) => *self.keeper.slot(doc) = Some(h),
                            Err(e) => {
                                self.message = Some((
                                    format!("Could not keep a copy of unsaved work: {e}"),
                                    true,
                                ))
                            }
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.keeper.job = None,
            }
        }
        // Constraints of a Trace board are part of its file.
        let edits = self.cm.edits + self.imp.edits;
        if std::mem::replace(&mut self.keeper.settings, edits) != edits && self.board_file.is_some()
        {
            self.dirty = true;
            self.keeper.board = self.keeper.board.map(|_| u64::MAX);
        }
        let edited = [
            (Doc::Board, self.dirty),
            (Doc::Sheets, self.schem.dirty),
            (Doc::Footprints, self.fped.dirty),
        ];
        for (doc, on) in edited {
            if !on && self.keeper.slot(doc).take().is_some() {
                if let Some((dir, _)) = &self.keeper.dir {
                    forget(&dir.join(doc.file()));
                }
            }
        }
        if !edited.iter().any(|e| e.1) {
            return;
        }
        let wait = self.keeper.every.saturating_sub(self.keeper.last.elapsed());
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
            return;
        }
        // Not in the middle of a drag.
        if ctx.input(|i| i.pointer.any_down()) {
            ctx.request_repaint_after(Duration::from_secs(1));
            return;
        }
        self.keeper.last = Instant::now();
        ctx.request_repaint_after(self.keeper.every);
        let Some(dir) = self.keeper.folder() else {
            return;
        };
        if self.dirty {
            self.stamp();
        }
        type Work = Box<dyn FnOnce() -> Result<u64, String> + Send>;
        let mut work: Vec<(Doc, Work)> = Vec::new();
        if let (true, Some(scene)) = (self.dirty, &self.scene) {
            let gen = self.generation;
            if self.keeper.board != Some(gen) {
                let origin = Origin {
                    path: Some(scene.path.clone()),
                    file: self.board_file.clone(),
                    sheets: Vec::new(),
                };
                let (board, copy) = (scene.board.clone(), dir.join(Doc::Board.file()));
                work.push((
                    Doc::Board,
                    Box::new(move || {
                        let text = trace_core::file::to_text(&board)?;
                        write(&copy, &origin, text.as_bytes(), None).map(|_| gen)
                    }),
                ));
            }
        }
        if let (true, Some(file)) = (self.schem.dirty, self.schem.whole_file()) {
            let origin = Origin {
                path: self.schem.project.clone(),
                file: self.schem.save_path(),
                sheets: self.schem.slots.iter().map(|s| s.path.clone()).collect(),
            };
            let (copy, was) = (dir.join(Doc::Sheets.file()), self.keeper.sheets);
            work.push((
                Doc::Sheets,
                Box::new(move || {
                    let text = serde_json::to_vec(&file).map_err(|e| e.to_string())?;
                    write(&copy, &origin, &text, was)
                }),
            ));
        }
        if self.fped.dirty {
            let origin = Origin {
                path: None,
                file: self.fped.path.clone(),
                sheets: Vec::new(),
            };
            let (lib, copy) = (self.fped.lib.clone(), dir.join(Doc::Footprints.file()));
            let was = self.keeper.fps;
            work.push((
                Doc::Footprints,
                Box::new(move || {
                    let text = serde_json::to_vec(&lib).map_err(|e| e.to_string())?;
                    write(&copy, &origin, &text, was)
                }),
            ));
        }
        if work.is_empty() {
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let done = work.into_iter().map(|(d, w)| (d, w())).collect();
            let _ = tx.send(done);
            ctx.request_repaint();
        });
        self.keeper.job = Some(rx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("trace-keep-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn keeper(root: &Path) -> Keeper {
        Keeper {
            root: Some(root.to_path_buf()),
            dir: None,
            last: Instant::now(),
            every: Duration::from_secs(60),
            board: None,
            sheets: None,
            fps: None,
            settings: 0,
            job: None,
            found: Vec::new(),
        }
    }

    #[test]
    fn a_crashed_session_is_found_and_a_live_or_closed_one_is_not() {
        let r = root("found");
        let mut k = keeper(&r);
        let copy = k.folder().unwrap().join(Doc::Board.file());
        let origin = Origin {
            path: Some("a/b.PcbDoc".into()),
            ..Origin::default()
        };
        write(&copy, &origin, b"{}", None).unwrap();
        assert!(left_over(&r).is_empty(), "still open");
        // The process is gone: its lock is free.
        k.dir = None;
        let found = left_over(&r);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].doc, Doc::Board);
        assert_eq!(found[0].origin.path, std::path::absolute("a/b.PcbDoc").ok());
        // A proper close takes the copies away.
        let mut k = keeper(&r);
        let copy = k.folder().unwrap().join(Doc::Sheets.file());
        write(&copy, &origin, b"{}", None).unwrap();
        k.end();
        assert!(!copy.exists());
        assert_eq!(left_over(&r).len(), 1);
        std::fs::remove_dir_all(&r).unwrap();
    }

    #[test]
    fn ages_read_well() {
        let m = |m: u64| ago(Duration::from_secs(m * 60));
        assert_eq!(m(1), "1 minute ago");
        assert_eq!(m(125), "2 hours ago");
        assert_eq!(m(1440), "1 day ago");
    }
}
