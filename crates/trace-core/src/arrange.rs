//! First placement: parts copied from a reference board, the rest packed
//! into free space (Altium's Arrange Within Rectangle and placement from a
//! previous layout). Each IC is packed with the two- and three-pin parts
//! it shares nets with (weighted by 1/fanout, so a decoupling capacitor
//! goes to the IC its rail is shared with least widely), clusters biggest
//! first, at the first free spot scanning the rectangle row by row.
//!
//! A plan, one command a line (`#` starts a comment; mm, board frame):
//! - `outline W H`: a W x H rectangle from the origin.
//! - `from [| PATTERN...]` (the CLI passes the board): every part (or the
//!   ones the patterns pick) the reference board has inside its outline
//!   goes where it is there.
//! - `put REF X Y ROT [bottom]`: one part's origin, angle and side.
//! - `move DX DY | PATTERN...`: shift placed parts together (a block kept
//!   as the reference laid it out).
//! - `chain X0 Y0 X1 Y1 [gap=MM] [fan=N] | START PATTERN...`: the parts
//!   in signal-path order from part START (an SMA), one row per step
//!   along nets of at most N pads (8), series parts along the flow, shunt
//!   parts across; parts the path misses (past a balun) are walked back
//!   from placed parts outside the group (the IC) and follow in the same
//!   column, the row next to the IC last.
//! - `hug REF [top|bottom] [gap=MM] | PATTERN...`: each part at the
//!   nearest free spot to the pad of REF it shares its most specific net
//!   with (decoupling by its ball; on the other side, under it).
//! - `clear X0 Y0 X1 Y1 [bottom] | PATTERN...`: placed parts with their
//!   centre in the rectangle (top side, or bottom) count as not placed, so
//!   a later `pack` puts them elsewhere and `chain` can use the space.
//! - `unclash [gap=MM] [| PATTERN...]`: placed parts whose pads touch
//!   another part's (the one with fewer pads) move to the nearest free
//!   spot on their side, up to 15 mm away (footprints bigger than the
//!   reference's).
//! - `pack X0 Y0 X1 Y1 [bottom] [down] [gap=MM] | PATTERN...`: the parts not yet
//!   placed whose sheet or designator matches a pattern (`*` and `?`
//!   wildcards; `-PATTERN` leaves parts out) packed in that rectangle,
//!   from its low-y row up, or from its top row with `down`.

use crate::place::{self, Placement};
use crate::{Board, LayerRef, Length, Point, Side};
use std::collections::HashMap;

/// A part's extent on the board, mm: [x0, y0, x1, y1] round its pads and
/// its courtyard (the IPC wizard's mechanical layer 15), not its silk,
/// whose designator text would space small parts far apart.
pub fn extent(board: &Board, i: usize) -> Option<[f64; 4]> {
    let me = Some(i as u32);
    let g = &board.geometry;
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut add = |x: f64, y: f64| {
        b[0] = b[0].min(x);
        b[1] = b[1].min(y);
        b[2] = b[2].max(x);
        b[3] = b[3].max(y);
    };
    for p in g.pads.iter().filter(|p| p.component == me) {
        let (sx, sy) = (p.size_x.mm() / 2.0, p.size_y.mm() / 2.0);
        let r = p.rotation_deg.rem_euclid(180.0);
        let (hx, hy) = if (r - 90.0).abs() < 1.0 {
            (sy, sx)
        } else if !(1.0..=179.0).contains(&r) {
            (sx, sy)
        } else {
            let h = sx.hypot(sy);
            (h, h)
        };
        let h = p.hole.mm() / 2.0;
        let (hx, hy) = (hx.max(h), hy.max(h));
        add(p.at.x.mm() - hx, p.at.y.mm() - hy);
        add(p.at.x.mm() + hx, p.at.y.mm() + hy);
    }
    for t in g.tracks.iter().filter(|t| t.component == me) {
        if matches!(t.layer, LayerRef::Mechanical(15)) {
            add(t.start.x.mm(), t.start.y.mm());
            add(t.end.x.mm(), t.end.y.mm());
        }
    }
    (b[0] <= b[2]).then_some(b)
}

fn pads_of(board: &Board) -> Vec<usize> {
    let mut n = vec![0; board.components.len()];
    for p in &board.geometry.pads {
        if let Some(c) = p.component {
            n[c as usize] += 1;
        }
    }
    n
}

/// Through-hole parts take both sides.
fn through(board: &Board) -> Vec<bool> {
    let mut t = vec![false; board.components.len()];
    for p in &board.geometry.pads {
        if let Some(c) = p.component {
            if p.hole.0 > 0 || matches!(p.layer, LayerRef::AllCopper) {
                t[c as usize] = true;
            }
        }
    }
    t
}

fn outline_box(board: &Board) -> Option<[f64; 4]> {
    let o = &board.geometry.outline;
    if o.is_empty() {
        return None;
    }
    let xs = o.iter().map(|p| p.x.mm());
    let ys = o.iter().map(|p| p.y.mm());
    Some([
        xs.clone().fold(f64::MAX, f64::min),
        ys.clone().fold(f64::MAX, f64::min),
        xs.fold(f64::MIN, f64::max),
        ys.fold(f64::MIN, f64::max),
    ])
}

/// Moves part `i` so its extent's corner is at (x, y), on `side`.
fn put(board: &mut Board, i: usize, x: f64, y: f64, side: Side) {
    let Some(from) = Placement::of(board, i) else {
        return;
    };
    if from.side != side {
        let to = Placement { side, ..from };
        place::place(board, i, from, to);
    }
    let Some(e) = extent(board, i) else {
        return;
    };
    let Some(now) = Placement::of(board, i) else {
        return;
    };
    let to = Placement {
        x: Length::from_mm(now.x.mm() + x - e[0]),
        y: Length::from_mm(now.y.mm() + y - e[1]),
        ..now
    };
    place::place(board, i, now, to);
}

/// Copies the placement of every part `src` has inside its outline (same
/// designator); returns how many moved.
pub fn copy_from(board: &mut Board, src: &Board, placed: &mut [bool], pats: &[&str]) -> usize {
    let Some(ob) = outline_box(src) else {
        return 0;
    };
    let by: HashMap<&str, usize> = src
        .components
        .iter()
        .enumerate()
        .map(|(i, c)| (c.designator.as_str(), i))
        .collect();
    let mut n = 0;
    #[allow(clippy::needless_range_loop)] // `board` is changed in the loop
    for i in 0..board.components.len() {
        if !picked(pats, &board.components[i]) {
            continue;
        }
        let Some(&j) = by.get(board.components[i].designator.as_str()) else {
            continue;
        };
        let s = &src.components[j];
        let (x, y) = (s.x.mm(), s.y.mm());
        if !(ob[0]..=ob[2]).contains(&x) || !(ob[1]..=ob[3]).contains(&y) {
            continue;
        }
        let Some(from) = Placement::of(board, i) else {
            continue;
        };
        let to = Placement {
            x: s.x,
            y: s.y,
            rotation_deg: s.rotation_deg,
            side: s.side,
        };
        place::place(board, i, from, to);
        placed[i] = true;
        n += 1;
    }
    n
}

/// Pad rectangles per part, mm, with each part's copper layers.
fn pad_boxes(board: &Board) -> Vec<Vec<([f64; 4], Option<u8>)>> {
    let mut v = vec![Vec::new(); board.components.len()];
    for p in &board.geometry.pads {
        let Some(c) = p.component else { continue };
        let (mut hx, mut hy) = (p.size_x.mm() / 2.0, p.size_y.mm() / 2.0);
        let r = p.rotation_deg.rem_euclid(180.0);
        if (r - 90.0).abs() < 1.0 {
            (hx, hy) = (hy, hx);
        } else if r > 1.0 && r < 179.0 {
            let h = hx.hypot(hy);
            (hx, hy) = (h, h);
        }
        let (x, y) = (p.at.x.mm(), p.at.y.mm());
        let layer = match p.layer {
            LayerRef::Copper(n) if p.hole.0 == 0 => Some(n),
            _ => None,
        };
        v[c as usize].push(([x - hx, y - hy, x + hx, y + hy], layer));
    }
    v
}

/// Moves the placed parts `pats` pick whose pads touch another placed
/// part's pads (the one with fewer pads) to the nearest free spot on
/// their side, `gap` mm clear; returns (moved, left where they were).
pub fn unclash(board: &mut Board, placed: &mut [bool], pats: &[&str], gap: f64) -> (usize, usize) {
    let boxes = pad_boxes(board);
    let ext: Vec<Option<[f64; 4]>> = (0..boxes.len())
        .map(|i| {
            boxes[i].iter().map(|b| b.0).reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
        })
        .collect();
    let hit = |a: [f64; 4], b: [f64; 4]| a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3];
    let mut order: Vec<usize> = (0..boxes.len())
        .filter(|&i| placed[i] && ext[i].is_some())
        .collect();
    order.sort_by(|a, b| ext[*a].unwrap()[0].total_cmp(&ext[*b].unwrap()[0]));
    let mut off = Vec::new();
    for (k, &i) in order.iter().enumerate() {
        let ei = ext[i].unwrap();
        for &j in &order[k + 1..] {
            let ej = ext[j].unwrap();
            if ej[0] >= ei[2] {
                break;
            }
            if !hit(ei, ej) {
                continue;
            }
            let touch = boxes[i].iter().any(|(a, la)| {
                boxes[j]
                    .iter()
                    .any(|(b, lb)| (la.is_none() || lb.is_none() || la == lb) && hit(*a, *b))
            });
            if touch {
                let (small, big) = if boxes[i].len() <= boxes[j].len() {
                    (i, j)
                } else {
                    (j, i)
                };
                let take = if picked(pats, &board.components[small]) {
                    small
                } else {
                    big
                };
                if picked(pats, &board.components[take]) {
                    off.push(take);
                }
            }
        }
    }
    off.sort_unstable();
    off.dedup();
    let Some(ob) = outline_box(board) else {
        return (0, off.len());
    };
    let cell = 0.1;
    let thru = through(board);
    let mut moved = 0;
    for side in [Side::Top, Side::Bottom] {
        let mine: Vec<usize> = off
            .iter()
            .copied()
            .filter(|&i| board.components[i].side == side)
            .collect();
        if mine.is_empty() {
            continue;
        }
        let mut grid = Grid::new(ob, cell);
        let both = mine.iter().any(|&i| thru[i]);
        for i in 0..board.components.len() {
            if placed[i]
                && !mine.contains(&i)
                && (board.components[i].side == side || thru[i] || both)
            {
                if let Some(e) = extent(board, i) {
                    grid.mark([e[0] - gap, e[1] - gap, e[2] + gap, e[3] + gap]);
                }
            }
        }
        for i in mine {
            let Some(e) = extent(board, i) else { continue };
            let (w, h) = (
                ((e[2] - e[0] + gap) / cell).ceil() as usize,
                ((e[3] - e[1] + gap) / cell).ceil() as usize,
            );
            let want = (
                ((e[0] - ob[0]) / cell) as i64,
                ((e[1] - ob[1]) / cell) as i64,
            );
            match grid.nearest(w, h, want, 150) {
                Some((cx, cy)) => {
                    let (x, y) = (
                        ob[0] + cx as f64 * cell + gap / 2.0,
                        ob[1] + cy as f64 * cell + gap / 2.0,
                    );
                    put(board, i, x, y, side);
                    moved += 1;
                }
                None => continue,
            }
            if let Some(e) = extent(board, i) {
                grid.mark([e[0] - gap, e[1] - gap, e[2] + gap, e[3] + gap]);
            }
        }
    }
    (moved, off.len() - moved)
}

/// Puts each part `pats` pick (not yet placed) next to the pad of part `to` it shares its
/// most specific net with (the one with fewest pads, so not ground), at
/// the nearest free spot on `side`, `gap` mm clear; returns (placed, left).
/// Parts sharing the smallest nets go first: a rail's own cap before the
/// bulk ones. On the side opposite `to` a part may sit under it.
pub fn hug(
    board: &mut Board,
    placed: &mut [bool],
    to: usize,
    pats: &[&str],
    side: Side,
    gap: f64,
) -> (usize, usize) {
    let (nets, pads_on) = net_map(board);
    let me = Some(to as u32);
    let target: HashMap<u32, (f64, f64)> = board
        .geometry
        .pads
        .iter()
        .filter(|p| p.component == me)
        .filter_map(|p| p.net.map(|n| (n, (p.at.x.mm(), p.at.y.mm()))))
        .collect();
    let mut todo: Vec<(usize, usize, (f64, f64))> = (0..board.components.len())
        .filter(|&i| i != to && !placed[i] && picked(pats, &board.components[i]))
        .filter_map(|i| {
            nets[i]
                .iter()
                .filter_map(|n| target.get(n).map(|&at| (pads_on[n], at)))
                .min_by_key(|e| e.0)
                .map(|(k, at)| (i, k, at))
        })
        .collect();
    todo.sort_by_key(|e| e.1);
    let Some(ob) = outline_box(board) else {
        return (0, todo.len());
    };
    let cell = 0.05;
    let thru = through(board);
    let mut grid = Grid::new(ob, cell);
    let mine: Vec<usize> = todo.iter().map(|e| e.0).collect();
    for i in 0..board.components.len() {
        if placed[i] && !mine.contains(&i) && (board.components[i].side == side || thru[i]) {
            if let Some(e) = extent(board, i) {
                grid.mark([e[0] - gap, e[1] - gap, e[2] + gap, e[3] + gap]);
            }
        }
    }
    let mut n = 0;
    for &(i, _, (tx, ty)) in &todo {
        // Turn to the side first so the extent is the one it will have.
        if let Some(from) = Placement::of(board, i) {
            if from.side != side {
                place::place(board, i, from, Placement { side, ..from });
            }
        }
        let Some(e) = extent(board, i) else { continue };
        let (w, h) = (e[2] - e[0] + gap, e[3] - e[1] + gap);
        let want = (
            ((tx - w / 2.0 - ob[0]) / cell).round() as i64,
            ((ty - h / 2.0 - ob[1]) / cell).round() as i64,
        );
        let (cw, ch) = ((w / cell).ceil() as usize, (h / cell).ceil() as usize);
        let Some((cx, cy)) = grid.nearest(cw, ch, want, 300) else {
            continue;
        };
        let (x, y) = (ob[0] + cx as f64 * cell, ob[1] + cy as f64 * cell);
        put(board, i, x + gap / 2.0, y + gap / 2.0, side);
        grid.mark([x, y, x + w, y + h]);
        placed[i] = true;
        n += 1;
    }
    (n, todo.len() - n)
}

/// Parts' nets and each net's pad count.
fn net_map(board: &Board) -> (Vec<Vec<u32>>, HashMap<u32, usize>) {
    let mut nets: Vec<Vec<u32>> = vec![Vec::new(); board.components.len()];
    let mut pads: HashMap<u32, usize> = HashMap::new();
    for p in &board.geometry.pads {
        if let (Some(c), Some(n)) = (p.component, p.net) {
            *pads.entry(n).or_default() += 1;
            let v = &mut nets[c as usize];
            if !v.contains(&n) {
                v.push(n);
            }
        }
    }
    (nets, pads)
}

/// Places `parts` in signal-path order in rectangle `r`: rows stepping
/// away from part `start` (an SMA) along nets with at most `fan` pads
/// (so not ground or rails), each row's parts under the ones they join;
/// parts that path doesn't reach (a missing balun) in rows from the far
/// side, stepping from placed parts outside the group (the IC). Two-pad
/// parts in series (no pin on a big net) turn along the flow, shunt parts
/// across it. Returns the parts that did not fit.
pub fn chain(
    board: &mut Board,
    start: usize,
    parts: &[usize],
    r: [f64; 4],
    gap: f64,
    fan: usize,
    placed: &mut [bool],
) -> Vec<usize> {
    let (nets, pads_on) = net_map(board);
    let small = |n: &u32| pads_on.get(n).is_some_and(|&k| k <= fan);
    let joined = |a: usize, b: usize| nets[a].iter().any(|n| small(n) && nets[b].contains(n));
    let group: Vec<usize> = parts.iter().copied().filter(|&i| i != start).collect();
    let mut seen: Vec<bool> = vec![false; board.components.len()];
    // Rows of (part, parent).
    let walk = |seeds: Vec<usize>, seen: &mut Vec<bool>| {
        let mut rows: Vec<Vec<(usize, usize)>> = Vec::new();
        let mut front = seeds;
        loop {
            let mut row = Vec::new();
            for &g in &group {
                if seen[g] {
                    continue;
                }
                if let Some(&p) = front.iter().find(|&&f| joined(f, g)) {
                    seen[g] = true;
                    row.push((g, p));
                }
            }
            if row.is_empty() {
                break;
            }
            front = row.iter().map(|e| e.0).collect();
            rows.push(row);
        }
        rows
    };
    let from_start = walk(vec![start], &mut seen);
    let outside: Vec<usize> = (0..board.components.len())
        .filter(|&i| placed[i] && i != start && !group.contains(&i))
        .filter(|&i| group.iter().any(|&g| !seen[g] && joined(i, g)))
        .collect();
    // Parts past a break (reached only from the parts outside, e.g. the
    // IC's side of a balun) carry on in the same direction, the row next
    // to the outside part last, so the column stays one block.
    let mut rows = from_start;
    rows.extend(walk(outside, &mut seen).into_iter().rev());
    let rest: Vec<(usize, usize)> = group
        .iter()
        .filter(|&&g| !seen[g])
        .map(|&g| (g, g))
        .collect();
    if !rest.is_empty() {
        rows.push(rest);
    }
    let side = board.components[start].side;
    let thru = through(board);
    let cell = 0.05;
    let mut grid = Grid::new(r, cell);
    // Lines holding a through-hole part (plated holes in a land pattern)
    // also keep clear of the other side's parts.
    let mut both = Grid::new(r, cell);
    for i in 0..board.components.len() {
        if placed[i] && !group.contains(&i) {
            if let Some(e) = extent(board, i) {
                let e = [e[0] - gap, e[1] - gap, e[2] + gap, e[3] + gap];
                both.mark(e);
                if board.components[i].side == side || thru[i] {
                    grid.mark(e);
                }
            }
        }
    }
    let centre =
        |b: &Board, i: usize| extent(b, i).map(|e| ((e[0] + e[2]) / 2.0, (e[1] + e[3]) / 2.0));
    let sy = centre(board, start).map_or(r[3], |c| c.1);
    let down = sy > (r[1] + r[3]) / 2.0;
    let mut left = Vec::new();
    {
        let toward = down;
        // `toward`: rows step down (from the top edge) when true.
        let mut cursor = if toward { r[3] } else { r[1] };
        for row in rows {
            // Turn each part: series along the flow (vertical), shunt across.
            for &(i, _) in &row {
                let series = nets[i].len() == 2 && nets[i].iter().all(small);
                if let Some(from) = Placement::of(board, i) {
                    let to = Placement {
                        rotation_deg: if series { 90.0 } else { 0.0 },
                        side,
                        ..from
                    };
                    place::place(board, i, from, to);
                }
            }
            let mut row: Vec<(usize, f64)> = row
                .iter()
                .map(|&(i, p)| (i, centre(board, p).map_or(0.0, |c| c.0)))
                .collect();
            row.sort_by(|a, b| a.1.total_cmp(&b.1));
            let size = |b: &Board, i: usize| {
                extent(b, i).map_or((0.5, 0.5), |e| (e[2] - e[0] + gap, e[3] - e[1] + gap))
            };
            // Split into lines that fit the width.
            let mut lines: Vec<Vec<(usize, f64)>> = vec![Vec::new()];
            let mut wsum = 0.0;
            for &(i, px) in &row {
                let w = size(board, i).0;
                if wsum + w > r[2] - r[0] && !lines.last().unwrap().is_empty() {
                    lines.push(Vec::new());
                    wsum = 0.0;
                }
                wsum += w;
                lines.last_mut().unwrap().push((i, px));
            }
            for line in lines {
                let w: f64 = line.iter().map(|&(i, _)| size(board, i).0).sum();
                let h = line
                    .iter()
                    .map(|&(i, _)| size(board, i).1)
                    .fold(0.0, f64::max);
                let want = line.iter().map(|e| e.1).sum::<f64>() / line.len() as f64;
                let x0 = (want - w / 2.0).clamp(r[0], (r[2] - w).max(r[0]));
                let (cw, ch) = ((w / cell).ceil() as usize, (h / cell).ceil() as usize);
                let cx = ((x0 - r[0]) / cell).round() as i64;
                let mut y0 = None;
                let holes = line.iter().any(|&(i, _)| thru[i]);
                let top = grid.ny as i64 - ch as i64;
                let mut c = (((if toward { cursor - h } else { cursor } - r[1]) / cell).floor()
                    as i64)
                    .min(top);
                while c >= 0 && (c as usize + ch) <= grid.ny {
                    // Try the wanted x, then a little either way.
                    if let Some(dx) = (0..=40).flat_map(|d| [d, -d]).find(|&d| {
                        grid.free(cx + d, c, cw, ch) && (!holes || both.free(cx + d, c, cw, ch))
                    }) {
                        y0 = Some((cx + dx, c));
                        break;
                    }
                    c += if toward { -1 } else { 1 };
                }
                if std::env::var_os("TRACE_ARRANGE_DEBUG").is_some() {
                    eprintln!(
                        "line {:?} w {w:.2} h {h:.2} x0 {x0:.2} cursor {cursor:.2} toward {toward} -> {y0:?}",
                        line.iter().map(|e| board.components[e.0].designator.as_str()).collect::<Vec<_>>()
                    );
                }
                let Some((gx, gy)) = y0 else {
                    left.extend(line.iter().map(|e| e.0));
                    continue;
                };
                let (bx, by) = (r[0] + gx as f64 * cell, r[1] + gy as f64 * cell);
                let mut x = bx;
                for &(i, _) in &line {
                    let (pw, ph) = size(board, i);
                    put(
                        board,
                        i,
                        x + gap / 2.0,
                        by + (h - ph) / 2.0 + gap / 2.0,
                        side,
                    );
                    placed[i] = true;
                    x += pw;
                }
                grid.mark([bx, by, bx + w, by + h]);
                both.mark([bx, by, bx + w, by + h]);
                cursor = if toward { by } else { by + h };
            }
        }
    }
    left
}

/// Free space on one side of a rectangle, in cells.
struct Grid {
    x0: f64,
    y0: f64,
    cell: f64,
    nx: usize,
    ny: usize,
    used: Vec<bool>,
}

impl Grid {
    fn new(r: [f64; 4], cell: f64) -> Grid {
        let nx = ((r[2] - r[0]) / cell).floor().max(0.0) as usize;
        let ny = ((r[3] - r[1]) / cell).floor().max(0.0) as usize;
        Grid {
            x0: r[0],
            y0: r[1],
            cell,
            nx,
            ny,
            used: vec![false; nx * ny],
        }
    }

    fn mark(&mut self, e: [f64; 4]) {
        let c = |v: f64, o: f64, n: usize| (((v - o) / self.cell).floor().max(0.0) as usize).min(n);
        let (a, b) = (c(e[0], self.x0, self.nx), c(e[2], self.x0, self.nx - 1) + 1);
        let (p, q) = (c(e[1], self.y0, self.ny), c(e[3], self.y0, self.ny - 1) + 1);
        if e[2] < self.x0 || e[3] < self.y0 {
            return;
        }
        for y in p..q.min(self.ny) {
            for x in a..b.min(self.nx) {
                self.used[y * self.nx + x] = true;
            }
        }
    }

    /// Whether the w x h cell block with corner (x, y) is inside and free.
    fn free(&self, x: i64, y: i64, w: usize, h: usize) -> bool {
        if x < 0 || y < 0 || x as usize + w > self.nx || y as usize + h > self.ny {
            return false;
        }
        let (x, y) = (x as usize, y as usize);
        (y..y + h).all(|r| {
            self.used[r * self.nx + x..r * self.nx + x + w]
                .iter()
                .all(|u| !u)
        })
    }

    /// The free w x h cell block nearest `want` (its corner), within
    /// `reach` cells; rings outward.
    fn nearest(&self, w: usize, h: usize, want: (i64, i64), reach: i64) -> Option<(usize, usize)> {
        let free = |x: i64, y: i64| {
            if x < 0 || y < 0 || x as usize + w > self.nx || y as usize + h > self.ny {
                return false;
            }
            let (x, y) = (x as usize, y as usize);
            (y..y + h).all(|r| {
                self.used[r * self.nx + x..r * self.nx + x + w]
                    .iter()
                    .all(|u| !u)
            })
        };
        for d in 0..=reach {
            let mut best: Option<(i64, (i64, i64))> = None;
            for dy in -d..=d {
                for dx in [-d, d] {
                    for (x, y) in [(want.0 + dx, want.1 + dy), (want.0 + dy, want.1 + dx)] {
                        if free(x, y) {
                            let r = (x - want.0).pow(2) + (y - want.1).pow(2);
                            if best.is_none_or(|b| r < b.0) {
                                best = Some((r, (x, y)));
                            }
                        }
                    }
                }
            }
            if let Some((_, (x, y))) = best {
                return Some((x as usize, y as usize));
            }
        }
        None
    }

    /// The first free w x h cell block, row by row (from the top row when
    /// `down`).
    fn find(&self, w: usize, h: usize, down: bool) -> Option<(usize, usize)> {
        if w > self.nx || h > self.ny || w == 0 || h == 0 {
            return None;
        }
        // Summed-area table of used cells.
        let (nx, ny) = (self.nx, self.ny);
        let mut s = vec![0u32; (nx + 1) * (ny + 1)];
        for y in 0..ny {
            let mut row = 0;
            for x in 0..nx {
                row += self.used[y * nx + x] as u32;
                s[(y + 1) * (nx + 1) + x + 1] = s[y * (nx + 1) + x + 1] + row;
            }
        }
        let at = |x: usize, y: usize| s[y * (nx + 1) + x];
        let rows: Box<dyn Iterator<Item = usize>> = if down {
            Box::new((0..=ny - h).rev())
        } else {
            Box::new(0..=ny - h)
        };
        for y in rows {
            for x in 0..=nx - w {
                let n = at(x + w, y + h) + at(x, y) - at(x + w, y) - at(x, y + h);
                if n == 0 {
                    return Some((x, y));
                }
            }
        }
        None
    }
}

/// Parts packed into clusters: an IC with its small parts.
fn clusters(board: &Board, parts: &[usize]) -> Vec<Vec<usize>> {
    let npads = pads_of(board);
    let mut nets: Vec<Vec<u32>> = vec![Vec::new(); board.components.len()];
    for p in &board.geometry.pads {
        if let (Some(c), Some(n)) = (p.component, p.net) {
            let v = &mut nets[c as usize];
            if !v.contains(&n) {
                v.push(n);
            }
        }
    }
    let mut fan: HashMap<u32, usize> = HashMap::new();
    for v in &nets {
        for &n in v {
            *fan.entry(n).or_default() += 1;
        }
    }
    let small = |i: usize| npads[i] <= 3;
    let anchors: Vec<usize> = parts.iter().copied().filter(|&i| !small(i)).collect();
    let mut groups: Vec<Vec<usize>> = anchors.iter().map(|&a| vec![a]).collect();
    let mut loose = Vec::new();
    for &p in parts.iter().filter(|&&i| small(i)) {
        let best = anchors
            .iter()
            .enumerate()
            .map(|(k, &a)| {
                let w: f64 = nets[p]
                    .iter()
                    .filter(|n| nets[a].contains(n))
                    .map(|n| 1.0 / fan[n] as f64)
                    .sum();
                (k, w)
            })
            .filter(|&(_, w)| w > 0.0)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((k, _)) => groups[k].push(p),
            None => loose.push(p),
        }
    }
    if !loose.is_empty() {
        groups.push(loose);
    }
    groups
}

/// Packs `parts` into rectangle `r` (mm) on `side`, clear of every other
/// part there; returns the parts that did not fit.
pub fn pack(
    board: &mut Board,
    parts: &[usize],
    r: [f64; 4],
    side: Side,
    gap: f64,
    down: bool,
    placed: &mut [bool],
) -> Vec<usize> {
    let cell = 0.25;
    let mut grid = Grid::new(r, cell);
    let thru = through(board);
    // Through-hole parts to pack need both sides free.
    let both = parts.iter().any(|&i| thru[i]);
    for i in 0..board.components.len() {
        if !placed[i] || parts.contains(&i) {
            continue;
        }
        if board.components[i].side == side || thru[i] || both {
            if let Some(e) = extent(board, i) {
                grid.mark([e[0] - gap, e[1] - gap, e[2] + gap, e[3] + gap]);
            }
        }
    }
    let mut left = Vec::new();
    let mut groups = clusters(board, parts);
    // Each cluster laid out on its own: the IC, then its parts in rows
    // under it.
    // Each cluster: width, height and its parts' offsets.
    type Laid = (f64, f64, Vec<(usize, f64, f64)>);
    let mut laid: Vec<Laid> = Vec::new();
    for g in groups.drain(..) {
        let size = |i: usize| {
            extent(board, i)
                .map(|e| (e[2] - e[0] + gap, e[3] - e[1] + gap))
                .unwrap_or((gap, gap))
        };
        let (aw, ah) = size(g[0]);
        let area: f64 = g.iter().map(|&i| size(i).0 * size(i).1).sum();
        let width = aw.max((area.sqrt() * 1.1).max(6.0).min(r[2] - r[0] - gap));
        let mut at = Vec::new();
        let (mut x, mut y, mut row) = (0.0, 0.0, 0.0f64);
        let mut wmax: f64 = 0.0;
        let start = if g.len() > 1 && !small_part(board, g[0]) {
            at.push((g[0], 0.0, 0.0));
            y = ah;
            wmax = aw;
            1
        } else {
            0
        };
        let mut rest: Vec<usize> = g[start..].to_vec();
        rest.sort_by(|a, b| size(*b).1.total_cmp(&size(*a).1));
        for i in rest {
            let (w, h) = size(i);
            if x > 0.0 && x + w > width {
                x = 0.0;
                y += row;
                row = 0.0;
            }
            at.push((i, x, y));
            x += w;
            row = row.max(h);
            wmax = wmax.max(x);
        }
        laid.push((wmax, y + row, at));
    }
    laid.sort_by(|a, b| (b.0 * b.1).total_cmp(&(a.0 * a.1)));
    for (w, h, at) in laid {
        let (cw, ch) = ((w / cell).ceil() as usize, (h / cell).ceil() as usize);
        let Some((cx, cy)) = grid.find(cw.max(1), ch.max(1), down) else {
            left.extend(at.iter().map(|a| a.0));
            continue;
        };
        let (ox, oy) = (r[0] + cx as f64 * cell, r[1] + cy as f64 * cell);
        for &(i, x, y) in &at {
            put(board, i, ox + x + gap / 2.0, oy + y + gap / 2.0, side);
            placed[i] = true;
        }
        grid.mark([ox, oy, ox + w, oy + h]);
    }
    left
}

fn small_part(board: &Board, i: usize) -> bool {
    board
        .geometry
        .pads
        .iter()
        .filter(|p| p.component == Some(i as u32))
        .count()
        <= 3
}

/// Glob match, case-insensitive: `*` any run, `?` one character.
fn matches(pat: &str, s: &str) -> bool {
    fn go(p: &[u8], s: &[u8]) -> bool {
        match p.split_first() {
            None => s.is_empty(),
            Some((b'*', rest)) => (0..=s.len()).any(|k| go(rest, &s[k..])),
            Some((&c, rest)) => s.split_first().is_some_and(|(&d, tail)| {
                (c == b'?' || c.eq_ignore_ascii_case(&d)) && go(rest, tail)
            }),
        }
    }
    go(pat.as_bytes(), s.as_bytes())
}

/// Whether part `c` is picked by `pats`: any pattern naming its designator
/// or sheet (with or without `.SchDoc`), and no `-PATTERN` doing so.
fn picked(pats: &[&str], c: &crate::Component) -> bool {
    let hit = |p: &str| {
        matches(p, &c.designator)
            || c.sheet
                .as_deref()
                .is_some_and(|s| matches(p, s) || matches(p, s.trim_end_matches(".SchDoc")))
    };
    let (out, inn): (Vec<&str>, Vec<&str>) = pats.iter().partition(|p| p.starts_with('-'));
    !out.iter().any(|p| hit(&p[1..])) && (inn.is_empty() || inn.iter().any(|p| hit(p)))
}

/// Runs a plan (see the module notes); `reference` is the board `from`
/// copies. Returns a report, one line per step.
pub fn run(
    board: &mut Board,
    plan: &str,
    reference: Option<&Board>,
) -> Result<Vec<String>, String> {
    run_with(board, plan, reference, false)
}

/// As `run`; with `keep`, every part on the board counts as placed where
/// it is (the app's scripts on a board being worked on): `move` shifts
/// them, `clear` frees some for a later `pack`, and none is reported
/// as left over.
pub fn run_with(
    board: &mut Board,
    plan: &str,
    reference: Option<&Board>,
    keep: bool,
) -> Result<Vec<String>, String> {
    let mut log = Vec::new();
    let mut placed = vec![keep; board.components.len()];
    for (ln, raw) in plan.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        let (head, pats) = match line.split_once('|') {
            Some((h, p)) => (h, p.split_whitespace().collect::<Vec<_>>()),
            None => (line, Vec::new()),
        };
        let w: Vec<&str> = head.split_whitespace().collect();
        let Some((&cmd, args)) = w.split_first() else {
            continue;
        };
        let at = |e: &str| format!("line {}: {e}", ln + 1);
        let num = |s: &str| {
            s.parse::<f64>()
                .map_err(|_| at(&format!("not a number: {s}")))
        };
        match cmd {
            "outline" => {
                let [wd, ht] = args else {
                    return Err(at("outline W H"));
                };
                let (wd, ht) = (num(wd)?, num(ht)?);
                let p = |x: f64, y: f64| Point {
                    x: Length::from_mm(x),
                    y: Length::from_mm(y),
                };
                board.geometry.outline =
                    vec![p(0.0, 0.0), p(0.0, ht), p(wd, ht), p(wd, 0.0), p(0.0, 0.0)];
                log.push(format!("outline {wd} x {ht} mm"));
            }
            "from" => {
                let src = reference.ok_or_else(|| at("from needs a reference board"))?;
                if board.geometry.outline.is_empty() {
                    board.geometry.outline = src.geometry.outline.clone();
                }
                let n = copy_from(board, src, &mut placed, &pats);
                log.push(format!("{n} parts where the reference has them"));
            }
            "chain" => {
                if args.len() < 4 || pats.is_empty() {
                    return Err(at("chain X0 Y0 X1 Y1 [gap=MM] [fan=N] | START PATTERN..."));
                }
                let r = [num(args[0])?, num(args[1])?, num(args[2])?, num(args[3])?];
                let (mut gap, mut fan) = (0.25, 8usize);
                for a in &args[4..] {
                    if let Some(v) = a.strip_prefix("gap=") {
                        gap = num(v)?;
                    } else if let Some(v) = a.strip_prefix("fan=") {
                        fan = num(v)? as usize;
                    } else {
                        return Err(at(&format!("unknown option {a}")));
                    }
                }
                let start = board
                    .components
                    .iter()
                    .position(|c| c.designator.eq_ignore_ascii_case(pats[0]))
                    .ok_or_else(|| at(&format!("no part {}", pats[0])))?;
                let parts: Vec<usize> = (0..board.components.len())
                    .filter(|&i| !placed[i] && i != start)
                    .filter(|&i| picked(&pats[1..], &board.components[i]))
                    .collect();
                let left = chain(board, start, &parts, r, gap, fan, &mut placed);
                log.push(format!(
                    "chain from {}: {} parts, {} did not fit{}",
                    pats[0],
                    parts.len(),
                    left.len(),
                    if left.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " ({})",
                            left.iter()
                                .take(12)
                                .map(|&i| board.components[i].designator.as_str())
                                .collect::<Vec<_>>()
                                .join(" ")
                        )
                    }
                ));
            }
            "hug" => {
                let [r, more @ ..] = args else {
                    return Err(at("hug REF [top|bottom] [gap=MM] | PATTERN..."));
                };
                let to = board
                    .components
                    .iter()
                    .position(|c| c.designator.eq_ignore_ascii_case(r))
                    .ok_or_else(|| at(&format!("no part {r}")))?;
                let side = if more.iter().any(|m| m.eq_ignore_ascii_case("bottom")) {
                    Side::Bottom
                } else if more.iter().any(|m| m.eq_ignore_ascii_case("top")) {
                    Side::Top
                } else {
                    board.components[to].side
                };
                let gap = more
                    .iter()
                    .find_map(|a| a.strip_prefix("gap="))
                    .map(num)
                    .transpose()?
                    .unwrap_or(0.15);
                let (n, left) = hug(board, &mut placed, to, &pats, side, gap);
                log.push(format!(
                    "hug {r}: {n} parts by their pads, {left} found no spot"
                ));
            }
            "unclash" => {
                let gap = args
                    .iter()
                    .find_map(|a| a.strip_prefix("gap="))
                    .map(num)
                    .transpose()?
                    .unwrap_or(0.15);
                let (n, left) = unclash(board, &mut placed, &pats, gap);
                log.push(format!(
                    "unclash: {n} parts moved to the nearest free spot, {left} left touching"
                ));
            }
            "clear" => {
                let [x0, y0, x1, y1, more @ ..] = args else {
                    return Err(at("clear X0 Y0 X1 Y1 [bottom] | PATTERN..."));
                };
                let r = [num(x0)?, num(y0)?, num(x1)?, num(y1)?];
                let side = if more.iter().any(|m| m.eq_ignore_ascii_case("bottom")) {
                    Side::Bottom
                } else {
                    Side::Top
                };
                let mut n = 0;
                for (i, p) in placed.iter_mut().enumerate() {
                    if !*p
                        || board.components[i].side != side
                        || !picked(&pats, &board.components[i])
                    {
                        continue;
                    }
                    let Some(e) = extent(board, i) else { continue };
                    let (cx, cy) = ((e[0] + e[2]) / 2.0, (e[1] + e[3]) / 2.0);
                    if cx >= r[0] && cx <= r[2] && cy >= r[1] && cy <= r[3] {
                        *p = false;
                        n += 1;
                    }
                }
                log.push(format!("cleared {n} parts for a later pack"));
            }
            "move" => {
                let [dx, dy] = args else {
                    return Err(at("move DX DY | PATTERN..."));
                };
                let (dx, dy) = (num(dx)?, num(dy)?);
                let mut n = 0;
                #[allow(clippy::needless_range_loop)] // board is changed in the loop
                for i in 0..board.components.len() {
                    if !placed[i] || !picked(&pats, &board.components[i]) {
                        continue;
                    }
                    if let Some(from) = Placement::of(board, i) {
                        let to = Placement {
                            x: Length::from_mm(from.x.mm() + dx),
                            y: Length::from_mm(from.y.mm() + dy),
                            ..from
                        };
                        place::place(board, i, from, to);
                        n += 1;
                    }
                }
                log.push(format!("moved {n} parts by {dx}, {dy} mm"));
            }
            "put" => {
                let [r, x, y, rot, more @ ..] = args else {
                    return Err(at("put REF X Y ROT [bottom]"));
                };
                let i = board
                    .components
                    .iter()
                    .position(|c| c.designator.eq_ignore_ascii_case(r))
                    .ok_or_else(|| at(&format!("no part {r}")))?;
                let side = if more.iter().any(|m| m.eq_ignore_ascii_case("bottom")) {
                    Side::Bottom
                } else {
                    Side::Top
                };
                let from = Placement::of(board, i).ok_or_else(|| at("no placement"))?;
                let to = Placement {
                    x: Length::from_mm(num(x)?),
                    y: Length::from_mm(num(y)?),
                    rotation_deg: num(rot)?,
                    side,
                };
                place::place(board, i, from, to);
                placed[i] = true;
                log.push(format!(
                    "{} at {x}, {y} mm, {rot} deg",
                    board.components[i].designator
                ));
            }
            "pack" => {
                if args.len() < 4 {
                    return Err(at("pack X0 Y0 X1 Y1 [bottom] [down] [gap=MM] | PATTERN..."));
                }
                let r = [num(args[0])?, num(args[1])?, num(args[2])?, num(args[3])?];
                let mut side = Side::Top;
                let mut gap = 0.3;
                let mut down = false;
                for a in &args[4..] {
                    if a.eq_ignore_ascii_case("down") {
                        down = true;
                    } else if a.eq_ignore_ascii_case("bottom") {
                        side = Side::Bottom;
                    } else if let Some(v) = a.strip_prefix("gap=") {
                        gap = num(v)?;
                    } else if !a.eq_ignore_ascii_case("top") {
                        return Err(at(&format!("unknown option {a}")));
                    }
                }
                let parts: Vec<usize> = (0..board.components.len())
                    .filter(|&i| !placed[i])
                    .filter(|&i| picked(&pats, &board.components[i]))
                    .collect();
                let left = pack(board, &parts, r, side, gap, down, &mut placed);
                log.push(format!(
                    "pack {}: {} parts, {} did not fit{}",
                    pats.join(" "),
                    parts.len(),
                    left.len(),
                    if left.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " ({})",
                            left.iter()
                                .take(12)
                                .map(|&i| board.components[i].designator.as_str())
                                .collect::<Vec<_>>()
                                .join(" ")
                        )
                    }
                ));
            }
            // Copper commands (track, via, pour, unroute, route) in the
            // app's scripts.
            _ if keep => match crate::pcb_script::command(board, cmd, args, &pats) {
                Some(r) => log.push(r.map_err(|e| at(&e))?),
                None => return Err(at(&format!("unknown command {cmd}"))),
            },
            _ => return Err(at(&format!("unknown command {cmd}"))),
        }
    }
    let n = placed.iter().filter(|p| !**p).count();
    if n > 0 {
        log.push(format!("{n} parts left beside the board"));
    }
    Ok(log)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_finds_free_block() {
        let mut g = Grid::new([0.0, 0.0, 10.0, 10.0], 1.0);
        g.mark([0.0, 0.0, 4.5, 9.5]);
        assert_eq!(g.find(3, 3, false), Some((5, 0)));
        assert_eq!(g.find(3, 3, true), Some((5, 7)));
        assert_eq!(g.find(6, 1, false), None);
    }

    #[test]
    fn globs() {
        assert!(matches("C30?", "c301"));
        assert!(!matches("C30?", "C3001"));
        assert!(matches("rx_rf*", "rx_rf.SchDoc"));
        assert!(matches("*", "anything"));
    }
}
