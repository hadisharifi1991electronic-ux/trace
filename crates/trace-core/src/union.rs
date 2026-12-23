//! Unions (Altium's): parts that move as one. A union is named and holds
//! its parts by designator; the board's own copper between them (tracks,
//! arcs and vias on their nets that lie wholly within the parts' extent)
//! goes along when it is picked.

use crate::select::Sel;
use crate::Board;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Union {
    pub name: String,
    pub parts: Vec<String>,
}

/// The union part `part` is in.
pub fn of_part(board: &Board, part: usize) -> Option<usize> {
    let d = &board.components.get(part)?.designator;
    board
        .unions
        .iter()
        .position(|u| u.parts.iter().any(|p| p == d))
}

/// Union `u` as a selection: its parts and the copper between them.
pub fn select(board: &Board, u: usize) -> Sel {
    let mut sel = Sel::default();
    let Some(un) = board.unions.get(u) else {
        return sel;
    };
    let names: BTreeSet<&str> = un.parts.iter().map(String::as_str).collect();
    for (i, c) in board.components.iter().enumerate() {
        if names.contains(c.designator.as_str()) {
            sel.parts.insert(i);
        }
    }
    let g = &board.geometry;
    // The parts' pads: their nets and their extent (mil).
    let mut nets = BTreeSet::new();
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for p in &g.pads {
        if p.component
            .is_some_and(|c| sel.parts.contains(&(c as usize)))
        {
            if let Some(n) = p.net {
                nets.insert(n);
            }
            let r = p.size_x.mil().max(p.size_y.mil()) / 2.0;
            let (x, y) = (p.at.x.mil(), p.at.y.mil());
            b = [
                b[0].min(x - r),
                b[1].min(y - r),
                b[2].max(x + r),
                b[3].max(y + r),
            ];
        }
    }
    if b[0] > b[2] {
        return sel;
    }
    let inside = |p: crate::Point| {
        let (x, y) = (p.x.mil(), p.y.mil());
        x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3]
    };
    let ours = |n: Option<u32>| n.is_some_and(|n| nets.contains(&n));
    for (i, t) in g.tracks.iter().enumerate() {
        if t.component.is_none() && ours(t.net) && inside(t.start) && inside(t.end) {
            sel.tracks.insert(i);
        }
    }
    let arc_end = |a: &crate::Arc, deg: f64| {
        let (s, c) = deg.to_radians().sin_cos();
        let r = a.radius.mil();
        crate::Point::mil(a.center.x.mil() + r * c, a.center.y.mil() + r * s)
    };
    for (i, a) in g.arcs.iter().enumerate() {
        if a.component.is_none()
            && ours(a.net)
            && inside(arc_end(a, a.start_deg))
            && inside(arc_end(a, a.end_deg))
        {
            sel.arcs.insert(i);
        }
    }
    for (i, v) in g.vias.iter().enumerate() {
        if ours(v.net) && inside(v.at) {
            sel.vias.insert(i);
        }
    }
    sel
}

/// The board's unions with one made of the selected parts (taking them out
/// of any union they were in; unions left with under two parts go).
pub fn make(board: &Board, sel: &Sel, name: &str) -> Result<Vec<Union>, String> {
    let parts: Vec<String> = sel
        .parts
        .iter()
        .filter_map(|&i| board.components.get(i).map(|c| c.designator.clone()))
        .collect();
    if parts.len() < 2 {
        return Err("select two parts or more to make a union".into());
    }
    let mut unions = leave(&board.unions, &parts);
    let name = if name.trim().is_empty() {
        let mut k = unions.len() + 1;
        while unions.iter().any(|u| u.name == format!("Union{k}")) {
            k += 1;
        }
        format!("Union{k}")
    } else {
        name.trim().to_string()
    };
    unions.push(Union { name, parts });
    Ok(unions)
}

/// The unions with `parts` taken out of them.
pub fn leave(unions: &[Union], parts: &[String]) -> Vec<Union> {
    unions
        .iter()
        .map(|u| Union {
            name: u.name.clone(),
            parts: u
                .parts
                .iter()
                .filter(|p| !parts.contains(p))
                .cloned()
                .collect(),
        })
        .filter(|u| u.parts.len() >= 2)
        .collect()
}

/// Designators renamed: unions follow.
pub fn rename(board: &mut Board, renames: &std::collections::BTreeMap<String, String>) {
    board.unions = renamed(&board.unions, renames);
}

/// `unions` with their parts renamed.
pub fn renamed(
    unions: &[Union],
    renames: &std::collections::BTreeMap<String, String>,
) -> Vec<Union> {
    let mut out = unions.to_vec();
    for u in &mut out {
        for p in &mut u.parts {
            if let Some(n) = renames.get(p) {
                *p = n.clone();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    #[test]
    fn a_union_picks_its_parts_and_the_copper_between() {
        let mut b = Board::default();
        b.nets.push(Net {
            name: "N".into(),
            pieces: 1,
            ..Default::default()
        });
        for (d, x) in [("U1", 0.0), ("C1", 200.0), ("R1", 2000.0)] {
            b.components.push(Component {
                designator: d.into(),
                footprint: "X".into(),
                library_ref: None,
                x: Length::from_mil(x),
                y: Length(0),
                rotation_deg: 0.0,
                side: Side::Top,
                sheet: None,
                params: Default::default(),
                locked: false,
            });
        }
        for (c, x) in [(0u32, 0.0), (1, 200.0), (2, 2000.0)] {
            b.geometry.pads.push(Pad {
                layer: LayerRef::Copper(0),
                net: Some(0),
                component: Some(c),
                name: "1".into(),
                at: Point::mil(x, 0.0),
                size_x: Length::from_mil(40.0),
                size_y: Length::from_mil(40.0),
                hole: Length(0),
                shape: PadShape::Round,
                rotation_deg: 0.0,
                outline: Vec::new(),
                stack: Vec::new(),
                fab: Default::default(),
            });
        }
        let track = |x0: f64, x1: f64| Track {
            layer: LayerRef::Copper(0),
            net: Some(0),
            start: Point::mil(x0, 0.0),
            end: Point::mil(x1, 0.0),
            width: Length::from_mil(8.0),
            component: None,
            text: false,
        };
        b.geometry.tracks.push(track(0.0, 200.0));
        b.geometry.tracks.push(track(200.0, 2000.0));
        let sel = Sel {
            parts: [0, 1].into(),
            ..Default::default()
        };
        b.unions = make(&b, &sel, "").unwrap();
        assert_eq!(b.unions[0].name, "Union1");
        assert_eq!(of_part(&b, 1), Some(0));
        assert_eq!(of_part(&b, 2), None);
        let s = select(&b, 0);
        assert_eq!(s.parts, [0, 1].into());
        // The track between U1 and C1 comes; the one out to R1 does not.
        assert_eq!(s.tracks, [0].into());
        // A new union of C1 and R1 takes C1 away; the old one is left with
        // one part and goes.
        let sel = Sel {
            parts: [1, 2].into(),
            ..Default::default()
        };
        b.unions = make(&b, &sel, "Out").unwrap();
        assert_eq!(b.unions.len(), 1);
        assert_eq!(b.unions[0].parts, ["C1", "R1"]);
        assert!(make(&b, &Sel::default(), "x").is_err());
        // Undo puts the old union back, and the Output Job with it.
        let mut h = crate::edit::History::default();
        let before = b.unions.clone();
        h.apply(
            &mut b,
            "break",
            vec![
                crate::edit::Edit::Unions {
                    before: before.clone(),
                    after: Vec::new(),
                },
                crate::edit::Edit::OutputJob {
                    before: None,
                    after: Some(Box::default()),
                },
            ],
        );
        assert!(b.unions.is_empty() && b.output_job.is_some());
        h.undo(&mut b);
        assert_eq!(b.unions, before);
        assert!(b.output_job.is_none());
    }
}
