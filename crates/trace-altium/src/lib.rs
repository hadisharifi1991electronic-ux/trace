//! Reads Altium Designer files (`.PcbDoc`, `.SchDoc`) into Trace's data model.
//!
//! Both formats are OLE compound files holding one stream per object type.
//! Format knowledge here was worked out from real files; KiCad's open-source
//! Altium importer was used as a behaviour reference.

mod dims;
mod intlib;
mod pcb;
mod pcb_ascii;
pub mod pcb_raw;
mod pcblib;
pub mod records;
mod sch;

pub use intlib::{read_intlib, IntLib};
pub use pcb::read_pcbdoc;
pub use pcblib::read_pcblib;
pub use sch::{
    port_drawing, port_look, power_port_drawing, read_schdoc, read_schlib, read_schlib_file,
    restyle_tag, tag_look, write_schdoc, SchLibFile, TagLook, POWER_STYLES,
};

/// How a project's sheets join their nets: its `HierarchyMode`, or
/// Automatic when it does not say.
pub fn project_scope(prjpcb: impl AsRef<std::path::Path>) -> trace_core::hier::Scope {
    let text = std::fs::read(prjpcb.as_ref())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    text.lines()
        .find_map(|l| l.trim().strip_prefix("HierarchyMode="))
        .and_then(|v| v.trim().parse::<i64>().ok())
        .map(trace_core::hier::Scope::from_altium)
        .unwrap_or_default()
}

use std::io::{Read, Seek};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot open {path}: {source}")]
    Open {
        path: String,
        source: std::io::Error,
    },
    #[error("not an Altium file: missing stream {0}")]
    MissingStream(String),
    #[error("read error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) struct Container<F> {
    cfb: cfb::CompoundFile<F>,
}

impl Container<std::fs::File> {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let cfb = cfb::open(path).map_err(|source| Error::Open {
            path: path.display().to_string(),
            source,
        })?;
        Ok(Container { cfb })
    }
}

impl Container<std::io::Cursor<Vec<u8>>> {
    /// A compound file held in memory.
    pub(crate) fn from_bytes(data: Vec<u8>) -> Result<Self> {
        let cfb = cfb::CompoundFile::open(std::io::Cursor::new(data))?;
        Ok(Container { cfb })
    }
}

impl<F: Read + Seek> Container<F> {
    /// Reads a whole stream; `None` when the file does not have it.
    pub(crate) fn stream(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        if !self.cfb.is_stream(name) {
            return Ok(None);
        }
        let mut buf = Vec::new();
        self.cfb.open_stream(name)?.read_to_end(&mut buf)?;
        Ok(Some(buf))
    }
}
