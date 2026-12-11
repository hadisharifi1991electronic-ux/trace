//! An LTspice schematic (`.asc`) from a SPICE deck: R, C, L, D, Q, M and
//! V/I sources become LTspice's own symbols in a grid, each pin joined to
//! its net by a net label (FLAG; ground is LTspice's ground). Everything
//! else (subcircuits, switches, controlled sources, the loop injection)
//! goes on the sheet as SPICE directives, as do the analysis and the
//! model lines, so the sheet simulates as the deck does.

use crate::spice::{Analysis, Deck, Options, Sim};

/// An LTspice symbol and its pins' offsets from its origin (rotation R0),
/// in the order the deck lists the element's nodes.
fn symbol(kind: char, nodes: usize) -> Option<(&'static str, &'static [(i32, i32)])> {
    Some(match (kind, nodes) {
        ('R', 2) => ("res", &[(16, 16), (16, 96)]),
        ('C', 2) => ("cap", &[(16, 0), (16, 64)]),
        ('L', 2) => ("ind", &[(16, 16), (16, 96)]),
        ('D', 2) => ("diode", &[(16, 0), (16, 64)]),
        ('V', 2) => ("voltage", &[(0, 16), (0, 96)]),
        ('I', 2) => ("current", &[(0, 0), (0, 80)]),
        // Collector, base, emitter; drain, gate, source.
        ('Q', 3) => ("npn", &[(64, 0), (0, 48), (64, 96)]),
        ('M', 3) => ("nmos", &[(48, 0), (0, 80), (48, 96)]),
        _ => return None,
    })
}

/// Grid pitch and parts a row.
const DX: i32 = 240;
const DY: i32 = 224;
const ROW: i32 = 8;

/// The LTspice schematic for `deck` (built for LTspice: parasitics on
/// the element lines) and its analysis.
pub fn to_asc(deck: &Deck) -> String {
    let mut parts = Vec::new();
    let mut directives = Vec::new();
    for (i, line) in deck.text.lines().enumerate() {
        let l = line.trim();
        if i == 0 || l.is_empty() || l.starts_with('*') || l.eq_ignore_ascii_case(".end") {
            continue;
        }
        if l.starts_with('.') || l.starts_with('+') {
            directives.push(l.to_string());
            continue;
        }
        let w: Vec<&str> = l.split_whitespace().collect();
        let name = w[0];
        let placed = deck
            .placed
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name));
        let kind = name.chars().next().unwrap_or(' ').to_ascii_uppercase();
        match placed.and_then(|p| symbol(kind, p.nodes.len()).map(|s| (p, s))) {
            Some((p, (sym, pins))) if w.len() > p.nodes.len() => {
                let value = w[1 + p.nodes.len()..].join(" ");
                parts.push((name.to_string(), sym, pins, p.nodes.clone(), value));
            }
            _ => directives.push(l.to_string()),
        }
    }
    // Each part is DX wide, or wider for a long value (a PULSE source's
    // text would run over its neighbour), rows of ROW parts.
    let mut at = Vec::new();
    let (mut x, mut wide) = (0, 0);
    for (k, p) in parts.iter().enumerate() {
        if k as i32 % ROW == 0 {
            x = 0;
        }
        at.push((x, (k as i32 / ROW) * DY));
        x += DX.max((112 + 11 * p.4.len() as i32 + 15) / 16 * 16);
        wide = wide.max(x);
    }
    let mut s = String::from("Version 4\n");
    let rows = (parts.len() as i32 + ROW - 1) / ROW;
    let h = rows * DY + 64 + 32 * directives.len() as i32;
    s += &format!("SHEET 1 {} {}\n", wide.max(ROW * DX) + 64, h.max(680));
    for ((name, sym, pins, nodes, value), &(x, y)) in parts.iter().zip(&at) {
        for ((dx, dy), n) in pins.iter().zip(nodes) {
            s += &format!("FLAG {} {} {}\n", x + dx, y + dy, flag(n));
        }
        s += &format!("SYMBOL {sym} {x} {y} R0\n");
        s += &format!("SYMATTR InstName {name}\n");
        s += &format!("SYMATTR Value {value}\n");
    }
    for (i, d) in directives.iter().enumerate() {
        s += &format!(
            "TEXT 0 {} Left 2 !{}\n",
            rows * DY + 48 + 32 * i as i32,
            d.replace('\n', "\\n")
        );
    }
    s
}

/// A net name as a FLAG: ground is LTspice's `0`.
fn flag(n: &str) -> &str {
    if crate::spice::is_ground(n) {
        "0"
    } else {
        n
    }
}

/// The sheets as an LTspice schematic: the deck built for LTspice with
/// these options, then laid out.
pub fn sheets_to_asc(
    title: &str,
    sheets: &[&crate::Sheet],
    names: Option<&[&str]>,
    scope: crate::hier::Scope,
    analysis: &Analysis,
    opts: &Options,
) -> (String, Deck) {
    let o = Options {
        sim: Sim::LTspice,
        ..opts.clone()
    };
    let d = crate::spice::deck_with(title, sheets, names, scope, analysis, &o);
    (to_asc(&d), d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spice::Placed;

    #[test]
    fn deck_to_ltspice_sheet() {
        let pl = |name: &str, nodes: &[&str]| Placed {
            designator: name.into(),
            name: name.into(),
            nodes: nodes.iter().map(|s| s.to_string()).collect(),
            value: None,
            text: String::new(),
            footprint: String::new(),
        };
        let d = Deck {
            text: "* t\nR1 OUT 0 10k\nC1 OUT 0 22u Rser=5m\nM1 SW G 0 Si4410DY\nXU1 VIN SW LT8610\nV1 VIN 0 DC 12\n.lib \"LT8610.sub\"\n.tran 0 1m\n.end\n".into(),
            placed: vec![
                pl("R1", &["OUT", "0"]),
                pl("C1", &["OUT", "0"]),
                pl("M1", &["SW", "G", "0"]),
                pl("V1", &["VIN", "0"]),
            ],
            ..Default::default()
        };
        let a = to_asc(&d);
        assert!(a.starts_with("Version 4\nSHEET 1 "));
        assert!(a.contains("SYMBOL res 0 0 R0\nSYMATTR InstName R1\nSYMATTR Value 10k\n"));
        assert!(a.contains("FLAG 16 16 OUT\nFLAG 16 96 0\n"));
        assert!(a.contains("SYMATTR Value 22u Rser=5m"));
        // M1 is third: x = 480; drain at +48, gate at +80 down.
        assert!(a.contains("FLAG 528 0 SW\nFLAG 480 80 G\nFLAG 528 96 0\nSYMBOL nmos 480 0 R0"));
        assert!(a.contains("SYMATTR Value DC 12"));
        assert!(a.contains("Left 2 !XU1 VIN SW LT8610\n"));
        assert!(a.contains("Left 2 !.lib \"LT8610.sub\"\n"));
        assert!(a.contains("Left 2 !.tran 0 1m\n"));
        assert!(!a.contains(".end"));
    }
}
