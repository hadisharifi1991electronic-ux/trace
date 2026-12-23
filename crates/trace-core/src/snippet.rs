//! Snippets (Altium's): a copied selection (parts with their drawing,
//! tracks, arcs and vias) saved under a name in a `.tracesnip` file
//! (JSON), to place on any board later. Parts come without nets, as a
//! paste does; parts' STEP models stay with the board they came from
//! (extruded bodies come along).

use crate::select::{copy, Clip, Sel};
use crate::Board;
use serde::{Deserialize, Serialize};

pub const EXT: &str = "tracesnip";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snippet {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub clip: Clip,
}

impl Snippet {
    /// The selection as a snippet.
    pub fn of(board: &Board, sel: &Sel, name: &str) -> Result<Snippet, String> {
        let mut clip = copy(board, sel);
        if clip.is_empty() {
            return Err("select something to keep as a snippet".into());
        }
        for p in &mut clip.parts {
            p.bodies.retain(|b| b.extruded.is_some());
            for b in &mut p.bodies {
                b.model = u32::MAX;
            }
        }
        // Copper away from a part is put back on no net when placed with
        // parts; alone it keeps its net only if the board has one by that
        // index, so drop nets here: a snippet does not know the board.
        let none = |n: &mut Option<u32>| *n = None;
        for t in &mut clip.tracks {
            none(&mut t.net);
        }
        for a in &mut clip.arcs {
            none(&mut a.net);
        }
        for v in &mut clip.vias {
            none(&mut v.net);
        }
        Ok(Snippet {
            name: name.trim().to_string(),
            description: String::new(),
            clip,
        })
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Result<Snippet, String> {
        serde_json::from_str(text).map_err(|e| format!("not a snippet: {e}"))
    }

    /// What it holds, for lists.
    pub fn describe(&self) -> String {
        let c = &self.clip;
        let mut parts = Vec::new();
        for (n, what) in [
            (c.parts.len(), "parts"),
            (c.tracks.len(), "tracks"),
            (c.arcs.len(), "arcs"),
            (c.vias.len(), "vias"),
        ] {
            if n > 0 {
                parts.push(format!("{n} {what}"));
            }
        }
        parts.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    #[test]
    fn a_snippet_saves_and_places_without_nets() {
        let mut b = Board::default();
        b.nets.push(Net {
            name: "N".into(),
            pieces: 1,
            ..Default::default()
        });
        b.components.push(Component {
            designator: "R1".into(),
            footprint: "0402".into(),
            library_ref: None,
            x: Length::from_mil(100.0),
            y: Length::from_mil(100.0),
            rotation_deg: 0.0,
            side: Side::Top,
            sheet: None,
            params: Default::default(),
            locked: false,
        });
        b.geometry.pads.push(Pad {
            layer: LayerRef::Copper(0),
            net: Some(0),
            component: Some(0),
            name: "1".into(),
            at: Point::mil(100.0, 100.0),
            size_x: Length::from_mil(20.0),
            size_y: Length::from_mil(20.0),
            hole: Length(0),
            shape: PadShape::Rect,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        });
        b.geometry.tracks.push(Track {
            layer: LayerRef::Copper(0),
            net: Some(0),
            start: Point::mil(100.0, 100.0),
            end: Point::mil(300.0, 100.0),
            width: Length::from_mil(8.0),
            component: None,
            text: false,
        });
        let sel = Sel {
            parts: [0].into(),
            tracks: [0].into(),
            ..Default::default()
        };
        let s = Snippet::of(&b, &sel, " Divider ").unwrap();
        assert_eq!(s.name, "Divider");
        assert_eq!(s.describe(), "1 parts, 1 tracks");
        let back = Snippet::from_json(&s.to_json()).unwrap();
        assert_eq!(back.clip.parts.len(), 1);
        assert_eq!(back.clip.tracks[0].net, None);
        let p = crate::select::paste(&b, &back.clip, [1000.0, 1000.0], true);
        let mut after = b.clone();
        for e in &p.edits {
            e.apply(&mut after);
        }
        assert_eq!(after.components.len(), 2);
        assert_eq!(after.components[1].designator, "R2");
        assert!(Snippet::of(&b, &Sel::default(), "x").is_err());
    }
}
