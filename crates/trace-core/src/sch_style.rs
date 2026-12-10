//! Sheet styling for scripted sheets (`sch_script`): a large sheet title
//! top left, section headings, a title block with the project's fields,
//! and new drawn sheets (block diagrams, revision tables) built from
//! boxes, lines, arrows and table rows. Nothing here touches a part, wire
//! or net label, so the netlist never changes.

use crate::schematic::{Drawing, Pt, Rgb, SchGeom, SchShape, SchText};

/// Dark red, as many vendor sheets draw titles and headings.
pub const TITLE_RED: Rgb = [160, 0, 0];
pub const TITLE_SIZE: f64 = 280.0;
pub const HEADING_SIZE: f64 = 160.0;
const NAVY: Rgb = [0, 0, 128];
pub(crate) const FRAME: Rgb = [128, 0, 0];

pub fn text(at: Pt, s: &str, size: f64, color: Rgb, bold: bool, just: u8) -> SchText {
    SchText {
        at,
        text: s.to_string(),
        size,
        color,
        rot: 0,
        just,
        bold,
        italic: false,
        wrap: None,
        part: None,
    }
}

pub(crate) fn shape(geom: SchGeom, width: f64, stroke: Option<Rgb>, fill: Option<Rgb>) -> SchShape {
    SchShape {
        geom,
        width,
        stroke,
        fill,
        dashed: false,
        part: None,
        wire: None,
        tag: None,
    }
}

/// Free texts: not a part's, not a net label's or port's.
pub(crate) fn free_texts(d: &Drawing) -> Vec<usize> {
    let tagged: Vec<u32> = d.tags.iter().filter_map(|g| g.graphic).collect();
    (0..d.texts.len())
        .filter(|&i| d.texts[i].part.is_none() && !tagged.contains(&(i as u32)))
        .collect()
}

pub(crate) fn is_free(s: &SchShape) -> bool {
    s.part.is_none() && s.wire.is_none() && s.tag.is_none()
}

/// The sheet's inner border (min, max): the largest free rectangle, or
/// the one just inside it; the sheet less a margin when it has none.
pub fn frame(d: &Drawing) -> [Pt; 2] {
    let area = |a: &Pt, b: &Pt| (b[0] - a[0]) * (b[1] - a[1]);
    let mut rects: Vec<(Pt, Pt)> = d
        .shapes
        .iter()
        .filter(|s| is_free(s))
        .filter_map(|s| match s.geom {
            SchGeom::Rect { min, max, .. } => Some((min, max)),
            _ => None,
        })
        .filter(|(a, b)| area(a, b) > 0.5 * d.size[0] * d.size[1])
        .collect();
    rects.sort_by(|x, y| area(&y.0, &y.1).total_cmp(&area(&x.0, &x.1)));
    match rects.as_slice() {
        [] => [[500.0, 500.0], [d.size[0] - 500.0, d.size[1] - 500.0]],
        [o] => [o.0, o.1],
        [o, i, ..] if i.0[0] > o.0[0] && i.1[0] < o.1[0] => [i.0, i.1],
        [o, ..] => [o.0, o.1],
    }
}

/// The sheet's title: large dark red text at the top left, in place of
/// any large title text already near the top.
pub fn set_title(d: &mut Drawing, title: &str) {
    let [min, max] = frame(d);
    let top = max[1] - 0.12 * (max[1] - min[1]);
    let old: Vec<usize> = free_texts(d)
        .into_iter()
        .filter(|&i| d.texts[i].size >= 250.0 && d.texts[i].at[1] > top)
        .collect();
    for i in old.into_iter().rev() {
        remove_text(d, i);
    }
    // Notes already under where the title goes move down below it, the
    // lines of each keeping their places.
    let below = max[1] - 150.0 - TITLE_SIZE - 220.0;
    let under: Vec<usize> = free_texts(d)
        .into_iter()
        .filter(|&i| d.texts[i].at[1] > below && d.texts[i].at[1] <= max[1])
        .collect();
    let drop = under
        .iter()
        .map(|&i| d.texts[i].at[1] - below)
        .fold(0.0, f64::max);
    for i in under {
        d.texts[i].at[1] -= drop;
    }
    d.texts.push(text(
        [min[0] + 150.0, max[1] - 150.0],
        title,
        TITLE_SIZE,
        TITLE_RED,
        true,
        6,
    ));
}

/// The title set by `set_title`, if any.
pub fn title_of(d: &Drawing) -> Option<String> {
    d.texts
        .iter()
        .find(|t| t.part.is_none() && t.color == TITLE_RED && t.size == TITLE_SIZE)
        .map(|t| t.text.clone())
}

pub(crate) fn remove_text(d: &mut Drawing, i: usize) {
    d.texts.remove(i);
    let i = i as u32;
    for g in d.tags.iter_mut() {
        if let Some(k) = g.graphic.as_mut() {
            if *k > i {
                *k -= 1;
            }
        }
    }
}

/// A section heading: bold dark red, `at` its bottom left.
pub fn heading(d: &mut Drawing, at: Pt, s: &str) {
    d.texts.push(text(at, s, HEADING_SIZE, TITLE_RED, true, 0));
}

pub fn parse_rgb(s: &str) -> Option<Rgb> {
    let h = s.trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// A box with centred text (lines split at `\n`).
pub fn block(d: &mut Drawing, min: Pt, max: Pt, fill: Option<Rgb>, s: &str) {
    d.shapes.push(shape(
        SchGeom::Rect {
            min,
            max,
            r: [0.0, 0.0],
        },
        10.0,
        Some([60, 60, 60]),
        fill,
    ));
    let lines: Vec<&str> = s
        .split("\\n")
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let size = 110.0;
    let step = size * 1.35;
    let c = [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0];
    let top = c[1] + step * (lines.len() as f64 - 1.0) / 2.0;
    for (k, l) in lines.iter().enumerate() {
        d.texts.push(text(
            [c[0], top - step * k as f64],
            l,
            size,
            [30, 30, 30],
            k == 0,
            4,
        ));
    }
}

/// A polyline; with `arrow`, a filled head at its last point.
pub fn line(d: &mut Drawing, pts: Vec<Pt>, width: f64, color: Rgb, arrow: bool) {
    if pts.len() < 2 {
        return;
    }
    let (a, b) = (pts[pts.len() - 2], pts[pts.len() - 1]);
    d.shapes
        .push(shape(SchGeom::Line(pts), width, Some(color), None));
    if arrow {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = dx.hypot(dy).max(1e-9);
        let (ux, uy) = (dx / l, dy / l);
        let len = (width * 4.0).max(80.0);
        let half = len * 0.45;
        let base = [b[0] - ux * len, b[1] - uy * len];
        d.shapes.push(shape(
            SchGeom::Poly(vec![
                b,
                [base[0] - uy * half, base[1] + ux * half],
                [base[0] + uy * half, base[1] - ux * half],
            ]),
            0.0,
            Some(color),
            Some(color),
        ));
    }
}

/// Free text anywhere.
pub fn note(d: &mut Drawing, at: Pt, size: f64, color: Rgb, bold: bool, s: &str) {
    d.texts.push(text(at, s, size, color, bold, 0));
}

/// One table row: cells of the given widths from (x, y) its top left,
/// `h` high; a header row is filled grey and bold.
pub fn row(d: &mut Drawing, at: Pt, widths: &[f64], h: f64, cells: &[&str], header: bool) {
    let mut x = at[0];
    for (k, w) in widths.iter().enumerate() {
        d.shapes.push(shape(
            SchGeom::Rect {
                min: [x, at[1] - h],
                max: [x + w, at[1]],
                r: [0.0, 0.0],
            },
            0.0,
            Some([60, 60, 60]),
            header.then_some([215, 215, 215]),
        ));
        if let Some(c) = cells.get(k) {
            d.texts.push(text(
                [x + 40.0, at[1] - h / 2.0],
                c.trim(),
                (h * 0.55).min(100.0),
                if header { [0, 0, 0] } else { NAVY },
                header,
                3,
            ));
        }
        x += w;
    }
}

/// Paper name for a sheet size in mil.
pub fn paper_name(size: [f64; 2]) -> &'static str {
    let w = size[0].max(size[1]);
    [
        (11000.0, "A"),
        (11693.0, "A4"),
        (16535.0, "A3"),
        (17000.0, "B"),
        (22000.0, "C"),
        (23386.0, "A2"),
        (33110.0, "A1"),
        (34000.0, "D"),
    ]
    .iter()
    .min_by(|a, b| (a.0 - w).abs().total_cmp(&(b.0 - w).abs()))
    .map(|x| x.1)
    .unwrap_or("A3")
}

/// A new sheet: outer and inner border.
pub fn new_sheet(size: [f64; 2]) -> Drawing {
    let mut d = Drawing {
        size,
        paper: [255, 255, 255],
        ..Default::default()
    };
    for m in [393.7, 472.4] {
        d.shapes.push(shape(
            SchGeom::Rect {
                min: [m, m],
                max: [size[0] - m, size[1] - m],
                r: [0.0, 0.0],
            },
            0.0,
            Some(FRAME),
            None,
        ));
    }
    d
}

/// Replaces the sheet's title block (the box round a "Title:" text, if
/// any) with one holding `fields` (Project, Number, Rev, Drawn,
/// Engineer, Date, ...) and the sheet's own title, file, size and
/// page `page` of `pages`.
pub fn title_block(
    d: &mut Drawing,
    fields: &[(String, String)],
    file: &str,
    page: usize,
    pages: usize,
) {
    let get = |k: &str| {
        fields
            .iter()
            .find(|(a, _)| a.eq_ignore_ascii_case(k))
            .map(|x| x.1.as_str())
            .unwrap_or("")
    };
    // The old block: the smallest free rectangle round its "Title:" text.
    let anchor = free_texts(d)
        .into_iter()
        .find(|&i| {
            let t = &d.texts[i].text;
            t.starts_with("Title:") || t.starts_with("Project Title:")
        })
        .map(|i| d.texts[i].at);
    if let Some(p) = anchor {
        let inside = |q: Pt, a: Pt, b: Pt| {
            q[0] >= a[0] - 1.0 && q[0] <= b[0] + 1.0 && q[1] >= a[1] - 1.0 && q[1] <= b[1] + 1.0
        };
        let area = |a: Pt, b: Pt| (b[0] - a[0]) * (b[1] - a[1]);
        let rect = d
            .shapes
            .iter()
            .filter(|s| is_free(s))
            .filter_map(|s| match s.geom {
                SchGeom::Rect { min, max, .. } if inside(p, min, max) => Some((min, max)),
                _ => None,
            })
            .filter(|(a, b)| area(*a, *b) < 0.2 * d.size[0] * d.size[1])
            .min_by(|x, y| area(x.0, x.1).total_cmp(&area(y.0, y.1)));
        if let Some((a, b)) = rect {
            let pts = |g: &SchGeom| -> Vec<Pt> {
                match g {
                    SchGeom::Line(v) | SchGeom::Poly(v) => v.clone(),
                    SchGeom::Rect { min, max, .. } => vec![*min, *max],
                    SchGeom::Arc { c, .. } => vec![*c],
                }
            };
            d.shapes
                .retain(|s| !(is_free(s) && pts(&s.geom).iter().all(|&q| inside(q, a, b))));
            for i in free_texts(d).into_iter().rev() {
                if inside(d.texts[i].at, a, b) {
                    remove_text(d, i);
                }
            }
        }
    }
    let [_, max] = frame(d);
    let min = frame(d)[0];
    let (w, rh) = (4800.0, 130.0);
    let (x1, y0) = (max[0], min[1]);
    let x0 = x1 - w;
    let rows = 6.0;
    let y1 = y0 + rh * rows;
    let edge = Some([60, 60, 60]);
    d.shapes.push(shape(
        SchGeom::Rect {
            min: [x0, y0],
            max: [x1, y1],
            r: [0.0, 0.0],
        },
        10.0,
        edge,
        Some([255, 255, 255]),
    ));
    for k in 1..rows as usize {
        let y = y0 + rh * k as f64;
        d.shapes.push(shape(
            SchGeom::Line(vec![[x0, y], [x1, y]]),
            0.0,
            edge,
            None,
        ));
    }
    let col = |d: &mut Drawing, x: f64, r0: usize, r1: usize| {
        d.shapes.push(shape(
            SchGeom::Line(vec![[x, y0 + rh * r0 as f64], [x, y0 + rh * r1 as f64]]),
            0.0,
            edge,
            None,
        ));
    };
    let title = title_of(d).unwrap_or_else(|| file.trim_end_matches(".SchDoc").to_string());
    let size = paper_name(d.size);
    // Rows from the top: (row, x offset, label, value).
    let cells: Vec<(usize, f64, &str, String)> = vec![
        (5, 0.0, "Project Title:", get("Project").to_string()),
        (4, 0.0, "Sheet Title:", title),
        (3, 0.0, "Number:", get("Number").to_string()),
        (3, 2600.0, "Rev:", get("Rev").to_string()),
        (3, 3700.0, "Size:", size.to_string()),
        (2, 0.0, "Drawn By:", get("Drawn").to_string()),
        (2, 2600.0, "Date:", get("Date").to_string()),
        (1, 0.0, "Engineer:", get("Engineer").to_string()),
        (1, 2600.0, "Sheet:", format!("{page} of {pages}")),
        (0, 0.0, "File:", file.to_string()),
        (0, 2600.0, "Company:", get("Company").to_string()),
    ];
    col(d, x0 + 2600.0, 0, 4);
    col(d, x0 + 3700.0, 3, 4);
    for (r, dx, label, value) in cells {
        let y = y0 + rh * (r as f64 + 0.5);
        let sz = if r == 4 { 95.0 } else { 80.0 };
        let s = format!("{label} {value}");
        d.texts
            .push(text([x0 + dx + 40.0, y], s.trim_end(), sz, NAVY, r == 4, 3));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_and_block_on_a_new_sheet() {
        let mut d = new_sheet([17000.0, 11000.0]);
        set_title(&mut d, "Power Input");
        assert_eq!(title_of(&d).as_deref(), Some("Power Input"));
        // A second title replaces the first.
        set_title(&mut d, "12V Input");
        assert_eq!(d.texts.iter().filter(|t| t.size == TITLE_SIZE).count(), 1);
        title_block(
            &mut d,
            &[("Project".into(), "SDR".into())],
            "power.SchDoc",
            2,
            9,
        );
        let all: Vec<&str> = d.texts.iter().map(|t| t.text.as_str()).collect();
        assert!(all.contains(&"Sheet Title: 12V Input"));
        assert!(all.contains(&"Sheet: 2 of 9"));
        assert!(all.contains(&"Size: B"));
        // Run again: the old block goes, so it is drawn once.
        let n = (d.texts.len(), d.shapes.len());
        title_block(&mut d, &[], "power.SchDoc", 2, 9);
        assert_eq!((d.texts.len(), d.shapes.len()), n);
        assert_eq!(parse_rgb("A00000"), Some([160, 0, 0]));
    }
}
