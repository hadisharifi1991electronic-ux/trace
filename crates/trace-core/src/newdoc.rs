//! Empty documents to start a design from: a board with an outline and a
//! stack-up, and a blank sheet.

use crate::schematic::{SavedSheet, SchFile, Sheet};
use crate::{Board, LayerKind, Length, Point, StackLayer, Stackup};

/// A board with nothing on it yet.
#[derive(Clone, Debug, PartialEq)]
pub struct NewBoard {
    /// Width and height, mil.
    pub size: [f64; 2],
    pub copper: u8,
    /// Finished thickness, mil.
    pub thickness: f64,
    /// Radius of its corners, mil.
    pub corner: f64,
}

impl Default for NewBoard {
    fn default() -> Self {
        NewBoard {
            size: [100.0 / 0.0254, 80.0 / 0.0254],
            copper: 4,
            thickness: 1.6 / 0.0254,
            corner: 0.0,
        }
    }
}

/// Outer and inner copper (1 oz plated, 1 oz), and solder mask, mil.
const OUTER: f64 = 1.4;
const INNER: f64 = 1.2;
const MASK: f64 = 0.4;
/// The thinnest core to be had, mil.
const CORE: f64 = 4.0;

/// An FR4 stack-up of `copper` layers (2 to 32), prepreg outside and cores
/// and prepregs in turn inside, as thick in all as `thickness` where that
/// can be made.
pub fn stackup(copper: u8, thickness: f64) -> Stackup {
    let n = copper.clamp(2, 32) as usize;
    let layer = |name: String, kind, t: f64| StackLayer {
        name,
        altium_id: None,
        kind,
        thickness: Length::from_mil((t * 100.0).round() / 100.0),
        dielectric_constant: None,
        loss_tangent: None,
        roughness_um: None,
        material: None,
        spec_ghz: None,
        etch_factor: None,
    };
    let mask = |name: &str| StackLayer {
        dielectric_constant: Some(3.5),
        ..layer(name.into(), LayerKind::SolderMask, MASK)
    };
    // Prepreg and core in turn; two layers have only the core.
    let is_core = |i: usize| n == 2 || i % 2 == 1;
    let cores = (0..n - 1).filter(|&i| is_core(i)).count();
    let prepregs = n - 1 - cores;
    let metal = 2.0 * OUTER + (n - 2) as f64 * INNER;
    let room = thickness - metal - 2.0 * MASK;
    // One sheet of 7628 on a 4 layer board, of 2116 on more.
    let sheet: f64 = if n <= 4 { 8.0 } else { 4.5 };
    let prepreg = sheet.min((room / (n - 1) as f64).max(2.8));
    let core = ((room - prepregs as f64 * prepreg) / cores as f64).max(CORE);
    let mut layers = vec![mask("Top Solder")];
    for i in 0..n {
        let (name, t) = match i {
            0 => ("Top Layer".to_string(), OUTER),
            _ if i == n - 1 => ("Bottom Layer".to_string(), OUTER),
            _ => (format!("Mid-Layer {i}"), INNER),
        };
        layers.push(layer(name, LayerKind::Copper, t));
        if i + 1 < n {
            let (what, t) = if is_core(i) {
                ("Core", core)
            } else {
                ("Prepreg", prepreg)
            };
            layers.push(StackLayer {
                dielectric_constant: Some(4.3),
                loss_tangent: Some(0.02),
                material: Some("FR-4".into()),
                ..layer(format!("{what} {}", i + 1), LayerKind::Dielectric, t)
            });
        }
    }
    layers.push(mask("Bottom Solder"));
    Stackup { layers }
}

/// The empty board: its lower left corner at 0, 0, with the usual rules.
pub fn board(spec: &NewBoard) -> Board {
    let [w, h] = spec.size;
    let r = spec.corner.clamp(0.0, w.min(h) / 2.0);
    let mut b = Board {
        stackup: stackup(spec.copper, spec.thickness),
        ..Default::default()
    };
    // Counter-clockwise from the lower left corner.
    let corners = [
        [r, r, 180.0],
        [w - r, r, 270.0],
        [w - r, h - r, 0.0],
        [r, h - r, 90.0],
    ];
    let steps = if r > 0.0 { 8 } else { 0 };
    for [x, y, from] in corners {
        for k in 0..=steps {
            let a = (from + 90.0 * k as f64 / steps.max(1) as f64).to_radians();
            b.geometry
                .outline
                .push(Point::mil(x + r * a.cos(), y + r * a.sin()));
        }
    }
    b.rules = crate::rules::filled(&b);
    b
}

/// A schematic of one blank sheet, called `name`.
pub fn schematic(name: &str, size: [f64; 2], title: &str) -> SchFile {
    let mut drawing = crate::sch_style::new_sheet(size);
    if !title.is_empty() {
        crate::sch_style::set_title(&mut drawing, title);
    }
    SchFile {
        sheets: vec![SavedSheet {
            file: format!("{name}.SchDoc"),
            sheet: Sheet {
                name: name.into(),
                drawing,
                ..Default::default()
            },
            ..Default::default()
        }],
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stackups_come_out_as_thick_as_asked() {
        for (n, mm) in [(2, 1.6), (2, 0.8), (4, 1.6), (4, 1.0), (6, 1.6), (8, 1.6)] {
            let s = stackup(n, mm / 0.0254);
            assert_eq!(s.copper_layers().count(), n as usize);
            let t = s.total_thickness().mil() * 0.0254;
            assert!((t - mm).abs() < 0.01, "{n} layers: {t} mm");
            assert!(s.layers.iter().all(|l| l.thickness.0 > 0));
        }
        // Too many for the thickness: what can be made.
        assert!(stackup(16, 20.0).total_thickness().mil() > 60.0);
    }

    #[test]
    fn a_new_board_has_an_outline_and_rules_and_passes_its_check() {
        for corner in [0.0, 100.0] {
            let b = board(&NewBoard {
                size: [2000.0, 1000.0],
                corner,
                ..Default::default()
            });
            let e = crate::footprint::board_extent(&b).unwrap();
            for (a, w) in e.iter().zip([0.0, 0.0, 2000.0, 1000.0]) {
                assert!((a - w).abs() < 0.01, "{e:?}");
            }
            assert!(crate::rules::has_clearance(&b));
            assert!(crate::drc::check(&b, 100).is_empty());
        }
    }

    #[test]
    fn a_new_schematic_is_one_sheet() {
        let f = schematic("Sheet1", [11693.0, 8268.0], "Amplifier");
        assert_eq!(f.sheets.len(), 1);
        assert_eq!(f.sheets[0].file, "Sheet1.SchDoc");
        assert!(f.sheets[0].sheet.drawing.parts.is_empty());
    }
}
