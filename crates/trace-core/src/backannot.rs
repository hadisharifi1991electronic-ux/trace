//! Back annotation (Altium's Update Schematic from the PCB): designators
//! renumbered on the board by where the parts sit (positional
//! re-annotation), and values and footprints changed on the board, carried
//! to the sheets. Pin and gate swaps carry over through `swap`.

use crate::annotate::split;
use crate::edit::{Edit, Prims};
use crate::schematic::{Drawing, Sheet};
use crate::{Board, Side};
use std::collections::BTreeMap;

/// The order parts are numbered in on the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Rows from the top of the board, left to right in each row.
    AcrossThenDown,
    /// Columns from the left, top to bottom in each column.
    DownThenAcross,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Positional {
    pub order: Order,
    /// Parts within this of each other (mil) share a row or column.
    pub band_mil: f64,
    /// Top side first, then the bottom (else both sides together).
    pub by_side: bool,
    pub start: u32,
}

impl Default for Positional {
    fn default() -> Self {
        Positional {
            order: Order::AcrossThenDown,
            band_mil: 200.0,
            by_side: true,
            start: 1,
        }
    }
}

/// New designators for every numbered part by where it sits: old -> new,
/// only those that change. Parts of each prefix (R, C, U...) are numbered
/// from `start` on in the order asked.
pub fn positional(board: &Board, goal: &Positional) -> BTreeMap<String, String> {
    let mut by_prefix: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, c) in board.components.iter().enumerate() {
        let (prefix, n) = split(&c.designator);
        if n.is_some() && !prefix.is_empty() {
            by_prefix.entry(prefix).or_default().push(i);
        }
    }
    let band = goal.band_mil.max(1.0);
    let mut out = BTreeMap::new();
    for (prefix, mut parts) in by_prefix {
        let key = |i: usize| {
            let c = &board.components[i];
            let (x, y) = (c.x.mil(), c.y.mil());
            let side = u8::from(goal.by_side && c.side == Side::Bottom);
            // Rows from the top (y grows up), columns from the left.
            let (lane, along) = match goal.order {
                Order::AcrossThenDown => ((-y / band).floor() as i64, x),
                Order::DownThenAcross => ((x / band).floor() as i64, -y),
            };
            (side, lane, along)
        };
        parts.sort_by(|&a, &b| {
            let (ka, kb) = (key(a), key(b));
            ka.0.cmp(&kb.0)
                .then(ka.1.cmp(&kb.1))
                .then(ka.2.total_cmp(&kb.2))
        });
        for (k, &i) in parts.iter().enumerate() {
            let old = &board.components[i].designator;
            let new = format!("{prefix}{}", goal.start + k as u32);
            if &new != old {
                out.insert(old.clone(), new);
            }
        }
    }
    out
}

/// The board with its parts renamed (old -> new, all at once), as one
/// edit; `None` when nothing changes.
pub fn rename_board(board: &Board, renames: &BTreeMap<String, String>) -> Option<Edit> {
    if renames.is_empty() {
        return None;
    }
    let names: Vec<(usize, String, String)> = board
        .components
        .iter()
        .enumerate()
        .filter_map(|(i, c)| Some((i, c.designator.clone(), renames.get(&c.designator)?.clone())))
        .collect();
    if names.is_empty() {
        return None;
    }
    // Their labels are written anew.
    let mut b = board.clone();
    crate::edit::apply_all(&mut b, &crate::part_text::relabel(board, &names));
    for (i, _, to) in names {
        b.components[i].designator = to;
    }
    Some(Edit::Parts {
        before: Box::new(Prims::of(board)),
        after: Box::new(Prims::of(&b)),
        area: None,
    })
}

/// A change the board makes to the sheets.
#[derive(Clone, Debug, PartialEq)]
pub enum BackChange {
    Rename {
        from: String,
        to: String,
    },
    Value {
        part: String,
        from: String,
        to: String,
    },
    Footprint {
        part: String,
        from: String,
        to: String,
    },
}

impl BackChange {
    pub fn describe(&self) -> String {
        match self {
            BackChange::Rename { from, to } => format!("Rename {from} to {to}"),
            BackChange::Value { part, from, to } => {
                format!("{part}: value {from} -> {to}")
            }
            BackChange::Footprint { part, from, to } => {
                format!("{part}: footprint {from} -> {to}")
            }
        }
    }
}

/// The part's value on the board: its Value parameter, else Comment.
fn board_value(c: &crate::Component) -> Option<&str> {
    c.param(&["Value", "Comment"])
        .filter(|v| !v.is_empty() && !v.starts_with('='))
}

/// What the sheets need to match the board: `renames` (old -> new, made
/// on the board) for parts the sheets have, then each part's value and
/// footprint where the board's differs. Parts are matched by designator
/// (the sheet's old one for renamed parts).
pub fn changes(
    board: &Board,
    sheets: &[&Sheet],
    renames: &BTreeMap<String, String>,
) -> Vec<BackChange> {
    // First symbol of each designator on the sheets.
    let mut sym: BTreeMap<&str, &crate::schematic::Symbol> = BTreeMap::new();
    for s in sheets {
        for p in &s.drawing.parts {
            if let Some(y) = s.symbols.get(p.symbol) {
                sym.entry(p.designator.as_str()).or_insert(y);
            }
        }
    }
    let mut out: Vec<BackChange> = renames
        .iter()
        .filter(|(from, _)| sym.contains_key(from.as_str()))
        .map(|(from, to)| BackChange::Rename {
            from: from.clone(),
            to: to.clone(),
        })
        .collect();
    let old_of: BTreeMap<&str, &str> = renames
        .iter()
        .map(|(a, b)| (b.as_str(), a.as_str()))
        .collect();
    for c in &board.components {
        let on_sheet = old_of
            .get(c.designator.as_str())
            .copied()
            .unwrap_or(&c.designator);
        let Some(y) = sym.get(on_sheet) else {
            continue;
        };
        if let Some(v) = board_value(c) {
            let had = y.value.clone().unwrap_or_default();
            if had != v {
                out.push(BackChange::Value {
                    part: c.designator.clone(),
                    from: had,
                    to: v.to_string(),
                });
            }
        }
        if !c.footprint.is_empty() && !y.footprint.is_empty() && y.footprint != c.footprint {
            out.push(BackChange::Footprint {
                part: c.designator.clone(),
                from: y.footprint.clone(),
                to: c.footprint.clone(),
            });
        }
    }
    out
}

/// Renames parts on a drawing, all at once (old -> new): returns how many
/// parts changed.
pub fn rename_drawing(d: &mut Drawing, renames: &BTreeMap<String, String>) -> usize {
    let todo: Vec<(usize, String)> = d
        .parts
        .iter()
        .enumerate()
        .filter_map(|(i, p)| renames.get(&p.designator).map(|to| (i, to.clone())))
        .collect();
    for (i, to) in &todo {
        d.rename_part(*i, to);
    }
    todo.len()
}

/// Applies `changes` to one sheet: returns how many were made there.
pub fn apply(sheet: &mut Sheet, changes: &[BackChange]) -> usize {
    let renames: BTreeMap<String, String> = changes
        .iter()
        .filter_map(|c| match c {
            BackChange::Rename { from, to } => Some((from.clone(), to.clone())),
            _ => None,
        })
        .collect();
    let mut n = 0;
    // Symbols follow their parts' new names.
    for p in &sheet.drawing.parts {
        if let (Some(to), Some(y)) = (renames.get(&p.designator), sheet.symbols.get_mut(p.symbol)) {
            y.designator = to.clone();
        }
    }
    n += rename_drawing(&mut sheet.drawing, &renames);
    for c in changes {
        match c {
            BackChange::Value { part, to, .. } => {
                let idx: Vec<usize> = (0..sheet.drawing.parts.len())
                    .filter(|&i| &sheet.drawing.parts[i].designator == part)
                    .collect();
                for i in idx {
                    sheet.set_value(i, to);
                    n += 1;
                }
            }
            BackChange::Footprint { part, to, .. } => {
                for p in &sheet.drawing.parts {
                    if &p.designator == part {
                        if let Some(y) = sheet.symbols.get_mut(p.symbol) {
                            y.footprint = to.clone();
                            n += 1;
                        }
                    }
                }
            }
            BackChange::Rename { .. } => {}
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::{SchPart, Symbol};
    use crate::{Component, Length};

    fn comp(d: &str, x: f64, y: f64, side: Side) -> Component {
        Component {
            designator: d.into(),
            footprint: "0402".into(),
            library_ref: None,
            x: Length::from_mil(x),
            y: Length::from_mil(y),
            rotation_deg: 0.0,
            side,
            sheet: None,
            params: Default::default(),
            locked: false,
        }
    }

    #[test]
    fn positional_numbers_rows_from_the_top_then_the_bottom_side() {
        let mut b = Board {
            components: vec![
                comp("R7", 100.0, 100.0, Side::Top),
                comp("R3", 900.0, 1000.0, Side::Top),
                comp("R1", 100.0, 1020.0, Side::Top),
                comp("R9", 0.0, 2000.0, Side::Bottom),
                comp("C4", 0.0, 0.0, Side::Top),
                comp("U?", 0.0, 0.0, Side::Top),
            ],
            ..Default::default()
        };
        let r = positional(&b, &Positional::default());
        // Top row: R1 (left) then R3; then R7; the bottom part last.
        assert_eq!(r.get("R3").map(String::as_str), Some("R2"));
        assert_eq!(r.get("R7").map(String::as_str), Some("R3"));
        assert_eq!(r.get("R9").map(String::as_str), Some("R4"));
        assert_eq!(r.get("C4").map(String::as_str), Some("C1"));
        assert!(!r.contains_key("R1") && !r.contains_key("U?"));
        let e = rename_board(&b, &r).unwrap();
        e.apply(&mut b);
        let names: Vec<_> = b.components.iter().map(|c| c.designator.as_str()).collect();
        assert_eq!(names, ["R3", "R2", "R1", "R4", "C1", "U?"]);
    }

    #[test]
    fn the_sheets_follow_the_board() {
        let mut s = Sheet::default();
        for (d, v) in [("R1", "10k"), ("R2", "1k")] {
            s.symbols.push(Symbol {
                designator: d.into(),
                value: Some(v.into()),
                footprint: "0402".into(),
                ..Default::default()
            });
            s.drawing.parts.push(SchPart {
                designator: d.into(),
                symbol: s.symbols.len() - 1,
                ..Default::default()
            });
        }
        let mut r2 = comp("R1", 0.0, 0.0, Side::Top);
        r2.params.insert("Value".into(), "4k7".into());
        r2.footprint = "0603".into();
        let b = Board {
            components: vec![r2, comp("R2", 0.0, 0.0, Side::Top)],
            ..Default::default()
        };
        // The board swapped the two names: R1 there is R2 on the sheet.
        let renames: BTreeMap<String, String> = [
            ("R1".to_string(), "R2".to_string()),
            ("R2".to_string(), "R1".to_string()),
        ]
        .into();
        let ch = changes(&b, &[&s], &renames);
        assert_eq!(ch.len(), 4, "{ch:?}");
        assert!(ch.contains(&BackChange::Value {
            part: "R1".into(),
            from: "1k".into(),
            to: "4k7".into()
        }));
        apply(&mut s, &ch);
        let by: BTreeMap<_, _> = s
            .drawing
            .parts
            .iter()
            .map(|p| (p.designator.clone(), s.symbols[p.symbol].clone()))
            .collect();
        assert_eq!(by["R1"].value.as_deref(), Some("4k7"));
        assert_eq!(by["R1"].footprint, "0603");
        assert_eq!(by["R2"].value.as_deref(), Some("10k"));
        assert_eq!(by["R1"].designator, "R1");
        // Nothing left to do.
        let b2 = b.clone();
        assert!(changes(&b2, &[&s], &BTreeMap::new()).is_empty());
    }
}
