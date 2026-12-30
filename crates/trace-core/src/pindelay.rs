//! Pin delays (Altium's pin package delay): how long a signal takes inside
//! a part, kept on its pads ([`crate::Fab::delay_ps`]). It counts in a net's
//! length and delay, so matching lengths evens out a package or a connector
//! whose contacts are not equally long.

use crate::edit::Edit;
use crate::{Board, LayerRef};

/// The way inside its parts of every net, as mil of its own tracks (each net
/// at the speed of the track it has most of).
pub(crate) fn lengths(board: &Board) -> Vec<f64> {
    let g = &board.geometry;
    let mut way = vec![0.0; board.nets.len()];
    for p in g.pads.iter().filter(|p| p.fab.delay_ps != 0.0) {
        if let Some(w) = p.net.and_then(|n| way.get_mut(n as usize)) {
            *w += p.fab.delay_ps;
        }
    }
    if way.iter().all(|w| *w == 0.0) {
        return way;
    }
    let geo = board.layer_geometry();
    let mean = if geo.is_empty() {
        crate::impedance::DEFAULT_ER
    } else {
        geo.iter().map(|g| g.er).sum::<f64>() / geo.len() as f64
    };
    // Per net: ps and mil of its tracks.
    let mut run = vec![[0.0f64; 2]; way.len()];
    for t in &g.tracks {
        let (LayerRef::Copper(l), Some(n)) = (&t.layer, t.net) else {
            continue;
        };
        let n = n as usize;
        if way.get(n).is_none_or(|w| *w == 0.0) {
            continue;
        }
        let len = (t.end.x.mil() - t.start.x.mil()).hypot(t.end.y.mil() - t.start.y.mil());
        let per = (geo.get(*l as usize)).map_or(mean.sqrt() / 11.803, |g| {
            g.delay_ps_per_in(t.width.mil()) / 1000.0
        });
        run[n][0] += len * per;
        run[n][1] += len;
    }
    for (w, [ps, mil]) in way.iter_mut().zip(run) {
        *w /= if mil > 0.0 {
            ps / mil
        } else {
            mean.sqrt() / 11.803
        };
    }
    way
}

/// A part's pads by name with their nets and delays, as a table.
pub fn of_part(board: &Board, part: usize) -> Vec<(String, Option<u32>, f64)> {
    let mut v: Vec<_> = (board.geometry.pads.iter())
        .filter(|p| p.component == Some(part as u32) && !p.name.is_empty())
        .map(|p| (p.name.clone(), p.net, p.fab.delay_ps))
        .collect();
    v.sort_by_key(|a| natural(&a.0));
    v.dedup_by(|a, b| a.0 == b.0);
    v
}

/// A2 before A10.
fn natural(s: &str) -> (String, u64, String) {
    let i = s.find(|c: char| c.is_ascii_digit()).unwrap_or(s.len());
    let (a, rest) = s.split_at(i);
    let j = (rest.find(|c: char| !c.is_ascii_digit())).unwrap_or(rest.len());
    (
        a.to_uppercase(),
        rest[..j].parse().unwrap_or(0),
        rest[j..].into(),
    )
}

/// Sets the delays of a part's pads by name (ps); how many pads changed or
/// not were found, and the names no pad has.
pub fn set(board: &Board, part: usize, to: &[(String, f64)]) -> (Option<Edit>, Vec<String>) {
    let mut pads = Vec::new();
    let mut missing = Vec::new();
    for (name, ps) in to {
        let mut there = false;
        for (i, p) in board.geometry.pads.iter().enumerate() {
            if p.component == Some(part as u32) && p.name.trim().eq_ignore_ascii_case(name.trim()) {
                there = true;
                if (p.fab.delay_ps - ps).abs() > 1e-9 {
                    let after = crate::Fab {
                        delay_ps: *ps,
                        ..p.fab
                    };
                    pads.push((i, p.fab, after));
                }
            }
        }
        if !there {
            missing.push(name.clone());
        }
    }
    let edit = (!pads.is_empty()).then_some(Edit::Fab {
        pads,
        vias: Vec::new(),
    });
    (edit, missing)
}

/// Reads `pin, delay` lines (comma, semicolon, tab or space between); a head
/// line may say `ns` or `ps`, else ps.
pub fn read(text: &str) -> Result<Vec<(String, f64)>, String> {
    let mut out = Vec::new();
    let mut scale = 1.0;
    for (k, l) in text.lines().enumerate() {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') || l.starts_with('!') {
            continue;
        }
        let w: Vec<&str> = (l.split([',', ';', '\t', ' ']))
            .map(|v| v.trim().trim_matches('"'))
            .filter(|v| !v.is_empty())
            .collect();
        match (w.first(), w.last().and_then(|v| v.parse::<f64>().ok())) {
            (Some(n), Some(v)) if w.len() > 1 && v.is_finite() => {
                out.push((n.to_string(), v * scale));
            }
            _ if out.is_empty() => {
                if l.to_ascii_lowercase().contains("ns") {
                    scale = 1000.0;
                }
            }
            _ => return Err(format!("line {}: a pin and its delay in ps", k + 1)),
        }
    }
    if out.is_empty() {
        return Err("no lines of a pin and its delay in ps".into());
    }
    Ok(out)
}

/// The same for a whole connector from the columns solved: every other
/// column is alike, so `A1` stands for `A3`, `A5`…; for the pads the part
/// has.
pub fn every_other(board: &Board, part: usize, solved: &[(String, f64)]) -> Vec<(String, f64)> {
    let has = |n: &str| solved.iter().find(|s| s.0.eq_ignore_ascii_case(n));
    (of_part(board, part).iter())
        .filter_map(|(n, ..)| {
            let (a, c, rest) = natural(n);
            if let Some(s) = has(n) {
                return Some((n.clone(), s.1));
            }
            let like = |s: &&(String, f64)| {
                let (b, d, _) = natural(&s.0);
                rest.is_empty() && !a.is_empty() && a == b && c > 0 && c % 2 == d % 2
            };
            solved.iter().find(like).map(|s| (n.clone(), s.1))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_read() {
        let v = read("Pin,Delay (ps)\nA1, 48.7\nB2;54.2\n\nC3\t7\n").unwrap();
        assert_eq!(v[0], ("A1".to_string(), 48.7));
        assert_eq!((v.len(), v[2].1), (3, 7.0));
        assert_eq!(read("pin ns\nA1 0.05").unwrap()[0].1, 50.0);
        assert!(read("nothing here").is_err());
        assert!(read("A1 5\nwhat").is_err());
        assert!(natural("A2") < natural("A10"));
    }

    /// Matching lengths evens out what is inside the part too.
    #[test]
    fn a_part_inside_counts() {
        use crate::{Length, Net, Pad, Point, StackLayer, Track};
        let at = |x: f64, y: f64| Point {
            x: Length::from_mil(x),
            y: Length::from_mil(y),
        };
        let mut b = Board::default();
        for (kind, mil) in [
            (crate::LayerKind::Copper, 1.4),
            (crate::LayerKind::Dielectric, 8.0),
            (crate::LayerKind::Copper, 1.4),
        ] {
            b.stackup.layers.push(StackLayer {
                name: String::new(),
                altium_id: None,
                kind,
                thickness: Length::from_mil(mil),
                dielectric_constant: Some(4.0),
                loss_tangent: None,
                roughness_um: None,
                material: None,
                spec_ghz: None,
                etch_factor: None,
            });
        }
        for (n, name) in [(0, "A1"), (1, "B1")] {
            b.nets.push(Net {
                name: name.into(),
                ..Net::default()
            });
            let y = 200.0 * f64::from(n);
            b.geometry.tracks.push(Track {
                component: None,
                layer: LayerRef::Copper(0),
                net: Some(n),
                start: at(0.0, y),
                end: at(1500.0, y),
                width: Length::from_mil(8.0),
                text: false,
            });
            b.geometry.pads.push(Pad {
                layer: LayerRef::Copper(0),
                net: Some(n),
                component: Some(0),
                name: name.into(),
                at: at(0.0, y),
                size_x: Length::from_mil(20.0),
                size_y: Length::from_mil(20.0),
                hole: Length(0),
                shape: crate::PadShape::Round,
                rotation_deg: 0.0,
                outline: Vec::new(),
                stack: Vec::new(),
                fab: Default::default(),
            });
        }
        let mut h = crate::edit::History::default();
        let list = [("A1".into(), 50.0), ("b1".into(), 75.0), ("Z9".into(), 1.0)];
        let (e, missing) = set(&b, 0, &list);
        assert_eq!(missing, ["Z9"]);
        h.apply(&mut b, "pin delays", vec![e.unwrap()]);
        crate::connectivity::analyse(&mut b);
        let d = b.net_delays();
        assert!((d[1] - d[0] - 25.0).abs() < 1e-6, "{d:?}");
        let more = b.net_length(1).mil() - b.net_length(0).mil();
        assert!((100.0..220.0).contains(&more), "{more}");
        let o = crate::bus::TuneOpts {
            amp: 60.0,
            clearance: 8.0,
            space: None,
            shape: Default::default(),
        };
        let m = crate::bus::match_lengths(&b, &[0, 1], None, &o);
        h.apply(&mut b, "tune", m.edits);
        crate::connectivity::analyse(&mut b);
        let d = b.net_delays();
        assert!((d[1] - d[0]).abs() < 0.5, "{d:?}");
        assert!(set(&b, 0, &list[..2]).0.is_none());
        // One column stands for every other one.
        b.geometry.pads[1].name = "A3".into();
        let all = every_other(&b, 0, &list[..1]);
        assert_eq!(all, [("A1".to_string(), 50.0), ("A3".to_string(), 50.0)]);
    }
}
