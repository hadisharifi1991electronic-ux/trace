//! Placed text and dimensions as things of their own. The board draws
//! them as strokes (tracks); a note says what a set of strokes writes, so
//! it can be picked, moved, reworded and deleted whole.
//!
//! Nothing ties the two but the strokes themselves: a note stands only
//! while the board holds every stroke it draws. An edit that knows nothing
//! of notes and changes some leaves the rest as loose lines, never a note
//! that says what the board does not show.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::edit::Edit;
use crate::font::{self, Placing};
use crate::gauge::{self, Gauge};
use crate::select::{self, Sel, TextStyle, Units};
use crate::{Board, LayerRef, Length, Point, Track};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum What {
    Text {
        /// Lines after the first go down the page.
        text: String,
        /// Start of the first line's baseline.
        at: Point,
        rotation_deg: f64,
        /// Stretched or squeezed to this length, as the source tool has it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<Length>,
    },
    /// A linear dimension; its line lies `offset` to the left of a→b.
    Dim {
        a: Point,
        b: Point,
        offset: Length,
        units: Units,
    },
    /// The other kinds of dimension.
    Gauge {
        kind: Gauge,
        points: Vec<Point>,
        units: Units,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub what: What,
    pub layer: LayerRef,
    /// Cap height.
    pub height: Length,
    /// Stroke width.
    pub width: Length,
    /// Reads from below.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mirror: bool,
}

fn mil(p: Point) -> [f64; 2] {
    [p.x.mil(), p.y.mil()]
}

impl Note {
    pub fn text(text: &str, at: [f64; 2], s: &TextStyle) -> Note {
        Note {
            what: What::Text {
                text: text.to_string(),
                at: Point {
                    x: Length::from_mil(at[0]),
                    y: Length::from_mil(at[1]),
                },
                rotation_deg: s.rotation_deg,
                length: None,
            },
            layer: s.layer.clone(),
            height: Length::from_mil(s.height),
            width: Length::from_mil(s.width),
            mirror: s.mirror,
        }
    }

    pub fn dimension(a: [f64; 2], b: [f64; 2], offset: f64, s: &TextStyle, units: Units) -> Note {
        let pt = |p: [f64; 2]| Point {
            x: Length::from_mil(p[0]),
            y: Length::from_mil(p[1]),
        };
        Note {
            what: What::Dim {
                a: pt(a),
                b: pt(b),
                offset: Length::from_mil(offset),
                units,
            },
            ..Note::text("", a, s)
        }
    }

    pub fn gauge(kind: Gauge, points: &[[f64; 2]], s: &TextStyle, units: Units) -> Note {
        let pt = |p: &[f64; 2]| Point::mil(p[0], p[1]);
        Note {
            what: What::Gauge {
                kind,
                points: points.iter().map(pt).collect(),
                units,
            },
            ..Note::text("", [0.0; 2], s)
        }
    }

    fn gauge_parts(&self) -> Option<(Vec<Track>, Note)> {
        let What::Gauge {
            kind,
            points,
            units,
        } = &self.what
        else {
            return None;
        };
        let p: Vec<[f64; 2]> = points.iter().map(|&p| mil(p)).collect();
        gauge::parts(*kind, &p, &self.style(), *units)
    }

    /// The strokes it draws.
    pub fn strokes(&self) -> Vec<Track> {
        match &self.what {
            What::Text {
                text,
                at,
                rotation_deg,
                length,
            } => {
                let (s, c) = rotation_deg.to_radians().sin_cos();
                let mut out = Vec::new();
                for (i, line) in text.lines().enumerate() {
                    let down = i as f64 * self.height.0 as f64 * 1.6;
                    let p = Placing {
                        at: Point {
                            x: Length(at.x.0 + (down * s) as i64),
                            y: Length(at.y.0 - (down * c) as i64),
                        },
                        height: self.height,
                        width: self.width,
                        rotation_deg: *rotation_deg,
                        mirror: self.mirror,
                        length: *length,
                    };
                    out.extend(font::text_tracks(line, &p, self.layer.clone(), None));
                }
                out
            }
            What::Dim {
                a,
                b,
                offset,
                units,
            } => select::dimension(mil(*a), mil(*b), offset.mil(), &self.style(), *units),
            What::Gauge { .. } => self.gauge_parts().map_or(Vec::new(), |(mut out, label)| {
                out.extend(label.strokes());
                out
            }),
        }
    }

    fn style(&self) -> TextStyle {
        TextStyle {
            layer: self.layer.clone(),
            height: self.height.mil(),
            width: self.width.mil(),
            rotation_deg: 0.0,
            mirror: self.mirror,
        }
    }

    /// What it writes, as text alone: itself, or a dimension's length.
    pub fn label(&self) -> Option<Note> {
        match &self.what {
            What::Text { .. } => Some(self.clone()),
            What::Dim {
                a,
                b,
                offset,
                units,
            } => {
                let (a, b) = (mil(*a), mil(*b));
                select::dimension_parts(a, b, offset.mil(), &self.style(), *units).map(|p| p.1)
            }
            What::Gauge { .. } => self.gauge_parts().map(|p| p.1),
        }
    }

    /// With every point sent through `f`, and turned by `deg`.
    pub(crate) fn moved(&self, f: impl Fn(Point) -> Point, deg: f64) -> Note {
        let mut n = self.clone();
        match &mut n.what {
            What::Text {
                at, rotation_deg, ..
            } => {
                *at = f(*at);
                *rotation_deg = (*rotation_deg + deg).rem_euclid(360.0);
            }
            What::Dim { a, b, .. } => (*a, *b) = (f(*a), f(*b)),
            What::Gauge { kind, points, .. } => {
                points.iter_mut().for_each(|p| *p = f(*p));
                if let Gauge::Along(d) = kind {
                    *d = (*d + deg).rem_euclid(180.0);
                }
            }
        }
        n
    }

    /// "Text “REV A”" or "Dimension".
    pub fn describe(&self) -> String {
        match &self.what {
            What::Text { text, .. } => {
                let first = text.lines().next().unwrap_or_default();
                let short: String = first.chars().take(24).collect();
                let more = if short.len() < text.trim_end().len() {
                    "…"
                } else {
                    ""
                };
                format!("Text \u{201c}{short}{more}\u{201d}")
            }
            What::Dim { .. } => "Dimension".into(),
            What::Gauge { kind, .. } => kind.label().into(),
        }
    }
}

/// Which tracks draw each note, in the order [`Note::strokes`] gives them;
/// `None` for a note some of whose strokes are gone.
pub fn held(notes: &[Note], tracks: &[Track]) -> Vec<Option<Vec<usize>>> {
    if notes.is_empty() {
        return Vec::new();
    }
    let mut at: HashMap<(Point, Point), Vec<usize>> = HashMap::new();
    for (i, t) in tracks.iter().enumerate().rev() {
        if t.component.is_none() && t.net.is_none() {
            at.entry((t.start, t.end)).or_default().push(i);
        }
    }
    notes
        .iter()
        .map(|n| {
            let mut mine: Vec<usize> = Vec::new();
            for s in n.strokes() {
                let same = |&i: &usize| {
                    let t = &tracks[i];
                    t.layer == s.layer && t.width == s.width && t.text == s.text
                };
                // Strokes of an earlier note are not taken twice.
                let found = at.get_mut(&(s.start, s.end)).and_then(|v| {
                    let k = v.iter().rposition(same)?;
                    Some(v.remove(k))
                });
                match found {
                    Some(i) => mine.push(i),
                    None => {
                        for i in mine {
                            let t = &tracks[i];
                            at.entry((t.start, t.end)).or_default().push(i);
                        }
                        return None;
                    }
                }
            }
            (!mine.is_empty()).then_some(mine)
        })
        .collect()
}

/// The board's notes and the tracks of each.
pub fn of(board: &Board) -> Vec<Option<Vec<usize>>> {
    held(&board.geometry.notes, &board.geometry.tracks)
}

/// The board's texts and dimensions' lengths, for a format that holds text
/// as text, and which tracks draw them (true).
pub fn labels(board: &Board) -> (Vec<Note>, Vec<bool>) {
    labels_but(board, |_, _| false)
}

/// As [`labels`], for a format that also holds the notes `whole` picks as
/// they are (by number): all their tracks count as drawn, and they give no label.
pub fn labels_but(board: &Board, whole: impl Fn(usize, &Note) -> bool) -> (Vec<Note>, Vec<bool>) {
    let g = &board.geometry;
    let mut drawn = vec![false; g.tracks.len()];
    let mut out = Vec::new();
    for (k, (m, n)) in of(board).into_iter().zip(&g.notes).enumerate() {
        let (Some(m), Some(l)) = (m, n.label()) else {
            continue;
        };
        if whole(k, n) {
            m.into_iter().for_each(|i| drawn[i] = true);
            continue;
        }
        // A dimension's label comes after its lines.
        for i in m.into_iter().filter(|&i| g.tracks[i].text) {
            drawn[i] = true;
        }
        out.push(l);
    }
    (out, drawn)
}

/// The note that is all of the selection.
pub fn only(board: &Board, sel: &Sel) -> Option<usize> {
    if sel.tracks.is_empty() || sel.len() != sel.tracks.len() {
        return None;
    }
    of(board).iter().position(|m| {
        m.as_ref().is_some_and(|m| {
            m.len() == sel.tracks.len() && m.iter().all(|i| sel.tracks.contains(i))
        })
    })
}

/// How many notes are wholly selected, and how many tracks are not theirs.
pub fn count(board: &Board, sel: &Sel) -> (usize, usize) {
    let mut left = sel.tracks.len();
    let mut n = 0;
    if left > 0 {
        for m in of(board).into_iter().flatten() {
            if m.iter().all(|i| sel.tracks.contains(i)) {
                n += 1;
                left -= m.len();
            }
        }
    }
    (n, left)
}

/// Whether the selection is one text, dimension or part's label.
pub fn is_text(board: &Board, sel: &Sel) -> bool {
    only(board, sel).is_some() || crate::part_text::only(board, sel).is_some()
}

/// What is selected, in a few words: "Text “REV A”", "2 texts, 1 via".
pub fn describe(board: &Board, sel: &Sel) -> String {
    if let Some(k) = only(board, sel) {
        return board.geometry.notes[k].describe();
    }
    if let Some((p, _)) = crate::part_text::only(board, sel) {
        return format!("{}'s label", board.components[p].designator);
    }
    let (n, left) = count(board, sel);
    if n == 0 {
        return sel.describe();
    }
    let rest = Sel {
        tracks: sel.tracks.iter().copied().take(left).collect(),
        ..sel.clone()
    };
    let notes = format!("{n} text{}", if n == 1 { "" } else { "s or dimensions" });
    if rest.is_empty() {
        notes
    } else {
        format!("{}, {notes}", rest.describe())
    }
}

/// Makes a selection hold notes whole: one with a selected stroke gets the
/// rest of them, or, with `all`, is left out unless all are selected.
pub fn whole(board: &Board, sel: &mut Sel, all: bool) {
    if sel.tracks.is_empty() {
        return;
    }
    for m in of(board).into_iter().flatten() {
        let n = m.iter().filter(|i| sel.tracks.contains(i)).count();
        if n == 0 || n == m.len() {
            continue;
        }
        for i in m {
            if all {
                sel.tracks.remove(&i);
            } else {
                sel.tracks.insert(i);
            }
        }
    }
}

/// The edit that puts `after` in place of the board's notes, if it differs.
pub(crate) fn set(board: &Board, after: Vec<Note>) -> Option<Edit> {
    let before = &board.geometry.notes;
    (*before != after).then(|| Edit::Notes {
        before: before.clone(),
        after,
    })
}

/// The edit that drops the notes with a stroke in `gone`, and those that no
/// longer stand.
pub(crate) fn without(board: &Board, gone: &BTreeSet<usize>) -> Option<Edit> {
    let after = of(board)
        .into_iter()
        .zip(&board.geometry.notes)
        .filter(|(m, _)| {
            m.as_ref()
                .is_some_and(|m| !m.iter().any(|i| gone.contains(i)))
        })
        .map(|(_, n)| n.clone())
        .collect();
    set(board, after)
}

/// Adds notes with their strokes, which come out selected.
pub fn add(board: &Board, notes: Vec<Note>) -> (Vec<Edit>, Sel) {
    let tracks = notes.iter().flat_map(Note::strokes).collect();
    let (mut edits, sel) = select::add_tracks(board, tracks);
    let mut after = board.geometry.notes.clone();
    after.extend(notes);
    edits.extend(set(board, after));
    (edits, sel)
}

/// Puts `to` in place of note `k`, which comes out selected. Nothing when
/// `to` draws nothing.
pub fn change(board: &Board, k: usize, to: Note) -> Option<(Vec<Edit>, Sel)> {
    let g = &board.geometry;
    let mut mine = of(board).get(k).cloned().flatten()?;
    let new = to.strokes();
    if new.is_empty() {
        return None;
    }
    mine.sort_unstable();
    let mut edits: Vec<Edit> = mine
        .iter()
        .rev()
        .map(|&i| Edit::RemoveTrack {
            index: i,
            track: g.tracks[i].clone(),
        })
        .collect();
    let first = g.tracks.len() - mine.len();
    let sel = Sel {
        tracks: (first..first + new.len()).collect(),
        ..Sel::default()
    };
    edits.extend(
        new.into_iter()
            .enumerate()
            .map(|(j, track)| Edit::InsertTrack {
                index: first + j,
                track,
            }),
    );
    let mut after = g.notes.clone();
    after[k] = to;
    edits.extend(set(board, after));
    Some((edits, sel))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(layer: LayerRef) -> TextStyle {
        TextStyle::on(layer)
    }

    fn put(b: &mut Board, e: &[Edit]) {
        e.iter().for_each(|e| e.apply(b));
    }

    /// A loose line, a text of two lines and a dimension.
    fn board() -> Board {
        let mut b = Board::default();
        let line = select::dimension(
            [0.0, 0.0],
            [50.0, 0.0],
            20.0,
            &style(LayerRef::TopSilk),
            Units::Mil,
        )[0]
        .clone();
        b.geometry.tracks.push(line);
        let t = Note::text("REV A\nTrace", [100.0, 100.0], &style(LayerRef::BottomSilk));
        let d = Note::dimension(
            [0.0, 0.0],
            [1000.0, 0.0],
            200.0,
            &style(LayerRef::Mechanical(1)),
            Units::Mm,
        );
        let (e, sel) = add(&b, vec![t, d]);
        put(&mut b, &e);
        assert_eq!(count(&b, &sel), (2, 0));
        b
    }

    fn pick(b: &Board, k: usize) -> Sel {
        let mut s = Sel::default();
        s.tracks.insert(of(b)[k].as_ref().unwrap()[1]);
        whole(b, &mut s, false);
        assert_eq!(only(b, &s), Some(k));
        s
    }

    #[test]
    fn a_stroke_picks_the_whole_note() {
        let b = board();
        pick(&b, 0);
        pick(&b, 1);
        // Half a note in a box that must hold it all: none of it.
        let mut half = Sel::default();
        half.tracks.insert(0);
        half.tracks.insert(of(&b)[0].as_ref().unwrap()[0]);
        whole(&b, &mut half, true);
        assert_eq!(half.tracks.into_iter().collect::<Vec<_>>(), [0]);
    }

    #[test]
    fn notes_move_and_turn_with_their_strokes() {
        let mut b = board();
        let was = b.geometry.tracks.clone();
        for k in 0..2 {
            let s = pick(&b, k);
            let e = select::move_by(&b, &s, 12.345678, -7.1);
            put(&mut b, &e);
            let s = pick(&b, k);
            let e = select::rotate(&b, &s, 37.0, None);
            put(&mut b, &e);
            pick(&b, k);
        }
        assert_eq!(b.geometry.tracks[0].start, was[0].start);
        assert_eq!(b.geometry.tracks.len(), was.len());
    }

    #[test]
    fn every_kind_of_dimension_moves_and_turns_whole() {
        let mut b = Board::default();
        let p = [[0.0, 0.0], [300.0, 100.0], [100.0, 400.0], [200.0, 200.0]];
        let s = style(LayerRef::Mechanical(1));
        let all = [
            Gauge::Along(0.0),
            Gauge::Radius,
            Gauge::Diameter,
            Gauge::Angle,
        ]
        .map(|k| Note::gauge(k, &p[..k.points()], &s, Units::Mm));
        let reads = |b: &Board| -> Vec<String> {
            let of = |n: &Note| match n.label().unwrap().what {
                What::Text { text, .. } => text,
                _ => unreachable!(),
            };
            b.geometry.notes.iter().map(of).collect()
        };
        let (e, _) = add(&b, all.to_vec());
        put(&mut b, &e);
        let was = reads(&b);
        for k in 0..4 {
            let s = pick(&b, k);
            let e = select::move_by(&b, &s, 12.345678, -7.1);
            put(&mut b, &e);
            let s = pick(&b, k);
            let e = select::rotate(&b, &s, 90.0, None);
            put(&mut b, &e);
            pick(&b, k);
        }
        assert_eq!(reads(&b), was);
    }

    #[test]
    fn copies_and_deletes() {
        let mut b = board();
        let s = pick(&b, 0);
        let clip = select::copy(&b, &s);
        let p = select::paste(&b, &clip, [3000.0, 3000.0], true);
        put(&mut b, &p.edits);
        assert_eq!(only(&b, &p.sel), Some(2));
        let s = pick(&b, 0);
        let e = select::delete(&b, &s);
        put(&mut b, &e);
        assert_eq!(b.geometry.notes.len(), 2);
        assert!(of(&b).iter().all(Option::is_some));
        for e in e.iter().rev() {
            e.inverse().apply(&mut b);
        }
        pick(&b, 0);
    }

    #[test]
    fn rewords() {
        let mut b = board();
        let mut n = b.geometry.notes[0].clone();
        if let What::Text { text, .. } = &mut n.what {
            *text = "REV B".into();
        }
        let (e, sel) = change(&b, 0, n.clone()).unwrap();
        put(&mut b, &e);
        assert_eq!(only(&b, &sel), Some(0));
        assert_eq!(b.geometry.notes[0], n);
        if let What::Text { text, .. } = &mut n.what {
            *text = " ".into();
        }
        assert!(change(&b, 0, n).is_none());
    }

    #[test]
    fn a_note_with_a_lost_stroke_is_only_lines() {
        let mut b = board();
        let gone = of(&b)[0].as_ref().unwrap()[0];
        b.geometry.tracks.remove(gone);
        assert!(of(&b)[0].is_none());
        assert!(of(&b)[1].is_some());
    }
}
