//! Editing a sheet's own graphics after they are drawn: the handles that
//! reshape a line, box or ellipse, and the words of a free text.

use crate::schematic::{Pt, SchGeom, SchText};

/// Whether an arc is a whole ellipse.
fn full(start: f64, end: f64) -> bool {
    end - start >= 359.99
}

fn on_arc(c: Pt, r: [f64; 2], deg: f64) -> Pt {
    let (s, k) = deg.to_radians().sin_cos();
    [c[0] + r[0] * k, c[1] + r[1] * s]
}

/// Points along an arc, both ends included.
pub fn arc_points(c: Pt, r: [f64; 2], start: f64, end: f64) -> Vec<Pt> {
    let n = ((end - start).abs() / 5.0).ceil().max(1.0) as usize;
    (0..=n)
        .map(|k| on_arc(c, r, start + (end - start) * k as f64 / n as f64))
        .collect()
}

/// Where a shape can be taken hold of: a line's points, a box's corners,
/// an ellipse's four ends, an arc's two.
pub fn handles(g: &SchGeom) -> Vec<Pt> {
    match g {
        SchGeom::Line(v) | SchGeom::Poly(v) => v.clone(),
        SchGeom::Rect { min, max, .. } => {
            vec![*min, [max[0], min[1]], *max, [min[0], max[1]]]
        }
        SchGeom::Arc { c, r, start, end } if full(*start, *end) => [0.0, 90.0, 180.0, 270.0]
            .iter()
            .map(|&a| on_arc(*c, *r, a))
            .collect(),
        SchGeom::Arc { c, r, start, end } => vec![on_arc(*c, *r, *start), on_arc(*c, *r, *end)],
    }
}

/// The shape with handle `k` taken to `to`: a line's point moves, a box
/// keeps the opposite corner, an ellipse its centre, an arc its radius.
/// `None` when that would leave nothing to see.
pub fn drag_handle(g: &SchGeom, k: usize, to: Pt) -> Option<SchGeom> {
    let mut g = g.clone();
    match &mut g {
        SchGeom::Line(v) | SchGeom::Poly(v) => {
            // A line drawn back to its start stays closed.
            let n = v.len();
            let closed = n > 2 && v[0] == v[n - 1];
            *v.get_mut(k)? = to;
            if closed && (k == 0 || k == n - 1) {
                (v[0], v[n - 1]) = (to, to);
            }
            if v.iter().all(|p| *p == v[0]) {
                return None;
            }
        }
        SchGeom::Rect { min, max, r } => {
            let fixed = *[*max, [min[0], max[1]], *min, [max[0], min[1]]].get(k)?;
            *min = [fixed[0].min(to[0]), fixed[1].min(to[1])];
            *max = [fixed[0].max(to[0]), fixed[1].max(to[1])];
            let (w, h) = (max[0] - min[0], max[1] - min[1]);
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            *r = [r[0].min(w / 2.0), r[1].min(h / 2.0)];
        }
        SchGeom::Arc { c, r, start, end } if full(*start, *end) => {
            let a = k % 2;
            let d = (to[a] - c[a]).abs();
            if k > 3 || d <= 0.0 {
                return None;
            }
            // A circle stays a circle.
            *r = if r[0] == r[1] {
                [d, d]
            } else if a == 0 {
                [d, r[1]]
            } else {
                [r[0], d]
            };
        }
        SchGeom::Arc { c, r, start, end } => {
            let d = [(to[0] - c[0]) / r[0], (to[1] - c[1]) / r[1]];
            if k > 1 || d == [0.0, 0.0] {
                return None;
            }
            let a = d[1].atan2(d[0]).to_degrees();
            let (s, e) = if k == 0 { (a, *end) } else { (*start, a) };
            let span = (e - s).rem_euclid(360.0);
            if span < 0.01 {
                return None;
            }
            *start = s.rem_euclid(360.0);
            *end = *start + span;
        }
    }
    Some(g)
}

/// Gives a text new words. One line grown to several hangs from its top,
/// where it was, as Altium's text frames do.
pub fn set_words(t: &mut SchText, words: &str) {
    if words.contains('\n') && !t.text.contains('\n') && t.just < 6 && t.rot == 0 {
        t.at[1] += t.size * [1.0, 0.5][(t.just / 3) as usize];
        t.just = 6 + t.just % 3;
    }
    t.text = words.to_string();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_reshape_lines_boxes_and_arcs() {
        let line = SchGeom::Line(vec![[0.0, 0.0], [100.0, 0.0]]);
        assert!(matches!(drag_handle(&line, 1, [100.0, 50.0]),
            Some(SchGeom::Line(v)) if v == [[0.0, 0.0], [100.0, 50.0]]));
        assert!(drag_handle(&line, 1, [0.0, 0.0]).is_none());
        assert!(drag_handle(&line, 2, [0.0, 0.0]).is_none());

        let ring = SchGeom::Line(vec![[0.0, 0.0], [9.0, 0.0], [9.0, 9.0], [0.0, 0.0]]);
        assert!(matches!(drag_handle(&ring, 0, [1.0, 1.0]),
            Some(SchGeom::Line(v)) if v[0] == [1.0, 1.0] && v[3] == [1.0, 1.0]));

        // Every corner lands where it is taken, past the opposite one too.
        let rect = SchGeom::Rect {
            min: [0.0, 0.0],
            max: [100.0, 50.0],
            r: [0.0, 0.0],
        };
        for k in 0..4 {
            let to = [300.0, 400.0];
            let g = drag_handle(&rect, k, to).unwrap();
            assert!(handles(&g).contains(&to), "corner {k}");
            assert!(handles(&g).contains(&handles(&rect)[(k + 2) % 4]));
        }

        let circle = SchGeom::Arc {
            c: [0.0, 0.0],
            r: [50.0, 50.0],
            start: 0.0,
            end: 360.0,
        };
        assert!(matches!(drag_handle(&circle, 3, [10.0, -80.0]),
            Some(SchGeom::Arc { r, .. }) if r == [80.0, 80.0]));

        let arc = SchGeom::Arc {
            c: [0.0, 0.0],
            r: [50.0, 50.0],
            start: 0.0,
            end: 90.0,
        };
        let g = drag_handle(&arc, 1, [-10.0, 0.0]).unwrap();
        assert!(matches!(g, SchGeom::Arc { start, end, .. }
            if start.abs() < 1e-9 && (end - 180.0).abs() < 1e-9));
    }

    #[test]
    fn a_text_grown_to_lines_keeps_its_top() {
        let mut t = SchText {
            at: [0.0, 100.0],
            text: "one".into(),
            size: 100.0,
            color: [0, 0, 0],
            rot: 0,
            just: 1,
            bold: false,
            italic: false,
            wrap: None,
            part: None,
        };
        set_words(&mut t, "one\ntwo");
        assert_eq!((t.at, t.just), ([0.0, 200.0], 7));
        set_words(&mut t, "one\ntwo\nthree");
        assert_eq!((t.at, t.just), ([0.0, 200.0], 7));
    }
}
