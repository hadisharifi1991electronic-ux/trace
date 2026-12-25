//! Copper by script: the commands a board script (the app's Run Script
//! `[pcb]` section) adds to the placement plan language (`arrange.rs`).
//! Lengths in mm, board frame; NET is a net name (`-` for none), LAYER a
//! copper layer's name, `top`, `bottom` or `L<n>` (1 = top).
//!
//! - `track NET LAYER WIDTH X1 Y1 X2 Y2 [X3 Y3 ...]`: a run of tracks.
//! - `via NET X Y [DIA HOLE] [L<a>-L<b>]`: a via (0.6 / 0.3 mm, through).
//! - `pour NET LAYER X1 Y1 X2 Y2 [X3 Y3 ...]`: a copper pour, poured at
//!   once; two corners make a rectangle.
//! - `unroute NET...`: the nets' tracks, arcs and vias taken off.
//! - `route [NET...] [layers=L1,L4] [width=MM] [clearance=MM]`: the
//!   autorouter on those nets (all open nets when none is named).

use crate::geometry::Pour;
use crate::{Board, LayerRef, Length, Point, Track, Via};

fn mm(s: &str) -> Result<f64, String> {
    s.parse::<f64>().map_err(|_| format!("not a number: {s}"))
}

fn pt(x: f64, y: f64) -> Point {
    Point {
        x: Length::from_mm(x),
        y: Length::from_mm(y),
    }
}

/// The net named `name` (`-` for none).
pub fn net(board: &Board, name: &str) -> Result<Option<u32>, String> {
    if name == "-" {
        return Ok(None);
    }
    board
        .nets
        .iter()
        .position(|n| n.name.eq_ignore_ascii_case(name))
        .map(|i| Some(i as u32))
        .ok_or_else(|| format!("no net {name}"))
}

/// A copper layer index (0 = top) from its name, `top`, `bottom` or `L<n>`.
pub fn layer(board: &Board, name: &str) -> Result<u8, String> {
    let n = board.stackup.copper_layers().count().max(1);
    let l = name.to_ascii_lowercase();
    if l == "top" {
        return Ok(0);
    }
    if l == "bottom" {
        return Ok((n - 1) as u8);
    }
    if let Some(k) = l.strip_prefix('l').and_then(|k| k.parse::<usize>().ok()) {
        if (1..=n).contains(&k) {
            return Ok((k - 1) as u8);
        }
    }
    board
        .stackup
        .copper_layers()
        .position(|c| c.name.eq_ignore_ascii_case(name))
        .map(|i| i as u8)
        .ok_or_else(|| format!("no copper layer {name} (names, top, bottom or L1..L{n})"))
}

fn points(args: &[&str]) -> Result<Vec<Point>, String> {
    if args.len() < 4 || args.len() % 2 == 1 {
        return Err("give X Y pairs, at least two".into());
    }
    args.chunks(2)
        .map(|c| Ok(pt(mm(c[0])?, mm(c[1])?)))
        .collect()
}

/// Runs one copper command; None when `cmd` is not one of them.
pub fn command(
    board: &mut Board,
    cmd: &str,
    args: &[&str],
    pats: &[&str],
) -> Option<Result<String, String>> {
    let r = match cmd {
        "track" => track(board, args),
        "via" => via(board, args),
        "pour" => pour(board, args),
        "unroute" => unroute(board, args, pats),
        "route" => route(board, args, pats),
        _ => return None,
    };
    Some(r)
}

fn track(board: &mut Board, args: &[&str]) -> Result<String, String> {
    let [n, l, w, rest @ ..] = args else {
        return Err("track NET LAYER WIDTH X1 Y1 X2 Y2 ...".into());
    };
    let (net, layer, width) = (net(board, n)?, layer(board, l)?, mm(w)?);
    let p = points(rest)?;
    for s in p.windows(2) {
        board.geometry.tracks.push(Track {
            layer: LayerRef::Copper(layer),
            net,
            start: s[0],
            end: s[1],
            width: Length::from_mm(width),
            component: None,
            text: false,
        });
    }
    Ok(format!("{} track(s) on {n}, {l}, {width} mm", p.len() - 1))
}

fn via(board: &mut Board, args: &[&str]) -> Result<String, String> {
    let [n, x, y, rest @ ..] = args else {
        return Err("via NET X Y [DIA HOLE] [L<a>-L<b>]".into());
    };
    let net = net(board, n)?;
    let copper = board.stackup.copper_layers().count().max(1) as u8;
    let (mut dia, mut hole, mut span) = (0.6, 0.3, (0u8, copper - 1));
    let mut nums = Vec::new();
    for a in rest {
        if let Some((p, q)) = a.split_once('-') {
            span = (layer(board, p)?, layer(board, q)?);
        } else {
            nums.push(mm(a)?);
        }
    }
    if let [d, h] = nums[..] {
        (dia, hole) = (d, h);
    } else if !nums.is_empty() {
        return Err("via: DIA and HOLE together".into());
    }
    board.geometry.vias.push(Via {
        net,
        from_layer: span.0.min(span.1),
        to_layer: span.0.max(span.1),
        at: pt(mm(x)?, mm(y)?),
        diameter: Length::from_mm(dia),
        hole: Length::from_mm(hole),
        rings: Vec::new(),
        fab: Default::default(),
    });
    Ok(format!("via on {n} at {x}, {y} mm"))
}

fn pour(board: &mut Board, args: &[&str]) -> Result<String, String> {
    let [n, l, rest @ ..] = args else {
        return Err("pour NET LAYER X1 Y1 X2 Y2 ...".into());
    };
    let (net, layer) = (net(board, n)?, layer(board, l)?);
    let mut p = points(rest)?;
    if p.len() == 2 {
        let (a, b) = (p[0], p[1]);
        p = vec![a, Point { x: b.x, y: a.y }, b, Point { x: a.x, y: b.y }];
    }
    let order = board
        .geometry
        .pours
        .iter()
        .map(|q| q.order)
        .max()
        .unwrap_or(0)
        + 1;
    board.geometry.pours.push(Pour {
        layer: LayerRef::Copper(layer),
        net,
        outline: p,
        remove_dead: true,
        order,
        min_island: 0.0,
        kicad: false,
        min_width: 0.0,
        connect: None,
        hatch: None,
        shelved: false,
    });
    let poured = crate::pour::pour_missing(board);
    Ok(format!("pour on {n}, {l} ({poured} filled)"))
}

fn names(board: &Board, args: &[&str], pats: &[&str]) -> Result<Vec<u32>, String> {
    args.iter()
        .chain(pats)
        .filter(|a| !a.contains('='))
        .map(|a| net(board, a)?.ok_or_else(|| "a net name, not -".to_string()))
        .collect()
}

fn unroute(board: &mut Board, args: &[&str], pats: &[&str]) -> Result<String, String> {
    let nets = names(board, args, pats)?;
    if nets.is_empty() {
        return Err("unroute NET...".into());
    }
    let mut n = 0;
    for id in nets {
        for e in crate::autoroute::unroute(board, id) {
            e.apply(board);
            n += 1;
        }
    }
    Ok(format!("{n} pieces of copper taken off"))
}

fn route(board: &mut Board, args: &[&str], pats: &[&str]) -> Result<String, String> {
    let nets = names(board, args, pats)?;
    let mut goal = crate::autoroute::Goal {
        nets: (!nets.is_empty()).then_some(nets),
        ..Default::default()
    };
    for a in args.iter().chain(pats) {
        if let Some(v) = a.strip_prefix("layers=") {
            goal.layers = Some(
                v.split(',')
                    .map(|l| layer(board, l))
                    .collect::<Result<_, _>>()?,
            );
        } else if let Some(v) = a.strip_prefix("width=") {
            goal.width = Some(mm(v)? / 0.0254);
        } else if let Some(v) = a.strip_prefix("clearance=") {
            goal.clearance = Some(mm(v)? / 0.0254);
        } else if a.contains('=') {
            return Err(format!("unknown option {a}"));
        }
    }
    let (edits, rep) = crate::autoroute::autoroute(board, &goal);
    for e in &edits {
        e.apply(board);
    }
    Ok(format!(
        "routed {} of {} links: {} tracks, {} vias, {} open",
        rep.routed,
        rep.links,
        rep.tracks,
        rep.vias,
        rep.open.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copper_commands() {
        let mut b = Board::default();
        b.nets.push(crate::board::Net {
            name: "GND".into(),
            ..Default::default()
        });
        let g = b.nets.len() - 1;
        assert!(command(
            &mut b,
            "track",
            &["GND", "top", "0.2", "0", "0", "5", "0", "5", "5"],
            &[]
        )
        .unwrap()
        .is_ok());
        assert_eq!(b.geometry.tracks.len(), 2);
        assert_eq!(b.geometry.tracks[0].net, Some(g as u32));
        assert!((b.geometry.tracks[1].end.y.mm() - 5.0).abs() < 1e-9);
        assert!(command(&mut b, "via", &["GND", "5", "5"], &[])
            .unwrap()
            .is_ok());
        assert!((b.geometry.vias[0].diameter.mm() - 0.6).abs() < 1e-9);
        assert!(command(
            &mut b,
            "track",
            &["NOPE", "top", "0.2", "0", "0", "1", "1"],
            &[]
        )
        .unwrap()
        .is_err());
        assert!(command(&mut b, "frobnicate", &[], &[]).is_none());
        let r = command(&mut b, "unroute", &["GND"], &[]).unwrap().unwrap();
        assert!(b.geometry.tracks.is_empty(), "{r}");
    }
}
