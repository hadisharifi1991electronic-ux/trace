//! Reads KiCad's files into Trace's data model: boards (`.kicad_pcb`, of
//! KiCad 5 to 10), footprints (`.kicad_mod`, `.pretty` folders) and
//! symbol libraries (`.kicad_sym`).
//!
//! The formats are KiCad's published ones: lists in brackets, sizes in mm,
//! angles counter-clockwise, y down.

mod board;
mod custom;
mod geom;
mod items;
mod package;
mod project;
mod schematic;
mod sexp;
mod symbol;

use std::path::Path;
use trace_core::footprint::Footprint;
use trace_core::symbol::SymbolDef;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot open {path}: {source}")]
    Open {
        path: String,
        source: std::io::Error,
    },
    #[error("{path}: {why}")]
    Format { path: String, why: String },
}

pub type Result<T> = std::result::Result<T, Error>;

fn text_of(path: &Path) -> Result<String> {
    let data = std::fs::read(path).map_err(|source| Error::Open {
        path: path.display().to_string(),
        source,
    })?;
    // Older files may hold letters of a local code page.
    Ok(String::from_utf8(data)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

fn wrong(path: &Path) -> impl Fn(String) -> Error + '_ {
    move |why| Error::Format {
        path: path.display().to_string(),
        why,
    }
}

/// Reads a `.kicad_pcb` board, with the classes and rules of the project
/// (`.kicad_pro`, `.kicad_dru`) beside it when there is one.
pub fn read_pcb(path: impl AsRef<Path>) -> Result<trace_core::Board> {
    let path = path.as_ref();
    let text = text_of(path)?;
    let project = std::fs::read_to_string(path.with_extension("kicad_pro")).ok();
    let custom = std::fs::read_to_string(path.with_extension("kicad_dru")).ok();
    let dir = path.parent();
    board::read(&text, project.as_deref(), custom.as_deref(), dir).map_err(wrong(path))
}

/// Reads a board from its text and its project's.
pub fn read_pcb_text(
    text: &str,
    project: Option<&str>,
) -> std::result::Result<trace_core::Board, String> {
    board::read(text, project, None, None)
}

/// Reads a footprint file's text.
pub fn read_mod_text(text: &str) -> std::result::Result<Footprint, String> {
    let n = sexp::Reader::whole(text, &["footprint", "module"])?;
    let mut ctx = items::Ctx::two_layers();
    Ok(items::Module::read(&n, &mut ctx, true).footprint())
}

/// Reads a `.kicad_mod` file, or every one in a `.pretty` folder, by name.
pub fn read_footprints(path: impl AsRef<Path>) -> Result<Vec<Footprint>> {
    let path = path.as_ref();
    let one = |p: &Path| {
        let mut f = read_mod_text(&text_of(p)?).map_err(wrong(p))?;
        // The file's name is the one KiCad knows it by.
        if let Some(s) = p.file_stem() {
            f.name = s.to_string_lossy().into_owned();
        }
        Ok(f)
    };
    if !path.is_dir() {
        return Ok(vec![one(path)?]);
    }
    let files = files_in(path, "kicad_mod")?;
    if files.is_empty() {
        return Err(wrong(path)(
            "no .kicad_mod footprints in this folder".into(),
        ));
    }
    // One that cannot be read does not hide the others.
    let mut out = Vec::new();
    let mut bad = None;
    for p in &files {
        match one(p) {
            Ok(f) => out.push(f),
            Err(e) => bad = Some(e),
        }
    }
    match bad {
        Some(e) if out.is_empty() => Err(e),
        _ => Ok(out),
    }
}

/// The files of one kind in a folder, by name.
fn files_in(dir: &Path, ext: &str) -> Result<Vec<std::path::PathBuf>> {
    let list = std::fs::read_dir(dir).map_err(|source| Error::Open {
        path: dir.display().to_string(),
        source,
    })?;
    let mut files: Vec<_> = list
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == ext))
        .collect();
    files.sort();
    Ok(files)
}

/// Reads a `.kicad_sym` library, or a `.kicad_symdir` folder that has a
/// file for each symbol. Power symbols are left out: they are ports in
/// Trace, not parts.
pub fn read_symbols(path: impl AsRef<Path>) -> Result<Vec<SymbolDef>> {
    let path = path.as_ref();
    let one = |p: &Path| {
        let beside = |name: &str| {
            let safe = !name.contains(['/', '\\']) && !name.starts_with('.');
            let q = p.with_file_name(format!("{name}.kicad_sym"));
            safe.then(|| std::fs::read_to_string(q).ok()).flatten()
        };
        symbol::read(&text_of(p)?, &beside).map_err(wrong(p))
    };
    if !path.is_dir() {
        return one(path);
    }
    let files = files_in(path, "kicad_sym")?;
    if files.is_empty() {
        return Err(wrong(path)("no .kicad_sym symbols in this folder".into()));
    }
    let mut out = Vec::new();
    let mut bad = None;
    for p in &files {
        match one(p) {
            Ok(v) => out.extend(v),
            Err(e) => bad = Some(e),
        }
    }
    match bad {
        Some(e) if out.is_empty() => Err(e),
        _ => Ok(out),
    }
}

/// Reads a symbol library's text.
pub fn read_symbols_text(text: &str) -> std::result::Result<Vec<SymbolDef>, String> {
    symbol::read(text, &|_| None)
}

/// Reads a `.kicad_sch` and every sheet below it as a Trace schematic, one
/// sheet for each place it is used, with that place's designators.
pub fn read_schematic(path: impl AsRef<Path>) -> Result<trace_core::SchFile> {
    let path = path.as_ref();
    schematic::read(path, &|p| text_of(p)).map_err(|e| match e {
        schematic::Fail::Error(e) => e,
        schematic::Fail::Why(why) => wrong(path)(why),
    })
}
