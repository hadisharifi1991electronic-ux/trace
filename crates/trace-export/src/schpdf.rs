//! Schematic sheets as one PDF: a page per sheet at its own paper size,
//! the same drawing as [`crate::sheet_svg`] (pictures left out).

use crate::pdf::{document, text_width, Page};
use trace_core::{SchGeom, Sheet};

/// Points per mil.
const PT: f64 = 72.0 / 1000.0;

/// Points along an elliptical arc from `start` to `end` degrees.
fn arc(c: [f64; 2], r: [f64; 2], start: f64, end: f64) -> Vec<[f64; 2]> {
    let span = (end - start).max(0.0);
    let n = ((span / 6.0).ceil() as usize).clamp(4, 120);
    (0..=n)
        .map(|i| {
            let a = (start + span * i as f64 / n as f64).to_radians();
            [c[0] + r[0] * a.cos(), c[1] + r[1] * a.sin()]
        })
        .collect()
}

/// One sheet as a page, 1 mil = 0.072 pt.
pub fn sheet_page(sheet: &Sheet) -> Page {
    let d = &sheet.drawing;
    let [w, h] = d.size;
    let (w, h) = if w > 0.0 && h > 0.0 {
        (w, h)
    } else {
        (16535.4, 11692.9)
    };
    let mut pg = Page::new(w * PT, h * PT);
    let p = |q: [f64; 2]| [q[0] * PT, q[1] * PT];
    pg.polygon(
        &[[0.0, 0.0], [w * PT, 0.0], [w * PT, h * PT], [0.0, h * PT]],
        Some(d.paper),
        None,
    );
    let (xs, xt) = d.bus_harness_graphics();
    for sh in d.shapes.iter().chain(xs.iter()) {
        let width = sh.width.max(4.0) * PT;
        let pts: Vec<[f64; 2]> = match &sh.geom {
            SchGeom::Line(v) | SchGeom::Poly(v) => v.iter().map(|&q| p(q)).collect(),
            SchGeom::Rect { min, max, .. } => {
                vec![p(*min), p([max[0], min[1]]), p(*max), p([min[0], max[1]])]
            }
            SchGeom::Arc { c, r, start, end } => {
                if end - start >= 359.99 {
                    arc(*c, *r, 0.0, 360.0).into_iter().map(p).collect()
                } else {
                    arc(*c, *r, *start, *end).into_iter().map(p).collect()
                }
            }
        };
        let closed = match &sh.geom {
            SchGeom::Line(_) => false,
            SchGeom::Arc { start, end, .. } => end - start >= 359.99,
            _ => true,
        };
        if closed {
            let fill = sh.fill;
            let stroke = if sh.dashed {
                None
            } else {
                sh.stroke.map(|c| (width, c))
            };
            pg.polygon(&pts, fill, stroke);
            if let (true, Some(c)) = (sh.dashed, sh.stroke) {
                let mut ring = pts.clone();
                ring.push(pts[0]);
                pg.dashed(&ring, width, c, 40.0 * PT, 25.0 * PT);
            }
        } else if let Some(c) = sh.stroke {
            if sh.dashed {
                pg.dashed(&pts, width, c, 40.0 * PT, 25.0 * PT);
            } else {
                pg.polyline(&pts, width, c);
            }
        }
    }
    for t in d.texts.iter().chain(xt.iter()) {
        let size = t.size * PT;
        let angle = 90.0 * t.rot as f64;
        let (sn, cs) = angle.to_radians().sin_cos();
        let lines: Vec<&str> = t.text.split('\n').collect();
        // The first line's baseline from the anchor (its bottom, middle or
        // top), in the text's own frame; more lines go down, as in the SVG.
        let first = match (t.just / 3).min(2) {
            0 => 0.22 * size,
            1 => -0.36 * size,
            _ => -0.80 * size,
        };
        for (i, l) in lines.iter().enumerate() {
            let tw = text_width(l, t.bold) * size;
            let dx = -tw * [0.0, 0.5, 1.0][(t.just % 3) as usize];
            let dy = first - size * 1.15 * i as f64;
            let a = p(t.at);
            let at = [a[0] + dx * cs - dy * sn, a[1] + dx * sn + dy * cs];
            pg.text(at, size, t.bold, angle, t.color, l);
        }
    }
    pg
}

/// The sheets, in the order given, as one PDF document.
pub fn sheets_pdf(sheets: &[&Sheet], title: &str) -> Vec<u8> {
    let pages: Vec<Page> = sheets.iter().map(|s| sheet_page(s)).collect();
    document(&pages, title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_core::{SchShape, SchText};

    #[test]
    fn sheets_become_pages() {
        let mut sh = Sheet::default();
        sh.drawing.size = [11000.0, 8500.0];
        sh.drawing.shapes.push(SchShape {
            geom: SchGeom::Line(vec![[1000.0, 1000.0], [5000.0, 1000.0]]),
            width: 10.0,
            stroke: Some([0, 0, 128]),
            fill: None,
            dashed: false,
            part: None,
            wire: None,
            tag: None,
        });
        sh.drawing.texts.push(SchText {
            at: [1000.0, 2000.0],
            text: "VIF (1.8 V)".into(),
            size: 100.0,
            color: [0, 0, 0],
            rot: 0,
            just: 0,
            bold: false,
            italic: false,
            wrap: None,
            part: None,
        });
        let pdf = sheets_pdf(&[&sh, &sh], "test");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.starts_with("%PDF-1.4"));
        assert_eq!(text.matches("/Type /Page ").count(), 2, "two pages");
        // 11 x 8.5 inch paper.
        assert!(text.contains("792 612"), "page size");
    }
}
