//! The Parameter Manager (Altium's): every part on the sheets in one
//! table, its value, footprint and description edited there, with a find
//! and replace down one column.

use crate::Sheet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Field {
    Value,
    Footprint,
    Description,
}

impl Field {
    pub const ALL: [Field; 3] = [Field::Value, Field::Footprint, Field::Description];

    pub fn label(self) -> &'static str {
        match self {
            Field::Value => "Value",
            Field::Footprint => "Footprint",
            Field::Description => "Description",
        }
    }
}

/// One part of one sheet (the parts of a multi-part component are one).
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Index of the sheet in the list given to `rows`.
    pub sheet: usize,
    pub designator: String,
    pub library_ref: String,
    pub value: String,
    pub footprint: String,
    pub description: String,
}

impl Row {
    pub fn get(&self, f: Field) -> &str {
        match f {
            Field::Value => &self.value,
            Field::Footprint => &self.footprint,
            Field::Description => &self.description,
        }
    }

    pub fn get_mut(&mut self, f: Field) -> &mut String {
        match f {
            Field::Value => &mut self.value,
            Field::Footprint => &mut self.footprint,
            Field::Description => &mut self.description,
        }
    }
}

/// The parts of `sheets`, by sheet then designator.
pub fn rows(sheets: &[Option<&Sheet>]) -> Vec<Row> {
    let mut out = Vec::new();
    for (si, sh) in sheets.iter().enumerate() {
        let Some(sh) = sh else { continue };
        let mut seen = std::collections::HashSet::new();
        for p in &sh.drawing.parts {
            if !seen.insert(p.designator.clone()) {
                continue;
            }
            let Some(y) = sh.symbols.get(p.symbol) else {
                continue;
            };
            out.push(Row {
                sheet: si,
                designator: p.designator.clone(),
                library_ref: y.library_ref.clone(),
                value: y.value.clone().unwrap_or_default(),
                footprint: y.footprint.clone(),
                description: y.description.clone(),
            });
        }
    }
    out.sort_by(|a, b| {
        a.sheet
            .cmp(&b.sheet)
            .then_with(|| crate::variant::natural(&a.designator, &b.designator))
    });
    out
}

/// Sets `field` of part `designator` (every one of its parts) on `sheet`;
/// the value drawn beside the part changes with it. Returns how many
/// symbols changed.
pub fn set(sheet: &mut Sheet, designator: &str, field: Field, to: &str) -> usize {
    let idx: Vec<usize> = (0..sheet.drawing.parts.len())
        .filter(|&i| sheet.drawing.parts[i].designator == designator)
        .collect();
    let mut n = 0;
    for i in idx {
        let Some(s) = sheet.drawing.parts.get(i).map(|p| p.symbol) else {
            continue;
        };
        let Some(y) = sheet.symbols.get_mut(s) else {
            continue;
        };
        match field {
            Field::Value => {
                if y.value.as_deref().unwrap_or("") != to {
                    sheet.set_value(i, to);
                    n += 1;
                }
            }
            Field::Footprint => {
                if y.footprint != to {
                    y.footprint = to.to_string();
                    n += 1;
                }
            }
            Field::Description => {
                if y.description != to {
                    y.description = to.to_string();
                    n += 1;
                }
            }
        }
    }
    n
}

/// `text` with `find` replaced by `with`: every occurrence, or with
/// `whole` only when it is the whole text. None when nothing matched
/// (an empty `find` matches only an empty text).
pub fn replace(text: &str, find: &str, with: &str, whole: bool) -> Option<String> {
    if find.is_empty() || whole {
        return (text == find).then(|| with.to_string());
    }
    text.contains(find).then(|| text.replace(find, with))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::{SchPart, SchText, Symbol};

    #[test]
    fn edit_values_and_footprints_in_one_table() {
        let mut sh = Sheet::default();
        for (d, v) in [("R10", "10k"), ("R2", "10k"), ("C1", "100n")] {
            sh.symbols.push(Symbol {
                designator: d.into(),
                value: Some(v.into()),
                footprint: "0402".into(),
                ..Default::default()
            });
            let i = sh.symbols.len() - 1;
            sh.drawing.parts.push(SchPart {
                designator: d.into(),
                symbol: i,
                ..Default::default()
            });
            sh.drawing.texts.push(SchText {
                at: Default::default(),
                text: v.into(),
                size: 50.0,
                color: Default::default(),
                rot: 0,
                just: 0,
                bold: false,
                italic: false,
                wrap: None,
                part: Some(i as u32),
            });
        }
        let r = rows(&[None, Some(&sh)]);
        let names: Vec<&str> = r.iter().map(|r| r.designator.as_str()).collect();
        assert_eq!(names, ["C1", "R2", "R10"]);
        assert!(r.iter().all(|r| r.sheet == 1));
        // Every 10k becomes 4k7, and the drawn value with it.
        for row in r.iter().filter(|r| r.value == "10k") {
            assert_eq!(set(&mut sh, &row.designator, Field::Value, "4k7"), 1);
        }
        assert_eq!(sh.symbols[0].value.as_deref(), Some("4k7"));
        assert_eq!(sh.drawing.texts[1].text, "4k7");
        assert_eq!(set(&mut sh, "C1", Field::Footprint, "0603"), 1);
        assert_eq!(set(&mut sh, "C1", Field::Footprint, "0603"), 0);
        assert_eq!(sh.symbols[2].footprint, "0603");
        assert_eq!(
            replace("RES 0402", "0402", "0603", false).as_deref(),
            Some("RES 0603")
        );
        assert_eq!(replace("RES 0402", "0402", "0603", true), None);
        assert_eq!(replace("", "", "x", false).as_deref(), Some("x"));
    }
}
