//! Reversible changes to a board, and an undo history built from them.

use crate::place::Placement;
use crate::{Arc, Board, Component, Length, Net, Pad, Point, Polygon, Pour, Track, Via};

/// The board's parts and their primitives, as a whole: what an edit that
/// changes footprints swaps out and back.
#[derive(Clone, Debug, Default)]
pub struct Prims {
    pub pads: Vec<Pad>,
    pub tracks: Vec<Track>,
    pub arcs: Vec<Arc>,
    pub polygons: Vec<Polygon>,
    pub areas: Vec<Polygon>,
    pub cutouts: Vec<Polygon>,
    pub components: Vec<Component>,
    /// The parts' 3D bodies, when the edit changes them; `None` leaves the
    /// board's as they are.
    pub bodies: Option<Vec<crate::Body3d>>,
}

impl Prims {
    pub fn of(board: &Board) -> Prims {
        let g = &board.geometry;
        Prims {
            pads: g.pads.clone(),
            tracks: g.tracks.clone(),
            arcs: g.arcs.clone(),
            polygons: g.polygons.clone(),
            areas: g.areas.clone(),
            cutouts: g.cutouts.clone(),
            components: board.components.clone(),
            bodies: Some(g.bodies.clone()),
        }
    }

    fn put(&self, board: &mut Board) {
        let g = &mut board.geometry;
        g.pads = self.pads.clone();
        g.tracks = self.tracks.clone();
        g.arcs = self.arcs.clone();
        g.polygons = self.polygons.clone();
        g.areas = self.areas.clone();
        g.cutouts = self.cutouts.clone();
        if let Some(b) = &self.bodies {
            g.bodies = b.clone();
        }
        board.components = self.components.clone();
    }
}

/// The board's drawn shapes: pour outlines, copper areas (poured copper,
/// fixed regions, keepouts), pour cutouts and the board outline. What
/// drawing or editing a shape swaps out and back.
#[derive(Clone, Debug, Default)]
pub struct Shapes {
    pub pours: Vec<Pour>,
    pub polygons: Vec<Polygon>,
    pub cutouts: Vec<Polygon>,
    pub outline: Vec<Point>,
    pub slots: Vec<Vec<Point>>,
}

impl Shapes {
    pub fn of(board: &Board) -> Shapes {
        let g = &board.geometry;
        Shapes {
            pours: g.pours.clone(),
            polygons: g.polygons.clone(),
            cutouts: g.cutouts.clone(),
            outline: g.outline.clone(),
            slots: g.slots.clone(),
        }
    }

    fn put(&self, board: &mut Board) {
        let g = &mut board.geometry;
        g.pours = self.pours.clone();
        g.polygons = self.polygons.clone();
        g.cutouts = self.cutouts.clone();
        g.outline = self.outline.clone();
        g.slots = self.slots.clone();
    }
}

/// A board's edge plating, copper coins and enclosure, as one edit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mechanical {
    pub edge_plating: Vec<crate::EdgePlating>,
    pub coins: Vec<crate::Coin>,
    pub enclosure: Option<crate::Enclosure>,
    pub bonds: Vec<crate::WireBond>,
}

impl Mechanical {
    pub fn of(board: &Board) -> Mechanical {
        Mechanical {
            edge_plating: board.edge_plating.clone(),
            coins: board.coins.clone(),
            enclosure: board.enclosure,
            bonds: board.bonds.clone(),
        }
    }

    fn put(&self, board: &mut Board) {
        board.edge_plating = self.edge_plating.clone();
        board.coins = self.coins.clone();
        board.enclosure = self.enclosure;
        board.bonds = self.bonds.clone();
    }
}

#[derive(Clone, Debug)]
pub enum Edit {
    /// A pad that no part owns: a mounting hole, a test pad.
    InsertPad {
        index: usize,
        pad: Pad,
    },
    RemovePad {
        index: usize,
        pad: Pad,
    },
    /// Moves a part and its pads. Tracks stay where they are.
    MoveComponent {
        index: usize,
        dx: Length,
        dy: Length,
    },
    /// Moves, turns or flips a part with everything it owns.
    PlaceComponent {
        index: usize,
        from: Placement,
        to: Placement,
    },
    InsertTrack {
        index: usize,
        track: Track,
    },
    RemoveTrack {
        index: usize,
        track: Track,
    },
    InsertArc {
        index: usize,
        arc: Arc,
    },
    RemoveArc {
        index: usize,
        arc: Arc,
    },
    InsertVia {
        index: usize,
        via: Via,
    },
    RemoveVia {
        index: usize,
        via: Via,
    },
    /// Replaces every copper area, as pouring again does.
    SetPolygons {
        before: Vec<Polygon>,
        after: Vec<Polygon>,
    },
    /// Swaps the board's shapes (see `Shapes`). `area` (mil) is where
    /// copper changed, for pouring again.
    Shapes {
        before: Box<Shapes>,
        after: Box<Shapes>,
        area: Option<[f64; 4]>,
    },
    /// Changes from the schematic: the net list, which net each pad is on,
    /// and part designators.
    Netlist {
        nets_before: Vec<Net>,
        nets_after: Vec<Net>,
        /// (pad, net before, net after).
        pads: Vec<(usize, Option<u32>, Option<u32>)>,
        /// (part, designator before, designator after).
        names: Vec<(usize, String, String)>,
    },
    /// Changes the fabrication details of pads and vias (test points,
    /// tenting): (index, before, after).
    Fab {
        pads: Vec<(usize, crate::Fab, crate::Fab)>,
        vias: Vec<(usize, crate::Fab, crate::Fab)>,
    },
    /// Swaps every part and primitive list, as changing footprints does.
    /// `area` (mil) is where copper changed, for pouring again.
    Parts {
        before: Box<Prims>,
        after: Box<Prims>,
        area: Option<[f64; 4]>,
    },
    /// Replaces the design rules, as the rules editor does.
    Rules {
        before: Vec<crate::Rule>,
        after: Vec<crate::Rule>,
    },
    /// Replaces the net classes.
    Classes {
        before: Vec<crate::NetClass>,
        after: Vec<crate::NetClass>,
    },
    /// Replaces the rigid-flex zones and bends.
    Flex {
        before: Box<(Vec<crate::flex::Zone>, Vec<crate::flex::Bend>)>,
        after: Box<(Vec<crate::flex::Zone>, Vec<crate::flex::Bend>)>,
    },
    /// Replaces the board's edge plating, copper coins and enclosure.
    Mechanical {
        before: Box<Mechanical>,
        after: Box<Mechanical>,
    },
    /// Which parts are locked, by index.
    Locks {
        before: Vec<usize>,
        after: Vec<usize>,
    },
    /// Replaces the unions (parts that move together).
    Unions {
        before: Vec<crate::union::Union>,
        after: Vec<crate::union::Union>,
    },
    /// Replaces what the board's text and dimensions say; their strokes
    /// go as tracks.
    Notes {
        before: Vec<crate::note::Note>,
        after: Vec<crate::note::Note>,
    },
    /// Replaces the board's saved Output Job.
    OutputJob {
        before: Option<Box<crate::outjob::OutputJob>>,
        after: Option<Box<crate::outjob::OutputJob>>,
    },
}

fn insert<T: Clone>(list: &mut Vec<T>, index: usize, item: &T) {
    list.insert(index.min(list.len()), item.clone());
}

fn remove<T>(list: &mut Vec<T>, index: usize) {
    if index < list.len() {
        list.remove(index);
    }
}

/// Insertions (`Some`) and removals at places in a list, one after another.
type Op<'a, T> = (usize, Option<&'a T>);

/// Does `ops` in order. Runs in the order edits are made in (removals from
/// the back, then insertions from the front; or each item replaced where it
/// is) take one pass, not one shift of the list per item.
fn splice<T: Clone>(list: &mut Vec<T>, ops: &[Op<T>]) {
    const FEW: usize = 8;
    let mut rest = ops;
    while let Some(&(i, what)) = rest.first() {
        let run = 1 + rest
            .windows(2)
            .take_while(|w| match (w[0], w[1]) {
                ((a, None), (b, None)) => b < a,
                ((a, Some(_)), (b, Some(_))) => b > a,
                _ => false,
            })
            .count();
        let (now, later) = rest.split_at(run);
        rest = later;
        match what {
            None => {
                if let (1, Some(&(j, Some(item)))) = (run, later.first()) {
                    if i == j && i < list.len() {
                        list[i] = item.clone();
                        rest = &later[1..];
                        continue;
                    }
                }
                if run <= FEW {
                    now.iter().for_each(|&(i, _)| remove(list, i));
                    continue;
                }
                let mut gone = now.iter().rev().map(|&(i, _)| i).peekable();
                let mut k = 0;
                list.retain(|_| {
                    k += 1;
                    gone.next_if_eq(&(k - 1)).is_none()
                });
            }
            Some(_) if run <= FEW => {
                for &(i, item) in now {
                    insert(list, i, item.expect("a run of insertions"));
                }
            }
            Some(_) => {
                let mut old = std::mem::take(list).into_iter();
                list.reserve(old.len() + run);
                for &(i, item) in now {
                    let n = i.saturating_sub(list.len());
                    list.extend(old.by_ref().take(n));
                    list.push(item.expect("a run of insertions").clone());
                }
                list.extend(old);
            }
        }
    }
}

/// Applies `edits` one after another. The same as `apply` on each, but
/// thousands of tracks, arcs or vias go in one pass.
pub fn apply_all(board: &mut Board, edits: &[Edit]) {
    fn track(e: &Edit) -> Option<Op<'_, Track>> {
        match e {
            Edit::InsertTrack { index, track } => Some((*index, Some(track))),
            Edit::RemoveTrack { index, .. } => Some((*index, None)),
            _ => None,
        }
    }
    fn arc(e: &Edit) -> Option<Op<'_, crate::Arc>> {
        match e {
            Edit::InsertArc { index, arc } => Some((*index, Some(arc))),
            Edit::RemoveArc { index, .. } => Some((*index, None)),
            _ => None,
        }
    }
    fn via(e: &Edit) -> Option<Op<'_, Via>> {
        match e {
            Edit::InsertVia { index, via } => Some((*index, Some(via))),
            Edit::RemoveVia { index, .. } => Some((*index, None)),
            _ => None,
        }
    }
    let mut k = 0;
    while k < edits.len() {
        let g = &mut board.geometry;
        let t: Vec<_> = edits[k..].iter().map_while(track).collect();
        let a: Vec<_> = edits[k..].iter().map_while(arc).collect();
        let v: Vec<_> = edits[k..].iter().map_while(via).collect();
        splice(&mut g.tracks, &t);
        splice(&mut g.arcs, &a);
        splice(&mut g.vias, &v);
        // Only one of them can hold any.
        let n = t.len() + a.len() + v.len();
        if n == 0 {
            edits[k].apply(board);
        }
        k += n.max(1);
    }
}

impl Edit {
    pub fn apply(&self, board: &mut Board) {
        match self {
            Edit::MoveComponent { index, dx, dy } => {
                if let Some(c) = board.components.get_mut(*index) {
                    c.x.0 += dx.0;
                    c.y.0 += dy.0;
                }
                for p in board
                    .geometry
                    .pads
                    .iter_mut()
                    .filter(|p| p.component == Some(*index as u32))
                {
                    p.at.x.0 += dx.0;
                    p.at.y.0 += dy.0;
                }
            }
            Edit::PlaceComponent { index, from, to } => {
                crate::place::place(board, *index, *from, *to)
            }
            Edit::InsertTrack { index, track } => insert(&mut board.geometry.tracks, *index, track),
            Edit::RemoveTrack { index, .. } => remove(&mut board.geometry.tracks, *index),
            Edit::InsertArc { index, arc } => insert(&mut board.geometry.arcs, *index, arc),
            Edit::RemoveArc { index, .. } => remove(&mut board.geometry.arcs, *index),
            Edit::InsertVia { index, via } => insert(&mut board.geometry.vias, *index, via),
            Edit::RemoveVia { index, .. } => remove(&mut board.geometry.vias, *index),
            Edit::InsertPad { index, pad } => insert(&mut board.geometry.pads, *index, pad),
            Edit::RemovePad { index, .. } => remove(&mut board.geometry.pads, *index),
            Edit::SetPolygons { after, .. } => board.geometry.polygons = after.clone(),
            Edit::Parts { after, .. } => after.put(board),
            Edit::Rules { after, .. } => board.rules = after.clone(),
            Edit::Classes { after, .. } => board.net_classes = after.clone(),
            Edit::Flex { after, .. } => {
                board.zones = after.0.clone();
                board.bends = after.1.clone();
            }
            Edit::Mechanical { after, .. } => after.put(board),
            Edit::Unions { after, .. } => board.unions = after.clone(),
            Edit::Locks { after, .. } => {
                for (i, c) in board.components.iter_mut().enumerate() {
                    c.locked = after.contains(&i);
                }
            }
            Edit::Notes { after, .. } => board.geometry.notes = after.clone(),
            Edit::OutputJob { after, .. } => board.output_job = after.as_deref().cloned(),
            Edit::Fab { pads, vias } => {
                for &(i, _, f) in pads {
                    if let Some(p) = board.geometry.pads.get_mut(i) {
                        p.fab = f;
                    }
                }
                for &(i, _, f) in vias {
                    if let Some(v) = board.geometry.vias.get_mut(i) {
                        v.fab = f;
                    }
                }
            }
            Edit::Shapes { after, .. } => after.put(board),
            Edit::Netlist {
                nets_after,
                pads,
                names,
                ..
            } => {
                board.nets = nets_after.clone();
                for &(i, _, n) in pads {
                    if let Some(p) = board.geometry.pads.get_mut(i) {
                        p.net = n;
                    }
                }
                for (i, _, name) in names {
                    if let Some(c) = board.components.get_mut(*i) {
                        c.designator = name.clone();
                    }
                }
                // Variants name parts by designator: they follow.
                let renames: std::collections::BTreeMap<String, String> = names
                    .iter()
                    .filter(|(_, a, b)| a != b)
                    .map(|(_, a, b)| (a.clone(), b.clone()))
                    .collect();
                if !renames.is_empty() {
                    crate::variant::rename(board, &renames);
                }
            }
        }
    }

    pub fn inverse(&self) -> Edit {
        match self {
            Edit::MoveComponent { index, dx, dy } => Edit::MoveComponent {
                index: *index,
                dx: Length(-dx.0),
                dy: Length(-dy.0),
            },
            Edit::PlaceComponent { index, from, to } => Edit::PlaceComponent {
                index: *index,
                from: *to,
                to: *from,
            },
            Edit::InsertTrack { index, track } => Edit::RemoveTrack {
                index: *index,
                track: track.clone(),
            },
            Edit::RemoveTrack { index, track } => Edit::InsertTrack {
                index: *index,
                track: track.clone(),
            },
            Edit::InsertArc { index, arc } => Edit::RemoveArc {
                index: *index,
                arc: arc.clone(),
            },
            Edit::RemoveArc { index, arc } => Edit::InsertArc {
                index: *index,
                arc: arc.clone(),
            },
            Edit::InsertVia { index, via } => Edit::RemoveVia {
                index: *index,
                via: via.clone(),
            },
            Edit::InsertPad { index, pad } => Edit::RemovePad {
                index: *index,
                pad: pad.clone(),
            },
            Edit::RemovePad { index, pad } => Edit::InsertPad {
                index: *index,
                pad: pad.clone(),
            },
            Edit::RemoveVia { index, via } => Edit::InsertVia {
                index: *index,
                via: via.clone(),
            },
            Edit::SetPolygons { before, after } => Edit::SetPolygons {
                before: after.clone(),
                after: before.clone(),
            },
            Edit::Parts {
                before,
                after,
                area,
            } => Edit::Parts {
                before: after.clone(),
                after: before.clone(),
                area: *area,
            },
            Edit::Shapes {
                before,
                after,
                area,
            } => Edit::Shapes {
                before: after.clone(),
                after: before.clone(),
                area: *area,
            },
            Edit::Rules { before, after } => Edit::Rules {
                before: after.clone(),
                after: before.clone(),
            },
            Edit::Classes { before, after } => Edit::Classes {
                before: after.clone(),
                after: before.clone(),
            },
            Edit::Flex { before, after } => Edit::Flex {
                before: after.clone(),
                after: before.clone(),
            },
            Edit::Mechanical { before, after } => Edit::Mechanical {
                before: after.clone(),
                after: before.clone(),
            },
            Edit::Locks { before, after } => Edit::Locks {
                before: after.clone(),
                after: before.clone(),
            },
            Edit::Unions { before, after } => Edit::Unions {
                before: after.clone(),
                after: before.clone(),
            },
            Edit::Notes { before, after } => Edit::Notes {
                before: after.clone(),
                after: before.clone(),
            },
            Edit::OutputJob { before, after } => Edit::OutputJob {
                before: after.clone(),
                after: before.clone(),
            },
            Edit::Fab { pads, vias } => Edit::Fab {
                pads: pads.iter().map(|&(i, a, b)| (i, b, a)).collect(),
                vias: vias.iter().map(|&(i, a, b)| (i, b, a)).collect(),
            },
            Edit::Netlist {
                nets_before,
                nets_after,
                pads,
                names,
            } => Edit::Netlist {
                nets_before: nets_after.clone(),
                nets_after: nets_before.clone(),
                pads: pads.iter().map(|&(i, a, b)| (i, b, a)).collect(),
                names: names
                    .iter()
                    .map(|(i, a, b)| (*i, b.clone(), a.clone()))
                    .collect(),
            },
        }
    }
}

/// Undo and redo stacks. Each step is a group of edits applied in order.
#[derive(Default)]
pub struct History {
    undo: Vec<(String, Vec<Edit>)>,
    redo: Vec<(String, Vec<Edit>)>,
}

impl History {
    /// Applies a group of edits as one undoable step.
    pub fn apply(&mut self, board: &mut Board, label: impl Into<String>, edits: Vec<Edit>) {
        if edits.is_empty() {
            return;
        }
        apply_all(board, &edits);
        self.undo.push((label.into(), edits));
        self.redo.clear();
    }

    /// Applies one more edit as part of the last step, so one undo takes
    /// both back.
    pub fn append(&mut self, board: &mut Board, edit: Edit) {
        edit.apply(board);
        if let Some((_, edits)) = self.undo.last_mut() {
            edits.push(edit);
        }
    }

    /// Joins the last step into the one before it, which keeps its label.
    pub fn merge_last(&mut self) {
        if self.undo.len() >= 2 {
            let (_, edits) = self.undo.pop().unwrap();
            if let Some((_, before)) = self.undo.last_mut() {
                before.extend(edits);
            }
        }
    }

    pub fn undo(&mut self, board: &mut Board) -> Option<String> {
        let (label, edits) = self.undo.pop()?;
        let back: Vec<Edit> = edits.iter().rev().map(Edit::inverse).collect();
        apply_all(board, &back);
        self.redo.push((label.clone(), edits));
        Some(label)
    }

    pub fn redo(&mut self, board: &mut Board) -> Option<String> {
        let (label, edits) = self.redo.pop()?;
        apply_all(board, &edits);
        self.undo.push((label.clone(), edits));
        Some(label)
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|(l, _)| l.as_str())
    }
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|(l, _)| l.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    /// Runs of edits done in one pass give what one by one gives.
    #[test]
    fn edits_in_one_pass_are_the_same() {
        let line = |k: usize| Track {
            start: Point::mil(k as f64, 0.0),
            end: Point::mil(k as f64, 10.0),
            ..crate::note::Note::text(
                "I",
                [0.0, 0.0],
                &crate::select::TextStyle::on(LayerRef::TopSilk),
            )
            .strokes()[0]
                .clone()
        };
        let mut b = Board::default();
        b.geometry.tracks = (0..200).map(line).collect();
        let rem = |i: usize| Edit::RemoveTrack {
            index: i,
            track: line(i),
        };
        let ins = |i: usize| Edit::InsertTrack {
            index: i,
            track: line(1000 + i),
        };
        let mut edits: Vec<Edit> = (0..60).rev().map(|i| rem(i * 3)).collect();
        edits.extend((0..50).map(|i| ins(i * 4)));
        // Each in its place, and past the end.
        edits.extend((0..40).flat_map(|i| [rem(i * 2), ins(i * 2)]));
        edits.extend((0..20).map(|i| ins(185 + i)));
        // In no order.
        edits.extend([rem(5), rem(9), ins(7), ins(3), rem(400), rem(2)]);
        let mut one = b.clone();
        edits.iter().for_each(|e| e.apply(&mut one));
        let mut all = b.clone();
        apply_all(&mut all, &edits);
        let at = |b: &Board| -> Vec<Point> { b.geometry.tracks.iter().map(|t| t.start).collect() };
        assert_eq!(at(&one), at(&all));
        assert_ne!(at(&b), at(&all));
    }

    /// Edge plating, coins and the enclosure change as one step and undo
    /// and redo whole.
    #[test]
    fn mechanical_edit_undoes() {
        let mut b = Board::default();
        let mut h = History::default();
        let after = Mechanical {
            edge_plating: vec![EdgePlating {
                from: Point::mil(0.0, 0.0),
                to: Point::mil(100.0, 0.0),
                net: Some(0),
                band: crate::EdgePlating::default_band(),
            }],
            coins: vec![Coin {
                outline: crate::flex::rect(10.0, 10.0, 50.0, 50.0),
                top: 0,
                bottom: 1,
                net: None,
            }],
            enclosure: Some(Enclosure {
                lid_mm: 5.0,
                floor_mm: 2.0,
                gap_mm: 1.0,
            }),
            bonds: vec![crate::WireBond::new(
                Point::mil(0.0, 0.0),
                Point::mil(40.0, 0.0),
                None,
            )],
        };
        let before = Mechanical::of(&b);
        h.apply(
            &mut b,
            "mech",
            vec![Edit::Mechanical {
                before: Box::new(before),
                after: Box::new(after.clone()),
            }],
        );
        assert_eq!(Mechanical::of(&b), after);
        h.undo(&mut b);
        assert_eq!(Mechanical::of(&b), Mechanical::default());
        h.redo(&mut b);
        assert_eq!(Mechanical::of(&b), after);
    }

    fn board() -> Board {
        let mut b = Board::default();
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
            net: None,
            component: Some(0),
            name: "1".into(),
            at: Point {
                x: Length::from_mil(90.0),
                y: Length::from_mil(100.0),
            },
            size_x: Length::from_mil(10.0),
            size_y: Length::from_mil(10.0),
            hole: Length(0),
            shape: PadShape::Rect,
            rotation_deg: 0.0,
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Default::default(),
        });
        b
    }

    fn track(x: f64) -> Track {
        Track {
            component: None,
            layer: LayerRef::Copper(0),
            net: None,
            start: Point::default(),
            end: Point {
                x: Length::from_mil(x),
                y: Length(0),
            },
            width: Length::from_mil(5.0),
            text: false,
        }
    }

    #[test]
    fn move_component_takes_pads_and_undoes() {
        let mut b = board();
        let mut h = History::default();
        h.apply(
            &mut b,
            "Move R1",
            vec![Edit::MoveComponent {
                index: 0,
                dx: Length::from_mil(10.0),
                dy: Length::from_mil(-5.0),
            }],
        );
        assert_eq!(b.components[0].x, Length::from_mil(110.0));
        assert_eq!(b.geometry.pads[0].at.y, Length::from_mil(95.0));
        assert_eq!(h.undo(&mut b).as_deref(), Some("Move R1"));
        assert_eq!(b.geometry.pads[0].at.x, Length::from_mil(90.0));
        h.redo(&mut b);
        assert_eq!(b.geometry.pads[0].at.x, Length::from_mil(100.0));
    }

    #[test]
    fn track_groups_undo_in_reverse() {
        let mut b = board();
        b.geometry.tracks = vec![track(1.0), track(2.0), track(3.0)];
        let mut h = History::default();
        h.apply(
            &mut b,
            "Delete",
            vec![Edit::RemoveTrack {
                index: 1,
                track: track(2.0),
            }],
        );
        h.apply(
            &mut b,
            "Route",
            vec![
                Edit::InsertTrack {
                    index: 2,
                    track: track(9.0),
                },
                Edit::InsertTrack {
                    index: 3,
                    track: track(8.0),
                },
            ],
        );
        assert_eq!(b.geometry.tracks.len(), 4);
        h.undo(&mut b);
        h.undo(&mut b);
        let xs: Vec<f64> = b.geometry.tracks.iter().map(|t| t.end.x.mil()).collect();
        assert_eq!(xs, vec![1.0, 2.0, 3.0]);
        assert!(h.undo(&mut b).is_none());
    }
}
