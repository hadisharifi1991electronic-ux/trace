//! The cross-section where a board has no records of it: from the topology
//! texts its constraints carry, or from the chart Allegro draws beside the
//! board.

use crate::blocks::StackRecord;

/// The value in quotes after `(key "` in `s`.
fn quoted<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let at = s.find(&format!("({key} \""))? + key.len() + 3;
    let rest = &s[at..];
    Some(&rest[..rest.find('"')?])
}

/// The cross-section inside a topology text, where its copper layers are the
/// board's own, in order. (A text can also hold an old board's.)
pub fn from_topology(text: &str, names: &[String]) -> Option<Vec<StackRecord>> {
    let mut rest = text;
    while let Some(i) = rest.find("(CrossSections ") {
        rest = &rest[i + 15..];
        let end = rest.find("(CrossSections ").unwrap_or(rest.len());
        if let Some(r) = one_topology(&rest[..end], names) {
            return Some(r);
        }
    }
    None
}

fn one_topology(text: &str, names: &[String]) -> Option<Vec<StackRecord>> {
    let mut out: Vec<StackRecord> = Vec::new();
    let mut copper = 0;
    // Each layer: ("name" (layerType "KIND") (material "…") …)
    let starts: Vec<usize> = text
        .match_indices("(layerType \"")
        .map(|(i, _)| i)
        .collect();
    for (k, &at) in starts.iter().enumerate() {
        let body = &text[at..starts.get(k + 1).copied().unwrap_or(text.len())];
        let kind = quoted(body, "layerType")?.to_ascii_uppercase();
        let name = text[..at]
            .trim_end()
            .strip_suffix('"')?
            .rsplit('"')
            .next()?;
        let metal = matches!(kind.as_str(), "CONDUCTOR" | "PLANE");
        if metal {
            if !names.get(copper)?.eq_ignore_ascii_case(name) {
                return None;
            }
            copper += 1;
        }
        let get = |key| quoted(body, key).unwrap_or("").to_string();
        out.push(StackRecord {
            copper: metal.then(|| (copper - 1) as u8),
            plane: kind == "PLANE",
            position: k as u32,
            material: get("material"),
            thickness: get("thickness"),
            conductivity: get("elecCondVal"),
            er: get("dielectricConstant"),
            loss_tangent: get("lossTangent"),
            at_10ghz: false,
            kind,
        });
        if copper == names.len() && !metal {
            // Below the last copper only mask and air are left.
            if out.last().is_some_and(|r| r.kind == "SURFACE") {
                break;
            }
        }
    }
    (copper == names.len()).then_some(out)
}

/// The cross-section from its drawn chart: texts such as
/// ` L3 CONDUCTOR - COPPER 0.6 MIL` and `* DIELECTRIC - 370HR 3 MIL`,
/// each with where it stands. `coppers`: how many copper layers it must have.
pub fn from_chart(texts: &[((i32, i32), &str)], coppers: usize) -> Option<Vec<StackRecord>> {
    let mut rows: Vec<((i32, i32), Option<usize>, StackRecord)> = Vec::new();
    for (at, text) in texts {
        let Some((head, tail)) = text.trim().split_once(" - ") else {
            continue;
        };
        let mut head = head.split_whitespace();
        let (Some(tag), Some(kind), None) = (head.next(), head.next(), head.next()) else {
            continue;
        };
        let kind = kind.to_ascii_uppercase();
        let layer = tag.strip_prefix('L').and_then(|n| n.parse::<usize>().ok());
        let metal = matches!(kind.as_str(), "CONDUCTOR" | "PLANE");
        if metal != layer.is_some()
            || !(metal || tag == "*" && matches!(kind.as_str(), "DIELECTRIC" | "SURFACE"))
        {
            continue;
        }
        let words: Vec<&str> = tail.split_whitespace().collect();
        let [material @ .., thick, unit] = words.as_slice() else {
            continue;
        };
        if thick.parse::<f64>().is_err() {
            continue;
        }
        rows.push((
            *at,
            layer,
            StackRecord {
                copper: layer.and_then(|n| n.checked_sub(1)).map(|n| n as u8),
                plane: kind == "PLANE",
                material: material.join(" "),
                thickness: format!("{thick} {unit}"),
                kind,
                ..Default::default()
            },
        ));
    }
    // One under the other, either way up; the layer numbers tell which.
    let span = |f: fn(&(i32, i32)) -> i32| {
        let v = || rows.iter().map(|r| f(&r.0) as i64);
        v().max().unwrap_or(0) - v().min().unwrap_or(0)
    };
    if span(|p| p.1) >= span(|p| p.0) {
        rows.sort_by_key(|r| r.0 .1);
    } else {
        rows.sort_by_key(|r| r.0 .0);
    }
    let mut order: Vec<usize> = rows.iter().filter_map(|r| r.1).collect();
    if order.first() > order.last() {
        rows.reverse();
        order.reverse();
    }
    if !order.iter().copied().eq(1..=coppers) {
        return None;
    }
    let mut out: Vec<StackRecord> = rows.into_iter().map(|r| r.2).collect();
    for (i, r) in out.iter_mut().enumerate() {
        r.position = i as u32;
        // The chart has no permittivity: the maker's own for that laminate.
        if let Some((er, df)) = laminate(&r.material).filter(|_| r.kind == "DIELECTRIC") {
            r.er = er.to_string();
            r.loss_tangent = df.to_string();
            r.at_10ghz = true;
        }
    }
    Some(out)
}

/// Nominal permittivity and loss tangent at 10 GHz of common laminates, from
/// their makers' data sheets.
pub fn laminate(name: &str) -> Option<(f64, f64)> {
    let plain: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_uppercase();
    [
        ("ITERAMT40", 3.45, 0.0031),
        ("TACHYON100G", 3.02, 0.0021),
        ("ASTRAMT77", 3.0, 0.0017),
        ("370HR", 3.92, 0.025),
        ("RO4350B", 3.48, 0.0037),
        ("RO4003C", 3.38, 0.0027),
        ("RO3003", 3.0, 0.001),
    ]
    .into_iter()
    .find(|(n, ..)| plain.contains(n))
    .map(|(_, e, d)| (e, d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_topology_text_gives_the_cross_section() {
        let layer = |n: &str, k: &str, m: &str, t: &str, e: &str| {
            format!("(\"{n}\" (layerType \"{k}\") (material \"{m}\") (thickness \"{t}\") (dielectricConstant \"{e}\") (lossTangent \"0.002\"))")
        };
        let text = format!(
            "(SKIDL (CrossSections (\"x\" (Layers {} {} {} {} {}))))",
            layer("", "SURFACE", "AIR", "0 mil", "1"),
            layer("TOP", "CONDUCTOR", "COPPER", "2 mil", "4.5"),
            layer("", "DIELECTRIC", "T-CORE", "3.5 mil", "3.02"),
            layer("BOTTOM", "PLANE", "COPPER", "0.6 mil", "4.5"),
            layer("", "SURFACE", "AIR", "0 mil", "1"),
        );
        let names = ["TOP".to_string(), "Bottom".to_string()];
        let r = from_topology(&text, &names).unwrap();
        assert_eq!(r.len(), 5);
        assert_eq!((r[1].copper, r[3].copper), (Some(0), Some(1)));
        assert_eq!(
            (&*r[2].thickness, &*r[2].er, &*r[2].loss_tangent),
            ("3.5 mil", "3.02", "0.002")
        );
        // Another board's layers are not this one's.
        assert!(from_topology(&text, &["TOP".into(), "L2".into()]).is_none());
    }

    #[test]
    fn a_drawn_chart_gives_the_cross_section() {
        let t = [
            ((5, 10), " L2 CONDUCTOR - COPPER 0.6 MIL"),
            ((5, 0), "TOTAL THICKNESS 6.1 MIL"),
            ((5, 30), " L1 CONDUCTOR - PLATED_COPPER_FOIL 1.75 MIL"),
            ((5, 20), "   * DIELECTRIC - I-TERA_MT40 3.5 MIL"),
            ((5, 40), "   * SURFACE - AIR 0 MIL"),
        ];
        let r = from_chart(&t, 2).unwrap();
        let kinds: Vec<_> = r.iter().map(|r| r.copper).collect();
        assert_eq!(kinds, [None, Some(0), None, Some(1)]);
        assert_eq!((&*r[2].thickness, &*r[2].er), ("3.5 MIL", "3.45"));
        assert!(from_chart(&t, 3).is_none());
    }
}
