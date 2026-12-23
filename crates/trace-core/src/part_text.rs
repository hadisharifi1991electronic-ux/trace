//! A part's designator and value on the silkscreen. The board keeps them as
//! strokes the part owns; here they are known again by their shape, so a
//! renamed part's label is drawn anew, and a label can be picked, moved,
//! hidden and laid out by itself.

use std::collections::{BTreeSet, HashMap};

use crate::edit::Edit;
use crate::font;
use crate::note::{Note, What};
use crate::select::{self, Sel, TextStyle};
use crate::{Board, Component, LayerRef, Length, Point, Side, Track};

/// Strokes may be off by this much (nm) and still be the letters: what
/// rounding in files and in moves leaves.
const OFF: f64 = 1300.0;

/// A label on the board: its strokes and what they write.
#[derive(Clone, Debug)]
pub struct Label {
    pub tracks: Vec<usize>,
    pub note: Note,
}

/// Solves three linear equations.
fn solve(mut m: [[f64; 4]; 3]) -> Option<[f64; 3]> {
    for i in 0..3 {
        let k = (i..3).max_by(|&a, &b| m[a][i].abs().total_cmp(&m[b][i].abs()))?;
        m.swap(i, k);
        if m[i][i].abs() < 1e-9 {
            return None;
        }
        for r in 0..3 {
            if r != i {
                let f = m[r][i] / m[i][i];
                let from = m[i];
                for (a, b) in m[r].iter_mut().zip(from).skip(i) {
                    *a -= f * b;
                }
            }
        }
    }
    Some([m[0][3] / m[0][0], m[1][3] / m[1][1], m[2][3] / m[2][2]])
}

/// The text `words`, when these strokes write it: found by the best fit of
/// the letters' shape.
fn fit(words: &str, strokes: &[&Track]) -> Option<Note> {
    const H: f64 = 1e6;
    let unit = font::text_tracks(
        words,
        &font::Placing {
            at: Point::default(),
            height: Length(H as i64),
            width: Length(1),
            rotation_deg: 0.0,
            mirror: false,
            length: None,
        },
        LayerRef::TopSilk,
        None,
    );
    if unit.len() != strokes.len() || unit.is_empty() {
        return None;
    }
    let pairs: Vec<([f64; 3], [f64; 2])> = unit
        .iter()
        .zip(strokes)
        .flat_map(|(u, s)| [(u.start, s.start), (u.end, s.end)])
        .map(|(u, s)| {
            (
                [1.0, u.x.0 as f64 / H, u.y.0 as f64 / H],
                [s.x.0 as f64, s.y.0 as f64],
            )
        })
        .collect();
    // From the first point, so the numbers stay small.
    let o = pairs[0].1;
    let axis = |k: usize| {
        let mut m = [[0.0; 4]; 3];
        for (u, s) in &pairs {
            for (r, row) in m.iter_mut().enumerate() {
                for c in 0..3 {
                    row[c] += u[r] * u[c];
                }
                row[3] += u[r] * (s[k] - o[k]);
            }
        }
        solve(m)
    };
    let (x, y) = (axis(0)?, axis(1)?);
    let close = pairs.iter().all(|(u, s)| {
        let at = |c: &[f64; 3], k: usize| c[0] + u[1] * c[1] + u[2] * c[2] + o[k];
        (at(&x, 0) - s[0]).hypot(at(&y, 1) - s[1]) < OFF
    });
    // Along the text, and up it.
    let (along, up) = ([x[1], y[1]], [x[2], y[2]]);
    let (w, h) = (along[0].hypot(along[1]), up[0].hypot(up[1]));
    let square = (along[0] * up[0] + along[1] * up[1]).abs() < 0.02 * w * h;
    if !close || !square || h < 100.0 || w < 100.0 {
        return None;
    }
    let mirror = along[0] * up[1] - along[1] * up[0] < 0.0;
    let k = if mirror { -1.0 } else { 1.0 };
    let mut deg = (k * along[1])
        .atan2(k * along[0])
        .to_degrees()
        .rem_euclid(360.0);
    // Whole degrees that rounding took a hair off.
    if (deg - deg.round()).abs() < 0.05 {
        deg = deg.round() % 360.0;
    }
    let height = Length(h.round() as i64);
    let length = ((w / h - 1.0).abs() > 0.01)
        .then(|| Length::from_mil(select::text_length(words, height.mil()) * w / h));
    Some(Note {
        what: What::Text {
            text: words.to_string(),
            at: Point {
                x: Length((x[0] + o[0]).round() as i64),
                y: Length((y[0] + o[1]).round() as i64),
            },
            rotation_deg: deg,
            length,
        },
        layer: strokes[0].layer.clone(),
        height,
        width: strokes[0].width,
        mirror,
    })
}

/// Every part's text strokes, by part.
fn strokes_by_part(board: &Board) -> HashMap<u32, Vec<usize>> {
    let mut out: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, t) in board.geometry.tracks.iter().enumerate() {
        if let (Some(c), true) = (t.component, t.text) {
            out.entry(c).or_default().push(i);
        }
    }
    out
}

fn strokes_of(board: &Board, part: usize) -> Vec<usize> {
    let g = &board.geometry;
    (0..g.tracks.len())
        .filter(|&i| g.tracks[i].text && g.tracks[i].component == Some(part as u32))
        .collect()
}

/// Where `mine` (a part's text strokes) writes `words`: on the silkscreen
/// first, as a part may give its name on an assembly layer too.
fn among(board: &Board, mine: &[usize], words: &str) -> Option<Label> {
    if words.trim().is_empty() {
        return None;
    }
    let g = &board.geometry;
    let n = font::text_tracks(
        words,
        &font::Placing {
            at: Point::default(),
            height: Length(1_000_000),
            width: Length(1),
            rotation_deg: 0.0,
            mirror: false,
            length: None,
        },
        LayerRef::TopSilk,
        None,
    )
    .len();
    if n == 0 {
        return None;
    }
    let silk = |w: &[usize]| {
        let l = &g.tracks[w[0]].layer;
        matches!(l, LayerRef::TopSilk | LayerRef::BottomSilk)
    };
    let first = mine.windows(n).filter(|w| silk(w));
    let then = mine.windows(n).filter(|w| !silk(w));
    first.chain(then).find_map(|w| {
        let s: Vec<&Track> = w.iter().map(|&i| &g.tracks[i]).collect();
        if s.iter()
            .any(|t| t.layer != s[0].layer || t.width != s[0].width)
        {
            return None;
        }
        Some(Label {
            tracks: w.to_vec(),
            note: fit(words, &s)?,
        })
    })
}

/// The part's designator on the board, if it shows.
pub fn designator(board: &Board, part: usize) -> Option<Label> {
    let c = board.components.get(part)?;
    among(board, &strokes_of(board, part), &c.designator)
}

fn value(c: &Component) -> Option<&str> {
    c.param(&["Comment", "Value"])
}

/// The designator and the value each part shows, for formats that hold
/// text as text.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub names: Vec<Option<Label>>,
    pub values: Vec<Option<Label>>,
}

impl Shown {
    pub fn of(board: &Board) -> Shown {
        let all = strokes_by_part(board);
        let mut out = Shown::default();
        for (i, c) in board.components.iter().enumerate() {
            let mine = all.get(&(i as u32)).map_or(&[][..], |v| v);
            let name = among(board, mine, &c.designator);
            let taken = |k: &usize| name.as_ref().is_some_and(|l| l.tracks.contains(k));
            let rest: Vec<usize> = mine.iter().copied().filter(|k| !taken(k)).collect();
            out.values
                .push(value(c).and_then(|v| among(board, &rest, v)));
            out.names.push(name);
        }
        out
    }

    /// The tracks these labels are drawn with.
    pub fn tracks(&self) -> impl Iterator<Item = usize> + '_ {
        let all = self.names.iter().chain(&self.values).flatten();
        all.flat_map(|l| l.tracks.iter().copied())
    }
}

/// The part's text that stroke `i` is of: its designator, its value, or
/// whatever else is written there.
pub fn label_at(board: &Board, i: usize) -> Option<Vec<usize>> {
    let g = &board.geometry;
    let t = g.tracks.get(i).filter(|t| t.text)?;
    let part = t.component? as usize;
    let c = board.components.get(part)?;
    let mine = strokes_of(board, part);
    let mut known: BTreeSet<usize> = BTreeSet::new();
    for words in [Some(c.designator.as_str()), value(c)]
        .into_iter()
        .flatten()
    {
        if let Some(l) = among(board, &mine, words) {
            if l.tracks.contains(&i) {
                return Some(l.tracks);
            }
            known.extend(l.tracks);
        }
    }
    Some(
        mine.into_iter()
            .filter(|k| !known.contains(k) && g.tracks[*k].layer == t.layer)
            .collect(),
    )
}

/// The part whose label the selection is, with what it writes when that is
/// its designator or value.
pub fn only(board: &Board, sel: &Sel) -> Option<(usize, Option<Label>)> {
    let first = *sel.tracks.iter().next()?;
    if sel.len() != sel.tracks.len() {
        return None;
    }
    let t = board.geometry.tracks.get(first)?;
    let part = t.component? as usize;
    let whole = label_at(board, first)?;
    if whole.len() != sel.tracks.len() || !whole.iter().all(|i| sel.tracks.contains(i)) {
        return None;
    }
    let c = board.components.get(part)?;
    let label = [Some(c.designator.as_str()), value(c)]
        .into_iter()
        .flatten()
        .find_map(|w| among(board, &whole, w));
    Some((part, label))
}

/// The edits that put `to` in place of a label's strokes, or draw it anew
/// (`old` empty) or take it away (`to` none).
pub fn put(board: &Board, part: usize, old: &[usize], to: Option<&Note>) -> (Vec<Edit>, Sel) {
    put_all(board, vec![(part, old.to_vec(), to.cloned())])
}

/// `put` for many labels: every old stroke goes, then the new ones come.
fn put_all(board: &Board, mut puts: Vec<(usize, Vec<usize>, Option<Note>)>) -> (Vec<Edit>, Sel) {
    let g = &board.geometry;
    let mut gone: Vec<usize> = puts.iter().flat_map(|p| p.1.clone()).collect();
    gone.sort_unstable();
    let mut edits: Vec<Edit> = gone
        .iter()
        .rev()
        .map(|&i| Edit::RemoveTrack {
            index: i,
            track: g.tracks[i].clone(),
        })
        .collect();
    let place = |old: &[usize]| old.iter().copied().min().unwrap_or(g.tracks.len());
    puts.sort_by_key(|p| place(&p.1));
    let mut sel = Sel::default();
    let mut added = 0;
    for (part, old, note) in &puts {
        // Where the first old stroke was, counted in the list as it is by
        // then.
        let at = place(old);
        let start = at - gone.partition_point(|&i| i < at);
        for mut track in note.as_ref().map(Note::strokes).unwrap_or_default() {
            track.component = Some(*part as u32);
            sel.tracks.insert(start + added);
            edits.push(Edit::InsertTrack {
                index: start + added,
                track,
            });
            added += 1;
        }
    }
    (edits, sel)
}

/// The edits that rewrite the labels of renamed parts: (part, old
/// designator, new). `board` still has, or already has, the new names.
pub fn relabel(board: &Board, names: &[(usize, String, String)]) -> Vec<Edit> {
    let all = strokes_by_part(board);
    let found: Vec<(usize, Label, &str)> = names
        .iter()
        .filter(|(_, a, b)| a != b && !b.is_empty())
        .filter_map(|(part, a, b)| {
            let l = among(board, all.get(&(*part as u32))?, a)?;
            Some((*part, l, b.as_str()))
        })
        .collect();
    let mut puts = Vec::new();
    for (part, l, name) in found {
        let mut n = l.note;
        if let What::Text { text, length, .. } = &mut n.what {
            // Squeezed as much as before.
            if let Some(len) = length {
                let was = select::text_length(text, n.height.mil()).max(1e-6);
                *length = Some(Length::from_mil(
                    select::text_length(name, n.height.mil()) * len.mil() / was,
                ));
            }
            *text = name.to_string();
        }
        puts.push((part, l.tracks, Some(n)));
    }
    put_all(board, puts).0
}

type Box4 = [f64; 4];

fn overlap(a: Box4, b: Box4) -> f64 {
    let w = a[2].min(b[2]) - a[0].max(b[0]);
    let h = a[3].min(b[3]) - a[1].max(b[1]);
    if w > 0.0 && h > 0.0 {
        w * h
    } else {
        0.0
    }
}

/// Boxes by cell, to look up those near a place.
#[derive(Default)]
struct Near(HashMap<(i32, i32), Vec<(Box4, f64)>>);

impl Near {
    const CELL: f64 = 100.0;
    fn cells(b: Box4) -> impl Iterator<Item = (i32, i32)> {
        let c = |v: f64| (v / Self::CELL).floor() as i32;
        let (x, y) = (c(b[0])..=c(b[2]), c(b[1])..=c(b[3]));
        x.flat_map(move |i| y.clone().map(move |j| (i, j)))
    }
    fn add(&mut self, b: Box4, weight: f64) {
        for c in Self::cells(b) {
            self.0.entry(c).or_default().push((b, weight));
        }
    }
    /// How much of `b` is covered, by weight. A box in several cells counts
    /// in the cell of its overlap's lower left corner alone.
    fn covered(&self, b: Box4) -> f64 {
        let mut sum = 0.0;
        for c in Self::cells(b) {
            for (o, w) in self.0.get(&c).into_iter().flatten() {
                let at = [b[0].max(o[0]), b[1].max(o[1])].map(|v| (v / Self::CELL).floor() as i32);
                if (at[0], at[1]) == c {
                    sum += overlap(b, *o) * w;
                }
            }
        }
        sum
    }
}

fn extent(note: &Note) -> Option<Box4> {
    let w = note.width.mil() / 2.0;
    let mut b: Option<Box4> = None;
    for t in note.strokes() {
        for p in [t.start, t.end] {
            let (x, y) = (p.x.mil(), p.y.mil());
            let o = b.unwrap_or([x, y, x, y]);
            b = Some([o[0].min(x), o[1].min(y), o[2].max(x), o[3].max(y)]);
        }
    }
    b.map(|b| [b[0] - w, b[1] - w, b[2] + w, b[3] + w])
}

/// A label's place such that its box is centred on `c`.
fn centred(mut n: Note, c: [f64; 2]) -> Option<Note> {
    let b = extent(&n)?;
    if let What::Text { at, .. } = &mut n.what {
        at.x.0 += Length::from_mil(c[0] - (b[0] + b[2]) / 2.0).0;
        at.y.0 += Length::from_mil(c[1] - (b[1] + b[3]) / 2.0).0;
    }
    Some(n)
}

/// Whether two labels are drawn alike, to what the eye can see.
pub fn same_place(a: &Note, b: &Note) -> bool {
    let near = |a: Length, b: Length| (a.mil() - b.mil()).abs() < 0.05;
    let (What::Text { at: p, .. }, What::Text { at: q, .. }) = (&a.what, &b.what) else {
        return false;
    };
    let turn = |n: &Note| match n.what {
        What::Text { rotation_deg, .. } => rotation_deg,
        What::Dim { .. } | What::Gauge { .. } => 0.0,
    };
    near(p.x, q.x)
        && near(p.y, q.y)
        && near(a.height, b.height)
        && near(a.width, b.width)
        && (turn(a) - turn(b)).abs() < 0.05
}

/// A new designator label for a part that shows none, above it.
pub fn fresh(board: &Board, part: usize) -> Option<Note> {
    let c = board.components.get(part)?;
    let b = select::part_bounds(board, part)?;
    let layer = match c.side {
        Side::Top => LayerRef::TopSilk,
        Side::Bottom => LayerRef::BottomSilk,
    };
    let style = TextStyle {
        height: 40.0,
        width: 6.0,
        ..TextStyle::on(layer)
    };
    let n = Note::text(&c.designator, [0.0, 0.0], &style);
    centred(n, [(b[0] + b[2]) / 2.0, b[3] + 10.0 + 20.0])
}

/// How the labels of many parts are laid out.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    /// Cap height and stroke for all; `None` keeps each one's own.
    pub size: Option<(f64, f64)>,
    /// Room between a label and what it stays clear of.
    pub gap: f64,
    /// Labels may stand upright (read from the right).
    pub upright: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            size: None,
            gap: 6.0,
            upright: true,
        }
    }
}

/// What a layout did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Laid {
    pub moved: usize,
    /// Labels still over a pad, silkscreen or another label.
    pub crowded: usize,
}

/// Puts the designators of `parts` beside their parts, clear of pads,
/// silkscreen and one another where there is room (Altium's Position
/// Component Text, but looking at what is around). Hidden ones stay hidden.
pub fn arrange(board: &Board, parts: &BTreeSet<usize>, how: &Layout) -> (Vec<Edit>, Laid) {
    let g = &board.geometry;
    let bounds = select::all_part_bounds(board);
    let mine = strokes_by_part(board);
    let mut todo: Vec<(usize, Label)> = parts
        .iter()
        .filter_map(|&p| {
            let l = among(
                board,
                mine.get(&(p as u32))?,
                &board.components.get(p)?.designator,
            )?;
            matches!(l.note.layer, LayerRef::TopSilk | LayerRef::BottomSilk).then_some((p, l))
        })
        .collect();
    let moving: BTreeSet<usize> = todo.iter().flat_map(|t| t.1.tracks.clone()).collect();
    let copper = board.stackup.copper_layers().count().max(1) as u8;
    let mut sides = [Near::default(), Near::default()];
    let both = |sides: &mut [Near; 2], on: [bool; 2], b: Box4, w: f64| {
        for (s, on) in sides.iter_mut().zip(on) {
            if on {
                s.add(b, w);
            }
        }
    };
    for p in &g.pads {
        let on = match p.layer {
            LayerRef::AllCopper => [true, true],
            LayerRef::Copper(l) => [l == 0, l + 1 == copper],
            _ => continue,
        };
        let (s, c) = p.rotation_deg.to_radians().sin_cos();
        let (w, h) = (p.size_x.mil() / 2.0, p.size_y.mil() / 2.0);
        let r = [
            w * c.abs() + h * s.abs() + 4.0,
            w * s.abs() + h * c.abs() + 4.0,
        ];
        let (x, y) = (p.at.x.mil(), p.at.y.mil());
        both(
            &mut sides,
            on,
            [x - r[0], y - r[1], x + r[0], y + r[1]],
            4.0,
        );
    }
    // Part bodies: ink there is hidden once the part is on.
    for (i, b) in bounds.iter().enumerate() {
        if let Some(b) = b {
            let top = board.components[i].side == Side::Top;
            both(&mut sides, [top, !top], *b, 2.0);
        }
    }
    for (i, t) in g.tracks.iter().enumerate() {
        let on = match t.layer {
            LayerRef::TopSilk => [true, false],
            LayerRef::BottomSilk => [false, true],
            _ => continue,
        };
        if moving.contains(&i) || (t.component.is_some() && !t.text) {
            continue;
        }
        let w = t.width.mil() / 2.0;
        let (a, b) = (t.start, t.end);
        let (x, y) = ([a.x.mil(), b.x.mil()], [a.y.mil(), b.y.mil()]);
        // Its box, for a sloping line much more than the line: count less.
        let straight = (x[0] - x[1]).abs() < 1.0 || (y[0] - y[1]).abs() < 1.0;
        both(
            &mut sides,
            on,
            [
                x[0].min(x[1]) - w,
                y[0].min(y[1]) - w,
                x[0].max(x[1]) + w,
                y[0].max(y[1]) + w,
            ],
            if t.text || straight { 3.0 } else { 1.0 },
        );
    }
    let edge = {
        let o = &g.outline;
        (o.len() > 2).then(|| {
            o.iter()
                .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
                    let (x, y) = (p.x.mil(), p.y.mil());
                    [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)]
                })
        })
    };
    // Small parts have the least choice.
    let area = |b: &Option<Box4>| b.map_or(0.0, |b| (b[2] - b[0]) * (b[3] - b[1]));
    todo.sort_by(|a, b| area(&bounds[a.0]).total_cmp(&area(&bounds[b.0])));
    let mut done = Laid::default();
    let mut puts = Vec::new();
    for (part, l) in todo {
        let Some(b) = bounds[part] else { continue };
        let side = usize::from(l.note.layer == LayerRef::BottomSilk);
        let mut n = l.note.clone();
        if let Some((h, w)) = how.size {
            (n.height, n.width) = (Length::from_mil(h), Length::from_mil(w));
            if let What::Text { length, .. } = &mut n.what {
                *length = None;
            }
        }
        let c = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
        let mut best: Option<(f64, Note, Box4)> = None;
        // From below, upright text reads the other way.
        let up = if n.mirror { 270.0 } else { 90.0 };
        for (turned, deg) in [(false, 0.0), (true, up)] {
            if turned && !how.upright {
                continue;
            }
            if let What::Text { rotation_deg, .. } = &mut n.what {
                *rotation_deg = deg;
            }
            let Some(e) = extent(&n) else { continue };
            let (w, h) = ((e[2] - e[0]) / 2.0, (e[3] - e[1]) / 2.0);
            for (step, far) in [0.0, 20.0, 45.0, 80.0].into_iter().enumerate() {
                let (dx, dy) = (
                    (b[2] - b[0]) / 2.0 + w + how.gap + far,
                    (b[3] - b[1]) / 2.0 + h + how.gap + far,
                );
                // Beside, and lined up with the part's edges.
                let (ex, ey) = ((b[2] - b[0]) / 2.0 - w, (b[3] - b[1]) / 2.0 - h);
                let spots = [
                    ([0.0, dy], 0.0),
                    ([0.0, -dy], 1.0),
                    ([dx, 0.0], 2.0),
                    ([-dx, 0.0], 2.0),
                    ([ex, dy], 3.0),
                    ([-ex, dy], 3.0),
                    ([ex, -dy], 4.0),
                    ([-ex, -dy], 4.0),
                    ([dx, ey], 5.0),
                    ([dx, -ey], 5.0),
                    ([-dx, ey], 5.0),
                    ([-dx, -ey], 5.0),
                ];
                for (o, rank) in spots {
                    let at = [c[0] + o[0], c[1] + o[1]];
                    let q = [at[0] - w, at[1] - h, at[0] + w, at[1] + h];
                    let room = [
                        q[0] - how.gap * 0.5,
                        q[1] - how.gap * 0.5,
                        q[2] + how.gap * 0.5,
                        q[3] + how.gap * 0.5,
                    ];
                    let mut cost = sides[side].covered(room);
                    if let Some(e) = edge {
                        cost += ((room[2] - room[0]) * (room[3] - room[1]) - overlap(room, e))
                            .max(0.0)
                            * 5.0;
                    }
                    // Any clear spot beats any covered one; then the near
                    // one, lying flat, above.
                    let score =
                        cost * 1000.0 + step as f64 * 20.0 + rank + if turned { 12.0 } else { 0.0 };
                    if best.as_ref().is_none_or(|x| score < x.0) {
                        if let Some(m) = centred(n.clone(), at) {
                            best = Some((score, m, q));
                        }
                    }
                }
            }
        }
        let Some((score, m, q)) = best else { continue };
        if score >= 1000.0 {
            done.crowded += 1;
        }
        sides[side].add(q, 4.0);
        if !same_place(&m, &l.note) {
            done.moved += 1;
            puts.push((part, l.tracks, Some(m)));
        }
    }
    (put_all(board, puts).0, done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::place::{place, Placement};
    use crate::{Fab, Pad, PadShape};

    fn part(b: &mut Board, name: &str, x: f64, y: f64) -> usize {
        let i = b.components.len();
        b.components.push(Component {
            designator: name.into(),
            footprint: "R0402".into(),
            library_ref: None,
            x: Length::from_mil(x),
            y: Length::from_mil(y),
            rotation_deg: 0.0,
            side: Side::Top,
            sheet: None,
            params: [("Value".to_string(), "10k".to_string())].into(),
            locked: false,
        });
        for (k, dx) in [-20.0, 20.0].into_iter().enumerate() {
            b.geometry.pads.push(Pad {
                layer: LayerRef::Copper(0),
                net: None,
                component: Some(i as u32),
                name: (k + 1).to_string(),
                at: Point::mil(x + dx, y),
                size_x: Length::from_mil(20.0),
                size_y: Length::from_mil(24.0),
                hole: Length(0),
                shape: PadShape::Rect,
                rotation_deg: 0.0,
                outline: Vec::new(),
                stack: Vec::new(),
                fab: Fab::default(),
            });
        }
        for (w, dy) in [(name, 30.0), ("10k", -60.0)] {
            let n = Note::text(w, [x - 30.0, y + dy], &TextStyle::on(LayerRef::TopSilk));
            for e in put(b, i, &[], Some(&n)).0 {
                e.apply(b);
            }
        }
        i
    }

    fn words(l: &Label) -> &str {
        match &l.note.what {
            What::Text { text, .. } => text,
            _ => "",
        }
    }

    #[test]
    fn labels_are_known_by_their_shape() {
        let mut b = Board::default();
        part(&mut b, "R12", 500.0, 500.0);
        let i = part(&mut b, "C7", 900.0, 500.0);
        // However the part is turned and flipped.
        let from = Placement::of(&b, i).unwrap();
        let to = Placement {
            rotation_deg: 137.0,
            side: Side::Bottom,
            ..from
        };
        place(&mut b, i, from, to);
        let l = designator(&b, i).unwrap();
        assert_eq!(words(&l), "C7");
        assert!(l.note.mirror);
        assert_eq!(l.note.layer, LayerRef::BottomSilk);
        assert!((l.note.height.mil() - 60.0).abs() < 0.01);
        // Its own strokes are what it draws.
        for (t, &k) in l.note.strokes().iter().zip(&l.tracks) {
            let was = &b.geometry.tracks[k];
            assert!((t.start.x.0 - was.start.x.0).abs() < 100);
            assert!((t.end.y.0 - was.end.y.0).abs() < 100);
        }
        // A stroke gives its own word, not the other.
        let v = label_at(&b, l.tracks[0]).unwrap();
        assert_eq!(v, l.tracks);
        let other = strokes_of(&b, i)
            .into_iter()
            .find(|k| !l.tracks.contains(k))
            .unwrap();
        let sel = Sel {
            tracks: label_at(&b, other).unwrap().into_iter().collect(),
            ..Sel::default()
        };
        let (p, l) = only(&b, &sel).unwrap();
        assert_eq!((p, words(&l.unwrap())), (i, "10k"));
        assert!(among(&b, &strokes_of(&b, i), "C8").is_none());
    }

    #[test]
    fn a_renamed_part_prints_its_new_name() {
        let mut b = Board::default();
        for (n, x) in [("R1", 500.0), ("R2", 800.0)] {
            part(&mut b, n, x, 500.0);
        }
        let before = b.geometry.tracks.clone();
        let names = [
            (0, "R1".to_string(), "R100".to_string()),
            (1, "R2".to_string(), "R1".to_string()),
        ];
        let e = relabel(&b, &names);
        for (i, _, n) in &names {
            b.components[*i].designator = n.clone();
        }
        e.iter().for_each(|e| e.apply(&mut b));
        for i in 0..2 {
            assert!(designator(&b, i).is_some(), "{i}");
        }
        e.iter().rev().for_each(|e| e.inverse().apply(&mut b));
        assert_eq!(b.geometry.tracks.len(), before.len());
        let same = b.geometry.tracks.iter().zip(&before);
        assert!(same.into_iter().all(|(a, b)| a.start == b.start));
    }

    #[test]
    fn labels_are_laid_out_clear_of_everything() {
        let mut b = Board::default();
        // Two rows of close parts; every label starts on its neighbour.
        for k in 0..12 {
            let (r, c) = (k / 6, k % 6);
            part(
                &mut b,
                &format!("R{}", k + 1),
                500.0 + 200.0 * c as f64,
                500.0 + 80.0 * r as f64,
            );
        }
        // Values out of the way.
        let gone: BTreeSet<usize> = (0..12)
            .flat_map(|i| among(&b, &strokes_of(&b, i), "10k").unwrap().tracks)
            .collect();
        let mut k = 0;
        b.geometry.tracks.retain(|_| {
            k += 1;
            !gone.contains(&(k - 1))
        });
        let how = Layout {
            size: Some((30.0, 5.0)),
            ..Layout::default()
        };
        let (e, done) = arrange(&b, &(0..12).collect(), &how);
        assert_eq!((done.moved, done.crowded), (12, 0));
        e.iter().for_each(|e| e.apply(&mut b));
        // Done again, all stay.
        let (e, done) = arrange(&b, &(0..12).collect(), &how);
        assert!(e.is_empty() && done.moved == 0, "{done:?}");
        let boxes: Vec<Box4> = (0..12)
            .map(|i| extent(&designator(&b, i).unwrap().note).unwrap())
            .collect();
        for i in 0..12 {
            for j in 0..12 {
                assert!(i == j || overlap(boxes[i], boxes[j]) == 0.0);
                let p = select::part_bounds(&b, j).unwrap();
                assert_eq!(overlap(boxes[i], p), 0.0, "{i} over {j}");
            }
        }
    }

    #[test]
    fn a_hidden_label_comes_back_above() {
        let mut b = Board::default();
        let i = part(&mut b, "R1", 500.0, 500.0);
        let l = designator(&b, i).unwrap();
        put(&b, i, &l.tracks, None)
            .0
            .iter()
            .for_each(|e| e.apply(&mut b));
        assert!(designator(&b, i).is_none());
        let n = fresh(&b, i).unwrap();
        put(&b, i, &[], Some(&n))
            .0
            .iter()
            .for_each(|e| e.apply(&mut b));
        let l = designator(&b, i).unwrap();
        assert!(extent(&l.note).unwrap()[1] > 512.0);
    }
}
