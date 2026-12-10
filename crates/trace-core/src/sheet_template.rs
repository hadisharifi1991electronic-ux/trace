//! Sheet templates (Altium's .SchDot): the paper, a border with zone
//! letters and numbers, and the title block's fields, kept in a file and
//! put on any sheet. Applying one again replaces what the last one drew.

use crate::sch_style::{self, free_texts, is_free, remove_text, shape, text, FRAME};
use crate::schematic::{Drawing, SchGeom};
use serde::{Deserialize, Serialize};

/// The papers a template can set, landscape, in mil.
pub const PAPERS: [(&str, [f64; 2]); 7] = [
    ("A4", [11693.0, 8268.0]),
    ("A3", [16535.0, 11693.0]),
    ("A2", [23386.0, 16535.0]),
    ("A", [11000.0, 8500.0]),
    ("B", [17000.0, 11000.0]),
    ("C", [22000.0, 17000.0]),
    ("D", [34000.0, 22000.0]),
];

/// The title block's fields, as `sch_style::title_block` reads them.
pub const FIELDS: [&str; 7] = [
    "Project", "Number", "Rev", "Drawn", "Engineer", "Date", "Company",
];

/// Gap between the outer and inner border, where the zones are named.
const BAND: f64 = 200.0;
/// Zone marks: their text size, to find them again.
const ZONE_SIZE: f64 = 70.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetTemplate {
    pub name: String,
    /// One of `PAPERS`, or empty to keep each sheet's own size.
    #[serde(default)]
    pub paper: String,
    /// Zone letters (rows) and numbers (columns) round the border.
    #[serde(default = "yes")]
    pub zones: bool,
    /// (field, text) for the title block; see `FIELDS`.
    #[serde(default)]
    pub fields: Vec<(String, String)>,
}

fn yes() -> bool {
    true
}

impl Default for SheetTemplate {
    fn default() -> Self {
        SheetTemplate {
            name: "Template".into(),
            paper: String::new(),
            zones: true,
            fields: FIELDS
                .iter()
                .map(|f| (f.to_string(), String::new()))
                .collect(),
        }
    }
}

impl SheetTemplate {
    pub fn get(&self, k: &str) -> &str {
        self.fields
            .iter()
            .find(|(a, _)| a.eq_ignore_ascii_case(k))
            .map_or("", |x| x.1.as_str())
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        let s = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, s)
    }

    pub fn load(path: &std::path::Path) -> std::io::Result<SheetTemplate> {
        let s = std::fs::read_to_string(path)?;
        serde_json::from_str(&s).map_err(std::io::Error::other)
    }
}

pub fn paper_size(name: &str) -> Option<[f64; 2]> {
    PAPERS
        .iter()
        .find(|p| p.0.eq_ignore_ascii_case(name))
        .map(|p| p.1)
}

/// Puts `t` on sheet `d` (file `file`, page `page` of `pages`): the paper
/// (never smaller than what is drawn), the border and zones, and the title
/// block. Parts, wires and labels never move, so the netlist stays.
pub fn apply(d: &mut Drawing, t: &SheetTemplate, file: &str, page: usize, pages: usize) {
    if let Some(mut size) = paper_size(&t.paper) {
        let [_, hi] = extent(d);
        size[0] = size[0].max(hi[0] + 600.0);
        size[1] = size[1].max(hi[1] + 600.0);
        if size != d.size {
            // The old border goes; a new one is drawn for the new size.
            let big = 0.5 * d.size[0] * d.size[1];
            d.shapes.retain(|s| {
                !(is_free(s)
                    && matches!(s.geom, SchGeom::Rect { min, max, .. }
                        if (max[0] - min[0]) * (max[1] - min[1]) > big))
            });
            d.size = size;
        }
    }
    // Old zone marks: small border-coloured texts outside the inner border.
    for i in free_texts(d).into_iter().rev() {
        let x = &d.texts[i];
        if x.size == ZONE_SIZE && x.color == FRAME {
            remove_text(d, i);
        }
    }
    let [lo, hi] = sch_style::frame(d);
    let has_border = lo != [500.0, 500.0] || hi != [d.size[0] - 500.0, d.size[1] - 500.0];
    let (lo, hi) = if has_border {
        (lo, hi)
    } else {
        let m = 393.7;
        let (a, b) = ([m, m], [d.size[0] - m, d.size[1] - m]);
        let (c, e) = (
            [m + BAND, m + BAND],
            [d.size[0] - m - BAND, d.size[1] - m - BAND],
        );
        for (min, max) in [(a, b), (c, e)] {
            d.shapes.push(shape(
                SchGeom::Rect {
                    min,
                    max,
                    r: [0.0, 0.0],
                },
                0.0,
                Some(FRAME),
                None,
            ));
        }
        (c, e)
    };
    zones(d, lo, hi, t.zones);
    sch_style::title_block(d, &t.fields, file, page, pages);
}

/// Clears the last template's zone ticks; with `on`, draws zone numbers
/// along the top and bottom (1 at the left), letters down
/// the sides (A at the top), about every 2000 mil, in the band outside
/// the inner border.
fn zones(d: &mut Drawing, lo: [f64; 2], hi: [f64; 2], on: bool) {
    // The last template's ticks: border-coloured strokes in the band.
    let out = |p: &[f64; 2]| p[0] <= lo[0] || p[0] >= hi[0] || p[1] <= lo[1] || p[1] >= hi[1];
    d.shapes.retain(|s| {
        !(is_free(s)
            && s.stroke == Some(FRAME)
            && matches!(&s.geom, SchGeom::Line(v) if v.len() == 2 && v.iter().all(out)))
    });
    if !on {
        return;
    }
    let (w, h) = (hi[0] - lo[0], hi[1] - lo[1]);
    let nx = (w / 2000.0).round().max(2.0) as usize;
    let ny = (h / 2000.0).round().max(2.0) as usize;
    let off = 0.5 * BAND.min(lo[0].min(lo[1]) * 0.5);
    for i in 0..nx {
        let x = lo[0] + w * (i as f64 + 0.5) / nx as f64;
        let n = (i + 1).to_string();
        for y in [hi[1] + off, lo[1] - off] {
            d.texts.push(text([x, y], &n, ZONE_SIZE, FRAME, false, 4));
        }
        if i > 0 {
            let xb = lo[0] + w * i as f64 / nx as f64;
            for (y0, y1) in [(hi[1], hi[1] + 2.0 * off), (lo[1] - 2.0 * off, lo[1])] {
                d.shapes.push(shape(
                    SchGeom::Line(vec![[xb, y0], [xb, y1]]),
                    0.0,
                    Some(FRAME),
                    None,
                ));
            }
        }
    }
    for j in 0..ny {
        let y = hi[1] - h * (j as f64 + 0.5) / ny as f64;
        let l = ((b'A' + (j % 26) as u8) as char).to_string();
        for x in [lo[0] - off, hi[0] + off] {
            d.texts.push(text([x, y], &l, ZONE_SIZE, FRAME, false, 4));
        }
        if j > 0 {
            let yb = hi[1] - h * j as f64 / ny as f64;
            for (x0, x1) in [(lo[0] - 2.0 * off, lo[0]), (hi[0], hi[0] + 2.0 * off)] {
                d.shapes.push(shape(
                    SchGeom::Line(vec![[x0, yb], [x1, yb]]),
                    0.0,
                    Some(FRAME),
                    None,
                ));
            }
        }
    }
}

/// The box round everything drawn that is not the border.
fn extent(d: &Drawing) -> [[f64; 2]; 2] {
    let mut lo = [f64::MAX; 2];
    let mut hi = [0.0f64; 2];
    let mut add = |p: [f64; 2]| {
        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
    };
    for p in &d.parts {
        add(p.min);
        add(p.max);
    }
    for w in &d.wires {
        w.iter().for_each(|&p| add(p));
    }
    for t in &d.tags {
        t.at.iter().for_each(|&p| add(p));
    }
    if lo[0] == f64::MAX {
        lo = [0.0; 2];
    }
    [lo, hi]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_template_sets_paper_zones_and_title_block_again_and_again() {
        let mut d = Drawing {
            size: [11000.0, 8500.0],
            ..Default::default()
        };
        let mut t = SheetTemplate {
            paper: "A3".into(),
            ..Default::default()
        };
        t.fields[0].1 = "SDR".into();
        apply(&mut d, &t, "rx.SchDoc", 2, 5);
        assert_eq!(d.size, [16535.0, 11693.0]);
        let zone = |d: &Drawing| d.texts.iter().filter(|x| x.size == ZONE_SIZE).count();
        let n = zone(&d);
        // A3: 8 columns top and bottom, 5 rows each side.
        assert_eq!(n, 2 * 8 + 2 * 5);
        assert!(d.texts.iter().any(|x| x.text == "Project Title: SDR"));
        assert!(d.texts.iter().any(|x| x.text == "Sheet: 2 of 5"));
        let shapes = d.shapes.len();
        let texts = d.texts.len();
        // Again: the same, not twice.
        apply(&mut d, &t, "rx.SchDoc", 2, 5);
        assert_eq!(
            (zone(&d), d.shapes.len(), d.texts.len()),
            (n, shapes, texts)
        );
        // Zones off: the marks and ticks go, the block stays.
        t.zones = false;
        apply(&mut d, &t, "rx.SchDoc", 2, 5);
        assert_eq!(zone(&d), 0);
        assert_eq!(d.shapes.len(), shapes - 2 * 7 - 2 * 4);
        assert!(d.texts.iter().any(|x| x.text == "Project Title: SDR"));
        let p = std::env::temp_dir().join(format!("tpl{}.tracetpl", std::process::id()));
        t.save(&p).unwrap();
        assert_eq!(SheetTemplate::load(&p).unwrap(), t);
        let _ = std::fs::remove_file(p);
    }
}
