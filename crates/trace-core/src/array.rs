//! Copies of the selection in rows and columns, or round a circle.

use crate::edit::{apply_all, Edit, Prims};
use crate::select::{copy, paste, rotate, Pasted, Sel};
use crate::Board;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Array {
    /// Columns, rows, and the step between them (mil).
    Grid { n: [usize; 2], step: [f64; 2] },
    /// `n` in all about `centre`, `step` degrees apart, each turned to
    /// match when `turn`.
    Circle {
        n: usize,
        centre: [f64; 2],
        step: f64,
        turn: bool,
    },
}

impl Array {
    /// How many there are, the original counted.
    pub fn count(&self) -> usize {
        match *self {
            Array::Grid { n, .. } => n[0] * n[1],
            Array::Circle { n, .. } => n,
        }
    }

    /// Where copy `k` of something at `at` goes, and how far it is turned.
    fn place(&self, k: usize, at: [f64; 2]) -> ([f64; 2], f64) {
        match *self {
            Array::Grid { n, step } => {
                let (i, j) = ((k % n[0]) as f64, (k / n[0]) as f64);
                ([at[0] + i * step[0], at[1] + j * step[1]], 0.0)
            }
            Array::Circle {
                centre, step, turn, ..
            } => {
                let deg = step * k as f64;
                let (s, c) = deg.to_radians().sin_cos();
                let d = [at[0] - centre[0], at[1] - centre[1]];
                let to = [
                    centre[0] + c * d[0] - s * d[1],
                    centre[1] + s * d[0] + c * d[1],
                ];
                (to, if turn { deg } else { 0.0 })
            }
        }
    }
}

/// Copies the selection into an array, itself the first of it. Parts get
/// new designators and no nets; tracks, vias and pads keep theirs.
pub fn array(board: &Board, sel: &Sel, a: &Array) -> Pasted {
    let clip = copy(board, sel);
    let mut b = board.clone();
    let mut out = Pasted {
        edits: Vec::new(),
        sel: Sel::default(),
        renamed: Vec::new(),
    };
    for k in 1..a.count() {
        let (to, deg) = a.place(k, clip.origin);
        let p = paste(&b, &clip, to, true);
        apply_all(&mut b, &p.edits);
        out.edits.extend(p.edits);
        if deg != 0.0 {
            let e = rotate(&b, &p.sel, deg, Some(to));
            apply_all(&mut b, &e);
            out.edits.extend(e);
        }
        out.renamed.extend(p.renamed);
        out.sel.add(&p.sel);
    }
    if !clip.parts.is_empty() && !out.edits.is_empty() {
        // One change of every list, not one for each copy. Vias are not
        // in it.
        let notes = (board.geometry.notes != b.geometry.notes).then(|| Edit::Notes {
            before: board.geometry.notes.clone(),
            after: b.geometry.notes.clone(),
        });
        let area = out.sel.bounds(&b);
        out.edits
            .retain(|e| matches!(e, Edit::InsertVia { .. } | Edit::RemoveVia { .. }));
        out.edits.push(Edit::Parts {
            before: Box::new(Prims::of(board)),
            after: Box::new(Prims::of(&b)),
            area: area.map(|a| [a[0] - 50.0, a[1] - 50.0, a[2] + 50.0, a[3] + 50.0]),
        });
        out.edits.extend(notes);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::History;
    use crate::{Component, LayerRef, Length, Pad, Point, Track, Via};

    /// U1 with one pad at (1000, 0), a track and a via beside it.
    fn board() -> (Board, Sel) {
        let mut b = Board::default();
        b.components.push(Component {
            designator: "U1".into(),
            footprint: String::new(),
            library_ref: None,
            x: Length::from_mil(1000.0),
            y: Length(0),
            rotation_deg: 0.0,
            side: crate::Side::Top,
            sheet: None,
            params: Default::default(),
            locked: false,
        });
        b.nets.push(Default::default());
        let pad = Pad {
            layer: LayerRef::Copper(0),
            net: Some(0),
            component: Some(0),
            name: "1".into(),
            at: Point::mil(1000.0, 0.0),
            size_x: Length::from_mil(40.0),
            size_y: Length::from_mil(20.0),
            hole: Length(0),
            shape: crate::PadShape::Rect,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        };
        b.geometry.pads.push(pad);
        b.geometry.tracks.push(Track {
            layer: LayerRef::Copper(0),
            net: Some(0),
            start: Point::mil(1000.0, 0.0),
            end: Point::mil(1100.0, 0.0),
            width: Length::from_mil(10.0),
            component: None,
            text: false,
        });
        b.geometry.vias.push(Via {
            net: Some(0),
            from_layer: 0,
            to_layer: 1,
            at: Point::mil(1100.0, 0.0),
            diameter: Length::from_mil(20.0),
            hole: Length::from_mil(10.0),
            rings: Vec::new(),
            fab: Default::default(),
        });
        let sel = Sel {
            parts: [0].into(),
            tracks: [0].into(),
            vias: [0].into(),
            ..Sel::default()
        };
        (b, sel)
    }

    fn done(a: &Array) -> (Board, Pasted) {
        let (mut b, sel) = board();
        let was = b.clone();
        let p = array(&b, &sel, a);
        let mut h = History::default();
        h.apply(&mut b, "Array", p.edits.clone());
        let now = b.clone();
        h.undo(&mut b);
        let text = |b: &Board| format!("{:?}{:?}", b.geometry, b.components);
        assert_eq!(text(&b), text(&was));
        (now, p)
    }

    #[test]
    fn rows_and_columns() {
        let (b, p) = done(&Array::Grid {
            n: [3, 2],
            step: [500.0, -300.0],
        });
        let names: Vec<_> = b.components.iter().map(|c| c.designator.as_str()).collect();
        assert_eq!(names, ["U1", "U2", "U3", "U4", "U5", "U6"]);
        assert_eq!((p.sel.parts.len(), p.sel.vias.len()), (5, 5));
        assert_eq!(b.geometry.pads[5].at, Point::mil(2000.0, -300.0));
        assert_eq!(b.geometry.vias[5].at, Point::mil(2100.0, -300.0));
        assert_eq!(b.geometry.tracks.len(), 6);
    }

    #[test]
    fn round_a_circle() {
        let ring = |turn| Array::Circle {
            n: 4,
            centre: [0.0, 0.0],
            step: 90.0,
            turn,
        };
        let (b, _) = done(&ring(true));
        let near = |a: Point, x: f64, y: f64| {
            assert!((a.x.mil() - x).hypot(a.y.mil() - y) < 1e-3, "{a:?}");
        };
        near(b.geometry.pads[1].at, 0.0, 1000.0);
        near(b.geometry.vias[1].at, 0.0, 1100.0);
        near(b.geometry.vias[2].at, -1100.0, 0.0);
        assert_eq!(b.components[3].rotation_deg, 270.0);
        // Not turned: the group stays upright.
        let (b, _) = done(&ring(false));
        assert_eq!(b.components[3].rotation_deg, 0.0);
        let d = b.geometry.vias[1].at.x.mil() - b.geometry.pads[1].at.x.mil();
        assert!((d - 100.0).abs() < 1e-3);
    }
}
