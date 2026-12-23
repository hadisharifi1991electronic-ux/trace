//! Changes to a part made on the board alone: its designator, its value,
//! and which nets its pads are on.

use crate::edit::{apply_all, Edit, Prims};
use crate::{part_text, Board, Net};

/// Puts pads on nets by name (pad, net name; empty: no net). A name the
/// board does not have makes a new net. `None` when nothing changes.
pub fn connect(board: &Board, pads: &[(usize, &str)]) -> Option<Edit> {
    let mut nets = board.nets.clone();
    let mut moves = Vec::new();
    for &(i, name) in pads {
        let pad = board.geometry.pads.get(i)?;
        let name = name.trim();
        let net = if name.is_empty() {
            None
        } else {
            let same = |n: &Net| n.name == name;
            let alike = |n: &Net| n.name.eq_ignore_ascii_case(name);
            let at = (nets.iter().position(same)).or_else(|| nets.iter().position(alike));
            Some(at.unwrap_or_else(|| {
                nets.push(Net {
                    name: name.to_string(),
                    ..Default::default()
                });
                nets.len() - 1
            }) as u32)
        };
        if net != pad.net {
            moves.push((i, pad.net, net));
        }
    }
    (!moves.is_empty()).then(|| Edit::Netlist {
        nets_before: board.nets.clone(),
        nets_after: nets,
        pads: moves,
        names: Vec::new(),
    })
}

/// Renames a part and rewrites its label.
pub fn rename(board: &Board, part: usize, to: &str) -> Result<Vec<Edit>, String> {
    let c = board.components.get(part).ok_or("No such part.")?;
    let to = to.trim();
    if to.is_empty() || to.contains(char::is_whitespace) {
        return Err("A designator is one word, such as R12.".into());
    }
    let taken =
        |(i, o): (usize, &crate::Component)| i != part && o.designator.eq_ignore_ascii_case(to);
    if board.components.iter().enumerate().any(taken) {
        return Err(format!("{to} is already used; pick another designator."));
    }
    if to == c.designator {
        return Ok(Vec::new());
    }
    let names = vec![(part, c.designator.clone(), to.to_string())];
    let mut out = vec![Edit::Netlist {
        nets_before: board.nets.clone(),
        nets_after: board.nets.clone(),
        pads: Vec::new(),
        names: names.clone(),
    }];
    let mut b = board.clone();
    apply_all(&mut b, &out);
    out.extend(part_text::relabel(&b, &names));
    Ok(out)
}

/// Gives a part another value, and rewrites it where the board shows it.
pub fn set_value(board: &Board, part: usize, to: &str) -> Vec<Edit> {
    let Some(c) = board.components.get(part) else {
        return Vec::new();
    };
    let to = to.trim();
    // The parameter the value is read from now, else Altium's Comment.
    let is = |k: &str, n: &str| k.eq_ignore_ascii_case(n);
    let key = ["Value", "Comment"]
        .iter()
        .find_map(|n| (c.params.iter()).find(|(k, v)| is(k, n) && !v.trim().is_empty()))
        .map(|(k, v)| (k.clone(), v.clone()));
    let (key, was) = key.unwrap_or(("Comment".into(), String::new()));
    if was == to {
        return Vec::new();
    }
    let mut b = board.clone();
    b.components[part].params.insert(key, to.to_string());
    let mut out = vec![Edit::Parts {
        before: Box::new(Prims::of(board)),
        after: Box::new(Prims::of(&b)),
        area: None,
    }];
    out.extend(part_text::relabel(&b, &[(part, was, to.to_string())]));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::footprint::{add_parts, NewPart};

    fn board() -> Board {
        let mut b = Board::default();
        let fp = crate::stdparts::footprints().remove(1);
        let mut r1 = NewPart::new("R1", fp.clone(), [0.0, 0.0]);
        r1.params.insert("Comment".into(), "10k".into());
        let r2 = NewPart::new("R2", fp, [200.0, 0.0]);
        let e = add_parts(&b, &[r1, r2]).unwrap();
        apply_all(&mut b, &[e]);
        b
    }

    #[test]
    fn pads_join_nets_by_name_and_new_ones_are_made() {
        let mut b = board();
        let e = connect(&b, &[(1, "OUT"), (2, "out")]).unwrap();
        let clean = b.clone();
        apply_all(&mut b, std::slice::from_ref(&e));
        assert_eq!(b.nets.len(), 1);
        assert_eq!(b.geometry.pads[1].net, Some(0));
        assert_eq!(b.geometry.pads[2].net, Some(0));
        assert!(connect(&b, &[(1, "OUT")]).is_none());
        apply_all(&mut b, &[e.inverse()]);
        assert_eq!(b.nets.len(), clean.nets.len());
        assert_eq!(b.geometry.pads[1].net, None);
    }

    #[test]
    fn a_new_name_and_value_show_on_the_board() {
        let mut b = board();
        assert!(rename(&b, 0, "r2").is_err());
        assert!(rename(&b, 0, "").is_err());
        let e = rename(&b, 0, "R17").unwrap();
        apply_all(&mut b, &e);
        assert_eq!(b.components[0].designator, "R17");
        assert!(part_text::designator(&b, 0).is_some());
        let e = set_value(&b, 0, "47k");
        apply_all(&mut b, &e);
        assert_eq!(b.components[0].param(&["Value", "Comment"]), Some("47k"));
        assert!(set_value(&b, 0, "47k").is_empty());
    }
}
