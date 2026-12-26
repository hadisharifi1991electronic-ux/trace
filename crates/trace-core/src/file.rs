//! Trace's own board file: open, readable JSON, so designs diff in Git.

use crate::Board;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};

pub const EXTENSION: &str = "tracepcb";
const FORMAT: &str = "trace-board";
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct FileV1 {
    format: String,
    version: u32,
    board: Board,
    /// The parts' 3D models (`Geometry::models`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    models: Vec<SavedModel>,
}

/// A STEP model in the file: zlib-compressed and in base64, or the number
/// of an earlier one with the same contents.
#[derive(Serialize, Deserialize)]
struct SavedModel {
    name: String,
    #[serde(default, skip_serializing_if = "no_text")]
    step: Arc<str>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    same: Option<usize>,
}

fn no_text(s: &Arc<str>) -> bool {
    s.is_empty()
}

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn to_base64(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let v = (0..3).fold(0u32, |v, i| v << 8 | u32::from(*c.get(i).unwrap_or(&0)));
        for i in 0..4 {
            let d = DIGITS[(v >> (18 - 6 * i) & 63) as usize] as char;
            s.push(if i <= c.len() { d } else { '=' });
        }
    }
    s
}

fn from_base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut v, mut bits) = (0u32, 0);
    for c in s.bytes().take_while(|&c| c != b'=') {
        let d = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        v = v << 6 | u32::from(d);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((v >> bits) as u8);
            v &= (1 << bits) - 1;
        }
    }
    Some(out)
}

type Packed = HashMap<usize, (Weak<Vec<u8>>, Arc<str>)>;

/// A model as the file keeps it. Models never change, so each is
/// compressed once however often its board is saved.
fn pack(step: &Arc<Vec<u8>>) -> Arc<str> {
    static KNOWN: Mutex<Option<Packed>> = Mutex::new(None);
    let key = Arc::as_ptr(step) as usize;
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let known = known.get_or_insert_with(HashMap::new);
    known.retain(|_, (w, _)| w.strong_count() > 0);
    if let Some((_, s)) = known.get(&key) {
        return s.clone();
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    // Writing to memory does not fail.
    let _ = z.write_all(step);
    let s: Arc<str> = to_base64(&z.finish().unwrap_or_default()).into();
    known.insert(key, (Arc::downgrade(step), s.clone()));
    s
}

fn saved_models(models: &[crate::Model3d]) -> Vec<SavedModel> {
    let mut seen: HashMap<&[u8], usize> = HashMap::new();
    (models.iter().enumerate())
        .map(|(i, m)| {
            let first = *seen.entry(&m.step[..]).or_insert(i);
            SavedModel {
                name: m.name.clone(),
                step: if first == i { pack(&m.step) } else { "".into() },
                same: (first != i).then_some(first),
            }
        })
        .collect()
}

/// Models back from the file; one that is damaged comes back empty, so the
/// others keep their numbers.
fn read_models(saved: Vec<SavedModel>) -> Vec<crate::Model3d> {
    let mut out: Vec<crate::Model3d> = Vec::with_capacity(saved.len());
    for s in saved {
        let step = match s.same {
            Some(k) => out.get(k).map(|m| m.step.clone()).unwrap_or_default(),
            None => {
                let mut b = Vec::new();
                let z = from_base64(&s.step).unwrap_or_default();
                if flate2::read::ZlibDecoder::new(&z[..])
                    .read_to_end(&mut b)
                    .is_err()
                {
                    b.clear();
                }
                Arc::new(b)
            }
        };
        out.push(crate::Model3d { name: s.name, step });
    }
    out
}

/// Writes a file whole or not at all: beside it first, then into its place,
/// so a crash or a full disk leaves the old one.
pub fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = std::path::PathBuf::from(part);
    let r = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, path));
    r.map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("cannot write {}: {e}", path.display())
    })
}

pub fn save(board: &Board, path: &Path) -> Result<(), String> {
    write_whole(path, to_text(board)?.as_bytes())
}

/// The board as the text of a Trace board file.
pub fn to_text(board: &Board) -> Result<String, String> {
    let file = FileV1 {
        format: FORMAT.into(),
        version: VERSION,
        board: board.clone(),
        models: saved_models(&board.geometry.models),
    };
    serde_json::to_string(&file).map_err(|e| e.to_string())
}

pub fn load(path: &Path) -> Result<Board, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let file: FileV1 = serde_json::from_str(&text)
        .map_err(|e| format!("{} is not a Trace board: {e}", path.display()))?;
    if file.format != FORMAT || file.version > VERSION {
        return Err(format!(
            "{} was made by a newer Trace (format {} v{})",
            path.display(),
            file.format,
            file.version
        ));
    }
    let mut board = file.board;
    board.geometry.models = read_models(file.models);
    // Pours saved without copper (written by a script, or never poured)
    // are poured now; shelved pours stay empty.
    if crate::pour::pour_missing(&mut board) > 0 {
        crate::pour::mark_unpoured(&mut board);
    }
    Ok(board)
}

#[cfg(test)]
mod tests {
    #[test]
    fn round_trips() {
        let mut b = crate::Board::default();
        b.nets.push(crate::Net {
            name: "GND".into(),
            ..Default::default()
        });
        let dir = std::env::temp_dir().join("trace-file-test.tracepcb");
        super::save(&b, &dir).unwrap();
        let back = super::load(&dir).unwrap();
        assert_eq!(back.nets[0].name, "GND");
        let _ = std::fs::remove_file(dir);
    }

    #[test]
    fn part_models_stay_in_the_file() {
        let model = |name: &str, step: &[u8]| crate::Model3d {
            name: name.into(),
            step: std::sync::Arc::new(step.to_vec()),
        };
        let mut b = crate::Board::default();
        let long: Vec<u8> = (0..5000u32).map(|i| (i * i % 251) as u8).collect();
        b.geometry.models = vec![model("a", &long), model("b", b"xy"), model("c", &long)];
        let path =
            std::env::temp_dir().join(format!("trace-models-{}.tracepcb", std::process::id()));
        super::save(&b, &path).unwrap();
        let back = super::load(&path).unwrap().geometry.models;
        // A file cut short in a model still opens.
        let text = super::to_text(&b)
            .unwrap()
            .replace("\"step\":\"e", "\"step\":\"!");
        std::fs::write(&path, text).unwrap();
        let hurt = super::load(&path).unwrap().geometry.models;
        let _ = std::fs::remove_file(path);
        assert_eq!(back.len(), 3);
        for (a, b) in b.geometry.models.iter().zip(&back) {
            assert_eq!((&a.name, &a.step), (&b.name, &b.step));
        }
        assert!(std::sync::Arc::ptr_eq(&back[0].step, &back[2].step));
        assert!(hurt.len() == 3 && hurt[0].step.is_empty());
        for n in 0..5 {
            let v = &long[..n];
            assert_eq!(super::from_base64(&super::to_base64(v)).unwrap(), v);
        }
    }
}
