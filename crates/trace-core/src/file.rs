//! Trace's own board file: open, readable JSON, so designs diff in Git.

use crate::Board;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const EXTENSION: &str = "tracepcb";
const FORMAT: &str = "trace-board";
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct FileV1 {
    format: String,
    version: u32,
    board: Board,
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
}
