//! Copper takes the net of the pads it is joined to: after a pad is put on
//! another net, or for the whole board at once ("Update free primitives
//! from component pads").

use crate::connectivity;
use crate::edit::Edit;
use crate::{Board, Net};

/// The edits that put tracks, arcs and vias on the net of the pads they
/// touch, straight or through one another, whatever net they are on now.
/// Copper that joins pads of two nets (a short, a net tie) stays as it is,
/// and so do pours and regions. With `pads`, only copper joined to one of
/// those; it goes off its net when they are on none.
pub fn follow(board: &Board, pads: Option<&[usize]>) -> Vec<Edit> {
    let g = &board.geometry;
    // Everything on one net, without areas: what touches is then joined.
    let mut one = Board {
        stackup: board.stackup.clone(),
        nets: vec![Net::default()],
        ..Default::default()
    };
    one.geometry.tracks = g.tracks.clone();
    one.geometry.arcs = g.arcs.clone();
    one.geometry.vias = g.vias.clone();
    one.geometry.pads = g.pads.clone();
    let all = &mut one.geometry;
    // Letters in copper belong to no net.
    (all.tracks.iter_mut()).for_each(|t| t.net = (!t.text).then_some(0));
    all.arcs.iter_mut().for_each(|a| a.net = Some(0));
    all.vias.iter_mut().for_each(|v| v.net = Some(0));
    all.pads.iter_mut().for_each(|p| p.net = Some(0));

    let mut out = Vec::new();
    for piece in connectivity::groups(&one) {
        let asked = pads.is_some_and(|l| piece.pads.iter().any(|p| l.contains(p)));
        if piece.pads.is_empty() || (pads.is_some() && !asked) {
            continue;
        }
        let mut nets: Vec<u32> = piece.pads.iter().filter_map(|&p| g.pads[p].net).collect();
        nets.sort_unstable();
        nets.dedup();
        let net = match nets[..] {
            [n] => Some(n),
            [] if asked => None,
            _ => continue,
        };
        for &index in &piece.tracks {
            let track = g.tracks[index].clone();
            if track.net != net {
                let mut new = track.clone();
                new.net = net;
                out.push(Edit::RemoveTrack { index, track });
                out.push(Edit::InsertTrack { index, track: new });
            }
        }
        for &index in &piece.arcs {
            let arc = g.arcs[index].clone();
            if arc.net != net {
                let mut new = arc.clone();
                new.net = net;
                out.push(Edit::RemoveArc { index, arc });
                out.push(Edit::InsertArc { index, arc: new });
            }
        }
        for &index in &piece.vias {
            let via = g.vias[index].clone();
            if via.net != net {
                let mut new = via.clone();
                new.net = net;
                out.push(Edit::RemoveVia { index, via });
                out.push(Edit::InsertVia { index, via: new });
            }
        }
    }
    out
}

/// How many items `follow`'s edits put on another net.
pub fn count(edits: &[Edit]) -> usize {
    edits.len() / 2
}

/// "3 tracks and vias", for the status line.
pub fn told(n: usize) -> String {
    match n {
        1 => "1 track or via".into(),
        _ => format!("{n} tracks and vias"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::apply_all;
    use crate::footprint::{add_parts, NewPart};
    use crate::newdoc::{self, NewBoard};
    use crate::{part_edit, LayerRef, Length, Point, Track, Via};

    fn track(b: &mut Board, a: Point, c: Point, layer: u8, net: Option<u32>) {
        b.geometry.tracks.push(Track {
            layer: LayerRef::Copper(layer),
            net,
            start: a,
            end: c,
            width: Length::from_mil(8.0),
            component: None,
            text: false,
        });
    }

    /// Two chips a track, a via and another track join, all on net A; pads
    /// 1 and 3 on net B, not joined.
    fn joined() -> Board {
        let mut b = newdoc::board(&NewBoard::default());
        let f = crate::stdparts::footprints();
        let chip = f.iter().find(|f| f.pads.len() == 2).unwrap().clone();
        let e = add_parts(
            &b,
            &[
                NewPart::new("R1", chip.clone(), [300.0, 500.0]),
                NewPart::new("R2", chip, [900.0, 500.0]),
            ],
        );
        apply_all(&mut b, &[e.unwrap()]);
        let e = part_edit::connect(&b, &[(0, "A"), (2, "A"), (1, "B"), (3, "B")]);
        apply_all(&mut b, &[e.unwrap()]);
        let (from, to) = (b.geometry.pads[0].at, b.geometry.pads[2].at);
        let mid = Point {
            x: from.x,
            y: Length::from_mil(800.0),
        };
        track(&mut b, from, mid, 0, Some(0));
        b.geometry.vias.push(Via {
            at: mid,
            net: Some(0),
            diameter: Length::from_mil(20.0),
            hole: Length::from_mil(10.0),
            from_layer: 0,
            to_layer: 1,
            rings: Vec::new(),
            fab: Default::default(),
        });
        track(&mut b, from, to, 0, None);
        b
    }

    #[test]
    fn copper_follows_its_pads() {
        let mut b = joined();
        // The loose track lies on both chips' pads: a short is left alone.
        assert!(follow(&b, None).is_empty());
        b.geometry.tracks.pop();

        // One pad to another net: its track and via go with it.
        let e = part_edit::connect(&b, &[(0, "C")]).unwrap();
        apply_all(&mut b, &[e]);
        let c = b.geometry.pads[0].net;
        assert!(follow(&b, Some(&[2])).is_empty(), "not joined to that pad");
        let e = follow(&b, Some(&[0]));
        assert_eq!(count(&e), 2);
        apply_all(&mut b, &e);
        assert_eq!(b.geometry.tracks.last().unwrap().net, c);
        assert_eq!(b.geometry.vias[0].net, c);
        assert!(follow(&b, None).is_empty());

        // Off its net: only when that pad is asked about.
        let e = part_edit::connect(&b, &[(0, "")]).unwrap();
        apply_all(&mut b, &[e]);
        assert!(follow(&b, None).is_empty());
        let e = follow(&b, Some(&[0]));
        apply_all(&mut b, &e);
        assert_eq!(b.geometry.tracks.last().unwrap().net, None);
        assert_eq!(b.geometry.vias[0].net, None);
    }
}
