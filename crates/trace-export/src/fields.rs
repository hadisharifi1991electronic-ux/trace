//! Reads field files off the disk: a Trace field map, or HFSS's exports as
//! a folder, a `.zip`, or one of the `.fld` files of a folder.

use std::io::Read;
use std::path::Path;
use trace_core::emfield::FieldMap;

/// A plane's file is a few MB; far past that is not one.
const MAX_FILE: u64 = 400 << 20;

/// Opens any of them. `f_ghz`: the frequency HFSS's files are for, which
/// they do not say.
pub fn open(path: &Path, f_ghz: f64) -> Result<FieldMap, String> {
    let bad = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let ext = (path.extension())
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "tracefield" {
        return FieldMap::from_bytes(&std::fs::read(path).map_err(|e| bad(&e))?)
            .map_err(|e| bad(&e));
    }
    let mut files = Vec::new();
    if ext == "zip" {
        let f = std::fs::File::open(path).map_err(|e| bad(&e))?;
        let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| bad(&e))?;
        for i in 0..z.len() {
            let mut e = z.by_index(i).map_err(|e| bad(&e))?;
            if !e.name().ends_with(".fld") || e.size() > MAX_FILE {
                continue;
            }
            let name = e.name().to_string();
            let mut t = Vec::new();
            e.read_to_end(&mut t).map_err(|e| bad(&e))?;
            files.push((name, String::from_utf8_lossy(&t).into_owned()));
        }
    } else {
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        for e in std::fs::read_dir(dir).map_err(|e| bad(&e))?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let small = e.metadata().is_ok_and(|m| m.len() <= MAX_FILE);
            if name.ends_with(".fld") && small {
                let t = std::fs::read(e.path()).map_err(|e| bad(&e))?;
                files.push((name, String::from_utf8_lossy(&t).into_owned()));
            }
        }
    }
    trace_core::fieldmap::from_hfss(&files, f_ghz).map_err(|e| bad(&e))
}
