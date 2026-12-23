//! Altium's dimensions. The file holds only what each measures, not the
//! lines that draw it; Trace reads the linear and radial kinds as its own.

use crate::pcb::LayerMap;
use crate::records::Props;
use trace_core::gauge::Gauge;
use trace_core::note::{Note, What};
use trace_core::select::Units;
use trace_core::{Length, Point};

/// The centre and radius of each arc record, by its number in the file.
pub(crate) type Circles = Vec<(Point, Length)>;

/// A dimension record as a note. `None` for the kinds Trace does not have
/// (leaders, datums, ...) and for a radius whose arc is not known.
pub(crate) fn note(p: &Props, layers: &LayerMap, arcs: &Circles) -> Option<Note> {
    let len = |k: &str| p.get(k).and_then(Length::parse);
    let pt = |x: &str, y: &str| {
        Some(Point {
            x: len(x)?,
            y: len(y)?,
        })
    };
    let end = |k: usize| {
        pt(
            &format!("REFERENCE{k}POINTX"),
            &format!("REFERENCE{k}POINTY"),
        )
    };
    let line = pt("X1", "Y1")?;
    let (kind, points) = match p.int("DIMENSIONKIND")? {
        1 => {
            let deg = p.float("ANGLE").filter(|a| a.is_finite()).unwrap_or(0.0);
            (
                Gauge::Along(deg.rem_euclid(180.0)),
                vec![end(0)?, end(1)?, line],
            )
        }
        3 => {
            let arc = (p.int("REFERENCE0OBJECTID") == Some(1))
                .then(|| p.int("REFERENCE0PRIM"))
                .flatten()
                .and_then(|i| arcs.get(usize::try_from(i).ok()?));
            let &(c, r) = arc?;
            let (dx, dy) = ((line.x.0 - c.x.0) as f64, (line.y.0 - c.y.0) as f64);
            let far = dx.hypot(dy);
            let (ux, uy) = if far > 0.0 {
                (dx / far, dy / far)
            } else {
                (1.0, 0.0)
            };
            let rim = Point {
                x: Length(c.x.0 + (ux * r.0 as f64).round() as i64),
                y: Length(c.y.0 + (uy * r.0 as f64).round() as i64),
            };
            (Gauge::Radius, vec![c, rim, line])
        }
        _ => return None,
    };
    let units = match p.str("TEXTDIMENSIONUNIT").to_ascii_uppercase().as_str() {
        "MILLIMETERS" | "CENTIMETERS" => Units::Mm,
        "INCHES" => Units::Inch,
        _ => Units::Mil,
    };
    // TrueType capitals are about 70 % of the font's size.
    let tall = len("TEXTHEIGHT").filter(|h| h.0 > 0)?;
    let (height, width) = if p.bool("USETTFONTS") {
        let part = |k: f64| Length((tall.0 as f64 * k) as i64);
        (part(0.7), part(0.09))
    } else {
        (tall, len("TEXTLINEWIDTH").filter(|w| w.0 > 0)?)
    };
    let n = Note {
        what: What::Gauge {
            kind,
            points,
            units,
        },
        layer: layers.get(crate::pcb_ascii::layer_id(&p.str("LAYER"))),
        height,
        width,
        mirror: p.bool("TEXT1MIRROR"),
    };
    (!n.strokes().is_empty()).then_some(n)
}

/// The circles of `Arcs6`.
pub(crate) fn circles<'a>(arcs: impl Iterator<Item = &'a [u8]>) -> Circles {
    arcs.map(|b| {
        let at = |k: usize| {
            let v = b.get(k..k + 4).map_or([0; 4], |v| [v[0], v[1], v[2], v[3]]);
            Length((i32::from_le_bytes(v) as f64 * 2.54).round() as i64)
        };
        (
            Point {
                x: at(13),
                y: at(17),
            },
            at(21),
        )
    })
    .collect()
}
