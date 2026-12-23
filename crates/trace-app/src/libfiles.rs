//! Symbol and footprint libraries of every kind Trace reads, by the
//! file's ending: Altium's, KiCad's and its own.

use std::path::{Path, PathBuf};
use trace_altium::SchLibFile;
use trace_core::footprint::Library;

/// What the Open windows offer for footprints.
pub const FOOTPRINTS: [&str; 6] = [
    "PcbLib",
    "pcblib",
    "IntLib",
    "intlib",
    "tracelib",
    "kicad_mod",
];

/// The file's ending in small letters.
pub fn ext(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// Whether the file, or KiCad folder, is a footprint library.
pub fn has_footprints(p: &Path) -> bool {
    let e = ext(p);
    e == "pretty" || FOOTPRINTS.contains(&e.as_str())
}

/// Whether it is a symbol library the symbol editor opens.
pub fn has_symbols(p: &Path) -> bool {
    matches!(ext(p).as_str(), "schlib" | "kicad_sym" | "kicad_symdir")
}

/// KiCad keeps a library as a folder with a file for each part: picking
/// one of them means the library.
pub fn whole(p: &Path) -> PathBuf {
    match (ext(p).as_str(), p.parent()) {
        ("kicad_mod", Some(d)) if ext(d) == "pretty" => d.to_path_buf(),
        ("kicad_sym", Some(d)) if ext(d) == "kicad_symdir" => d.to_path_buf(),
        _ => p.to_path_buf(),
    }
}

pub fn footprints(path: &Path) -> Result<Library, String> {
    let say = |e: &dyn std::fmt::Display| e.to_string();
    match ext(path).as_str() {
        "tracelib" => Library::load(path).map_err(|e| say(&e)),
        "intlib" => Ok(trace_altium::read_intlib(path)
            .map_err(|e| say(&e))?
            .footprints),
        "kicad_mod" | "pretty" => Ok(Library {
            footprints: trace_kicad::read_footprints(whole(path)).map_err(|e| say(&e))?,
            ..Default::default()
        }),
        _ => trace_altium::read_pcblib(path).map_err(|e| say(&e)),
    }
}

/// A library for the symbol editor. KiCad's becomes a new Altium one.
pub fn symbols(path: &Path) -> Result<SchLibFile, String> {
    if !ext(path).starts_with("kicad") {
        return trace_altium::read_schlib_file(path).map_err(|e| e.to_string());
    }
    let from = whole(path);
    let name = from.file_stem().unwrap_or_default().to_string_lossy();
    let mut lib = SchLibFile::new(&name);
    lib.symbols = trace_kicad::read_symbols(&from).map_err(|e| e.to_string())?;
    if lib.symbols.is_empty() {
        return Err("it holds no symbols of parts (power symbols are ports in Trace)".into());
    }
    Ok(lib)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_of_a_kicad_folder_stands_for_the_folder() {
        let p = Path::new("/l/Resistor_SMD.pretty/R_0402.kicad_mod");
        assert_eq!(whole(p), Path::new("/l/Resistor_SMD.pretty"));
        assert!(has_footprints(p) && has_footprints(&whole(p)));
        let p = Path::new("/l/Device.kicad_symdir/R.kicad_sym");
        assert_eq!(whole(p), Path::new("/l/Device.kicad_symdir"));
        let p = Path::new("/l/mine.kicad_sym");
        assert_eq!(whole(p), p);
        assert!(has_symbols(p) && !has_footprints(p));
    }
}
