//! Plain bodies for the standard packages, for parts whose 3D model file
//! is not at hand. Only families with a usual height get one: nothing is
//! made up for connectors and the like.

use crate::geom::P;

const CERAMIC: [u8; 3] = [178, 150, 112];
const BLACK: [u8; 3] = [38, 38, 40];

/// What a footprint's name says of its body.
#[derive(Debug, PartialEq)]
pub struct Shape {
    /// Height above the board, mm.
    pub height: f64,
    pub color: [u8; 3],
    /// Length and width, where the name gives them (chips).
    pub size: Option<P>,
}

/// Families by how their names begin, with the usual height in mm; the
/// longer names of a family first.
const FAMILIES: [(&str, f64); 42] = [
    ("HTSSOP", 1.2),
    ("TSSOP", 1.2),
    ("VSSOP", 1.1),
    ("MSOP", 1.1),
    ("SSOP", 2.0),
    ("QSOP", 1.75),
    ("HSOP", 1.75),
    ("SOIC", 1.75),
    ("SOP", 1.75),
    ("SO", 1.75),
    ("TSOT", 1.0),
    ("SOT-223", 1.8),
    ("SOT-89", 1.6),
    ("SOT-23", 1.45),
    ("SOT-353", 1.1),
    ("SOT-363", 1.1),
    ("SOT-323", 1.1),
    ("SOT-143", 1.1),
    ("SOT-5", 0.6),
    ("SOT", 1.2),
    ("SC-70", 1.1),
    ("LQFP", 1.6),
    ("TQFP", 1.2),
    ("HTQFP", 1.2),
    ("PQFP", 3.0),
    ("QFP", 2.5),
    ("WQFN", 0.8),
    ("UQFN", 0.6),
    ("VQFN", 1.0),
    ("QFN", 0.9),
    ("DFN", 0.9),
    ("WSON", 0.8),
    ("VSON", 1.0),
    ("USON", 0.6),
    ("WLCSP", 0.6),
    ("DSBGA", 0.6),
    ("BGA", 1.4),
    ("SOD-123", 1.35),
    ("SOD-323", 1.1),
    ("SOD-523", 0.7),
    ("D_SMA", 2.4),
    ("D_SMB", 2.4),
];

/// Chip sizes by their inch code: length, width, then the height of a
/// resistor and of a capacitor, coil or LED.
const CHIPS: [(&str, f64, f64, f64, f64); 9] = [
    ("0201", 0.6, 0.3, 0.23, 0.3),
    ("0402", 1.0, 0.5, 0.35, 0.5),
    ("0603", 1.6, 0.8, 0.45, 0.8),
    ("0805", 2.0, 1.25, 0.5, 1.0),
    ("1206", 3.2, 1.6, 0.55, 1.2),
    ("1210", 3.2, 2.5, 0.55, 1.6),
    ("1812", 4.5, 3.2, 0.6, 1.8),
    ("2010", 5.0, 2.5, 0.6, 1.8),
    ("2512", 6.3, 3.2, 0.6, 1.8),
];

pub fn shape(name: &str) -> Option<Shape> {
    let up = name.to_ascii_uppercase();
    if let Some(s) = ipc(&up) {
        return Some(s);
    }
    // KiCad's own: R_0402_1005Metric, LED_0603_1608Metric.
    let mut words = up.split('_');
    let kind = words.next()?;
    if let ("R" | "C" | "L" | "LED" | "FB" | "D" | "FUSE", Some(code)) = (kind, words.next()) {
        if let Some(c) = CHIPS.iter().find(|c| c.0 == code) {
            let r = kind == "R";
            return Some(Shape {
                height: if r { c.3 } else { c.4 },
                color: if r { BLACK } else { CERAMIC },
                size: Some([c.1, c.2]),
            });
        }
    }
    // The family's name ends where a digit, a dash or another word begins.
    let f = FAMILIES.iter().find(|f| {
        up.strip_prefix(f.0).is_some_and(|r| {
            let digit = f.0.ends_with(|c: char| c.is_ascii_digit());
            digit || !r.starts_with(|c: char| c.is_ascii_alphabetic())
        })
    })?;
    Some(Shape {
        height: f.1,
        color: BLACK,
        size: None,
    })
}

/// The IPC-7351 names carry the height last, in hundredths of a mm:
/// RESC1005X40N, SOIC127P600X175-8N, QFN50P400X400X80-17N.
fn ipc(up: &str) -> Option<Shape> {
    let k = up.find(|c: char| c.is_ascii_digit())?;
    let (family, rest) = up.split_at(k);
    let chip = matches!(
        family,
        "RESC" | "CAPC" | "INDC" | "BEADC" | "LEDC" | "DIOC" | "FUSC"
    );
    let leaded = matches!(
        family,
        "SOIC" | "SOP" | "SOT" | "QFN" | "QFP" | "SON" | "DFN" | "BGA" | "SODFL" | "SOTFL"
    );
    if !(chip || leaded) {
        return None;
    }
    let body = rest.split('-').next()?;
    let (dims, high) = body.rsplit_once('X')?;
    let digits: String = high.chars().take_while(char::is_ascii_digit).collect();
    let height = digits.parse::<f64>().ok()? / 100.0;
    if !(0.15..=12.0).contains(&height) {
        return None;
    }
    // Chips: length and width, each in tenths of a mm.
    let size = if chip {
        let half = dims.len() / 2;
        if dims.len() % 2 != 0 || !dims.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let v = |s: &str| s.parse::<f64>().ok().map(|v| v / 10.0);
        Some([v(&dims[..half])?, v(&dims[half..])?])
    } else {
        None
    };
    Some(Shape {
        height,
        color: if chip && family != "RESC" {
            CERAMIC
        } else {
            BLACK
        },
        size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_say_the_height() {
        let h = |n: &str| shape(n).map(|s| s.height);
        assert_eq!(h("RESC1005X40N"), Some(0.40));
        assert_eq!(shape("CAPC3216X180N").unwrap().size, Some([3.2, 1.6]));
        assert_eq!(h("QFN50P400X400X80-17N"), Some(0.8));
        assert_eq!(h("SOIC127P600X175-8N"), Some(1.75));
        assert_eq!(h("R_0402_1005Metric"), Some(0.35));
        assert_eq!(h("SOT-23-5"), Some(1.45));
        assert_eq!(h("LQFP-64_10x10mm_P0.5mm"), Some(1.6));
        assert_eq!(h("PinHeader_2x05"), None);
        assert_eq!(h("SolderJumper-2_P1.3mm"), None);
        assert_eq!(h("SODIMM-200"), None);
        assert_eq!(h("Socket"), None);
        assert_eq!(h("USB_C_Receptacle"), None);
    }
}
