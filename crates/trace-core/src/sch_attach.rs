//! Wiring loose passives to their IC: a resistor, capacitor or inductor
//! joined to an IC pin only by a net label is moved beside that pin and
//! wired to it, where there is room; its own label goes. Its other end
//! (a power port, another label) moves with it. Parts with no free spot
//! near the pin stay as they are. The netlist does not change.

use crate::sch_edit::Xf;
use crate::sch_select::SchSel;
use crate::sch_tidy::island;
use crate::schematic::{Drawing, Pt, SchGeom, SchText, TagKind};

const CHAR: f64 = 0.6;
/// Space kept round a moved part and its wires, mil.
const GAP: f64 = 30.0;

#[derive(Clone, Copy, Debug)]
struct B {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

impl B {
    fn of(pts: &[Pt]) -> B {
        let mut b = B {
            x0: f64::MAX,
            y0: f64::MAX,
            x1: f64::MIN,
            y1: f64::MIN,
        };
        for p in pts {
            b.x0 = b.x0.min(p[0]);
            b.y0 = b.y0.min(p[1]);
            b.x1 = b.x1.max(p[0]);
            b.y1 = b.y1.max(p[1]);
        }
        b
    }
    fn grow(self, g: f64) -> B {
        B {
            x0: self.x0 - g,
            y0: self.y0 - g,
            x1: self.x1 + g,
            y1: self.y1 + g,
        }
    }
    fn shift(self, d: Pt) -> B {
        B {
            x0: self.x0 + d[0],
            y0: self.y0 + d[1],
            x1: self.x1 + d[0],
            y1: self.y1 + d[1],
        }
    }
    fn hits(&self, o: &B) -> bool {
        self.x0 < o.x1 && o.x0 < self.x1 && self.y0 < o.y1 && o.y0 < self.y1
    }
}

fn text_box_b(t: &SchText) -> B {
    let w = t.text.chars().count() as f64 * CHAR * t.size;
    let h = t.size;
    let (col, row) = (f64::from(t.just % 3), f64::from((t.just / 3).min(2)));
    let (x, y) = (t.at[0], t.at[1]);
    match t.rot % 4 {
        0 => B {
            x0: x - col * w / 2.0,
            y0: y - row * h / 2.0,
            x1: x - col * w / 2.0 + w,
            y1: y - row * h / 2.0 + h,
        },
        2 => B {
            x0: x + col * w / 2.0 - w,
            y0: y + row * h / 2.0 - h,
            x1: x + col * w / 2.0,
            y1: y + row * h / 2.0,
        },
        _ => B {
            x0: x - h,
            y0: y - w,
            x1: x + h,
            y1: y + w,
        },
    }
}

/// The boxes a shape covers: a part's rectangle whole, a loose rectangle
/// (a sheet frame) by its edges.
fn shape_boxes(g: &SchGeom, filled: bool, out: &mut Vec<B>) {
    match g {
        SchGeom::Line(v) | SchGeom::Poly(v) => {
            if filled || matches!(g, SchGeom::Line(_)) {
                for s in v.windows(2) {
                    out.push(B::of(s));
                }
            } else {
                out.push(B::of(v));
            }
        }
        SchGeom::Rect { min, max, .. } => {
            if filled {
                out.push(B::of(&[*min, *max]));
            } else {
                let (a, b, c, e) = (*min, [max[0], min[1]], *max, [min[0], max[1]]);
                for s in [[a, b], [b, c], [c, e], [e, a]] {
                    out.push(B::of(&s));
                }
            }
        }
        SchGeom::Arc { c, r, .. } => out.push(B::of(&[
            [c[0] - r[0], c[1] - r[1]],
            [c[0] + r[0], c[1] + r[1]],
        ])),
        #[allow(unreachable_patterns)]
        _ => {}
    }
}

type Joins = std::collections::BTreeSet<(Vec<u32>, Vec<String>)>;

/// Each net with pins: its pins and the names on it.
fn joins(d: &Drawing) -> Joins {
    d.nets
        .iter()
        .filter(|n| !n.pins.is_empty())
        .map(|n| {
            let mut p = n.pins.clone();
            p.sort_unstable();
            let mut names: Vec<String> = n
                .tags
                .iter()
                .filter_map(|&t| d.tags.get(t as usize))
                .filter(|t| t.kind != TagKind::Directive)
                .map(|t| t.text.clone())
                .collect();
            names.sort();
            names.dedup();
            (p, names)
        })
        .collect()
}

/// A text's box: x0, y0, x1, y1 (mil).
pub(crate) fn text_box(t: &SchText) -> [f64; 4] {
    let b = text_box_b(t);
    [b.x0, b.y0, b.x1, b.y1]
}

fn is_passive(des: &str) -> bool {
    let mut c = des.chars();
    matches!(c.next(), Some('C' | 'R' | 'L')) && c.next().is_some_and(|d| d.is_ascii_digit())
}

/// An IC pin's end with one label on its own stub: pin, outward sign,
/// where the label sits, the label's net and its outer edge.
struct Anchor {
    pin: usize,
    out: f64,
    at: Pt,
    net: String,
    edge: f64,
}

fn anchors(d: &Drawing) -> Vec<Anchor> {
    let mut v = Vec::new();
    for (j, p) in d.pins.iter().enumerate() {
        let n = d.pins.iter().filter(|q| q.part == p.part).count();
        if n <= 2 || (p.at[1] - p.base[1]).abs() > 0.5 || (p.at[0] - p.base[0]).abs() < 0.5 {
            continue;
        }
        let (_, tags, foreign) = island(d, p.at, &[j]);
        if foreign || tags.len() != 1 || d.tags[tags[0]].kind != TagKind::Label {
            continue;
        }
        let t = &d.tags[tags[0]];
        let out = (p.at[0] - p.base[0]).signum();
        let at = t.at[0];
        if (at[1] - p.at[1]).abs() > 0.5 {
            continue;
        }
        let edge = t
            .graphic
            .and_then(|g| d.texts.get(g as usize))
            .map_or(at[0], |tx| {
                let b = text_box_b(tx);
                if out > 0.0 {
                    b.x1.max(at[0])
                } else {
                    b.x0.min(at[0])
                }
            });
        v.push(Anchor {
            pin: j,
            out,
            at,
            net: t.text.clone(),
            edge,
        });
    }
    v
}

/// Wires a passive to an IC pin where it can; returns how many moved.
/// `only`: designators to try (all R, C and L when empty).
pub fn attach(d: &mut Drawing, only: &[&str]) -> usize {
    let mut moved = 0;
    let names: Vec<String> = {
        let mut v: Vec<String> = d
            .parts
            .iter()
            .map(|p| p.designator.clone())
            .filter(|n| is_passive(n) && (only.is_empty() || only.contains(&n.as_str())))
            .collect();
        v.sort();
        v.dedup();
        v
    };
    for name in names {
        if attach_one(d, &name) {
            moved += 1;
        }
    }
    moved
}

fn attach_one(d: &mut Drawing, name: &str) -> bool {
    let Some(i) = d.parts.iter().position(|p| p.designator == name) else {
        return false;
    };
    let pins: Vec<usize> = (0..d.pins.len())
        .filter(|&j| d.pins[j].part == i as u32)
        .collect();
    if pins.len() != 2 || (d.pins[pins[0]].at[1] - d.pins[pins[1]].at[1]).abs() > 0.5 {
        return false;
    }
    let all = anchors(d);
    for k in 0..2 {
        let (a, b) = (pins[k], pins[1 - k]);
        let (aw, at, af) = island(d, d.pins[a].at, &[a]);
        if af || at.len() != 1 || d.tags[at[0]].kind != TagKind::Label {
            continue;
        }
        let net = d.tags[at[0]].text.clone();
        let (bw, bt, bf) = island(d, d.pins[b].at, &[b]);
        if bf {
            continue;
        }
        // The nearest IC pin labelled with this net.
        let here = d.pins[a].at;
        let Some(anc) = all.iter().filter(|x| x.net == net).min_by(|x, y| {
            let dx = (x.at[0] - here[0]).hypot(x.at[1] - here[1]);
            let dy = (y.at[0] - here[0]).hypot(y.at[1] - here[1]);
            dx.total_cmp(&dy)
        }) else {
            continue;
        };
        if try_place(d, i, a, b, &aw, &at, &bw, &bt, anc) {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn try_place(
    d: &mut Drawing,
    i: usize,
    a: usize,
    b: usize,
    aw: &[usize],
    at: &[usize],
    bw: &[usize],
    bt: &[usize],
    anc: &Anchor,
) -> bool {
    let mut e = d.clone();
    // Keep b's island, the part and the anchor by position: indices
    // change when a's stub and label go.
    let b_wires: Vec<Vec<Pt>> = bw.iter().map(|&w| e.wires[w].clone()).collect();
    let b_tags: Vec<(Pt, String)> = bt
        .iter()
        .map(|&t| (e.tags[t].at[0], e.tags[t].text.clone()))
        .collect();
    e.delete_sel(&SchSel {
        wires: aw.to_vec(),
        tags: at.to_vec(),
        ..Default::default()
    });
    let find_sel = |e: &Drawing| {
        let wires = (0..e.wires.len())
            .filter(|&w| b_wires.contains(&e.wires[w]))
            .collect();
        let tags = (0..e.tags.len())
            .filter(|&t| {
                b_tags
                    .iter()
                    .any(|(p, s)| e.tags[t].text == *s && e.tags[t].at[0] == *p)
            })
            .collect();
        SchSel {
            parts: vec![i],
            wires,
            tags,
            ..Default::default()
        }
    };
    let sel = find_sel(&e);
    // Pin a goes nearest the IC: mirror the part when it is the outer one.
    let (pa, pb) = (e.pins[a].at, e.pins[b].at);
    if (pa[0] - pb[0]) * anc.out > 0.0 {
        e.xf_sel(&sel, Xf::MirrorX((pa[0] + pb[0]) / 2.0));
    }
    let pa = e.pins[a].at;
    let me = Some(i as u32);

    // What moves.
    let mut group = Vec::new();
    for s in e.shapes.iter() {
        if s.part == me || s.tag.is_some_and(|t| sel.tags.contains(&(t as usize))) {
            shape_boxes(&s.geom, true, &mut group);
        }
    }
    for t in e.texts.iter().filter(|t| t.part == me) {
        group.push(text_box_b(t));
    }
    for &t in &sel.tags {
        if let Some(tx) = e.tags[t].graphic.and_then(|g| e.texts.get(g as usize)) {
            group.push(text_box_b(tx));
        }
    }
    for p in e.pins.iter().filter(|p| p.part == i as u32) {
        group.push(B::of(&[p.at, p.base]));
    }
    for &w in &sel.wires {
        for s in e.wires[w].windows(2) {
            group.push(B::of(s));
        }
    }

    // Everything else near the pin, less the anchor's own net.
    let ic_tip = e.pins[anc.pin].at;
    let (own_w, own_t, _) = island(&e, ic_tip, &[anc.pin]);
    let mut own_text: Vec<usize> = own_t
        .iter()
        .filter_map(|&t| e.tags[t].graphic.map(|g| g as usize))
        .collect();
    own_text.sort_unstable();
    let win = B::of(&[ic_tip]).grow(4000.0);
    let mut obs = Vec::new();
    for (k, s) in e.shapes.iter().enumerate() {
        let _ = k;
        if s.part == me
            || s.wire.is_some()
            || s.tag
                .is_some_and(|t| sel.tags.contains(&(t as usize)) || own_t.contains(&(t as usize)))
        {
            continue;
        }
        shape_boxes(&s.geom, s.part.is_some(), &mut obs);
    }
    for (k, t) in e.texts.iter().enumerate() {
        if t.part == me || own_text.binary_search(&k).is_ok() || t.text.trim().is_empty() {
            continue;
        }
        if sel
            .tags
            .iter()
            .any(|&g| e.tags[g].graphic == Some(k as u32))
        {
            continue;
        }
        obs.push(text_box_b(t));
    }
    for p in e.pins.iter().filter(|p| p.part != i as u32) {
        obs.push(B::of(&[p.at, p.base]));
    }
    for (w, wire) in e.wires.iter().enumerate() {
        if sel.wires.contains(&w) || own_w.contains(&w) {
            continue;
        }
        for s in wire.windows(2) {
            obs.push(B::of(s));
        }
    }
    for t in e.tags.iter() {
        for p in &t.at {
            obs.push(B::of(&[*p]));
        }
    }
    obs.retain(|o| o.hits(&win));
    let free = |b: &B| !obs.iter().any(|o| b.hits(o));

    // Columns out from the label, rows about the pin's.
    let snap = |x: f64| (x / 50.0).round() * 50.0;
    let y = anc.at[1];
    let first = snap(anc.edge + anc.out * 100.0 + anc.out * 25.0);
    let mut trials: Vec<(f64, f64, f64)> = Vec::new();
    for c in 0..20 {
        for r in [
            0.0, -200.0, 200.0, -300.0, 300.0, -400.0, 400.0, -600.0, 600.0, -800.0, 800.0,
        ] {
            let xc = first + anc.out * f64::from(c) * 100.0;
            let cost = f64::abs(r) + f64::from(c) * 60.0;
            trials.push((cost, xc, y + r));
        }
    }
    trials.sort_by(|p, q| p.0.total_cmp(&q.0));
    let size = e.size;
    let mut want: Option<Joins> = None;
    for (_, xc, yr) in trials {
        let (start, route, pin_at) = if (yr - y).abs() < 0.5 {
            (anc.at, vec![anc.at, [xc, y]], [xc, y])
        } else {
            let tip = [xc + anc.out * 100.0, yr];
            (anc.at, vec![anc.at, [xc, y], [xc, yr], tip], tip)
        };
        let _ = start;
        let dlt = [pin_at[0] - pa[0], pin_at[1] - pa[1]];
        let moved: Vec<B> = group.iter().map(|g| g.shift(dlt).grow(GAP)).collect();
        if moved.iter().any(|m| {
            m.x0 < 500.0 || m.y0 < 500.0 || m.x1 > size[0] - 500.0 || m.y1 > size[1] - 500.0
        }) {
            continue;
        }
        if !moved.iter().all(free) {
            continue;
        }
        // The route (but not where it starts, on the anchor's own wire).
        let ok = route.windows(2).all(|s| {
            let mut bx = B::of(s).grow(GAP);
            if s[0] == anc.at {
                if anc.out > 0.0 {
                    bx.x0 = s[0][0].max(bx.x0) + 1.0;
                } else {
                    bx.x1 = s[0][0].min(bx.x1) - 1.0;
                }
            }
            free(&bx)
        });
        if !ok {
            continue;
        }
        let mut f = e.clone();
        f.xf_sel(&sel, Xf::Shift(dlt));
        f.add_wire(route);
        f.connect();
        // Only when every pin keeps its net and the net its names.
        if want.get_or_insert_with(|| joins(d)) == &joins(&f) {
            *d = f;
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::*;

    fn pin(d: &mut Drawing, part: u32, at: Pt, base: Pt, n: &str) {
        d.pins.push(SchPin {
            at,
            base,
            part,
            name: n.into(),
            number: n.into(),
            kind: PinKind::Passive,
        });
    }

    #[test]
    fn a_labelled_resistor_is_wired_to_its_pin() {
        let mut d = Drawing {
            size: [20000.0, 20000.0],
            ..Default::default()
        };
        // U1: three pins on the right at x 2000; pin 1 labelled EN.
        d.parts.push(SchPart {
            designator: "U1".into(),
            symbol: 0,
            min: [1000.0, 1000.0],
            max: [2000.0, 2000.0],
            gate: 0,
        });
        d.shapes.push(SchShape {
            geom: SchGeom::Rect {
                min: [1000.0, 1000.0],
                max: [1900.0, 2000.0],
                r: [0.0, 0.0],
            },
            width: 10.0,
            stroke: None,
            fill: None,
            dashed: false,
            part: Some(0),
            wire: None,
            tag: None,
        });
        for (k, y) in [1800.0, 1500.0, 1200.0].iter().enumerate() {
            pin(&mut d, 0, [2000.0, *y], [1900.0, *y], &format!("{}", k + 1));
        }
        d.add_wire(vec![[2000.0, 1800.0], [2100.0, 1800.0]]);
        d.add_label([2100.0, 1800.0], "EN");
        // R1 far away, EN on its right pin, GND label on its left.
        d.parts.push(SchPart {
            designator: "R1".into(),
            symbol: 1,
            min: [8000.0, 7960.0],
            max: [8300.0, 8040.0],
            gate: 0,
        });
        pin(&mut d, 1, [8000.0, 8000.0], [8050.0, 8000.0], "1");
        pin(&mut d, 1, [8300.0, 8000.0], [8250.0, 8000.0], "2");
        d.add_wire(vec![[8300.0, 8000.0], [8400.0, 8000.0]]);
        d.add_label([8400.0, 8000.0], "EN");
        d.add_wire(vec![[8000.0, 8000.0], [7900.0, 8000.0]]);
        d.add_label([7900.0, 8000.0], "OTHER");
        d.connect();
        let net_of =
            |d: &Drawing, p: usize| d.nets.iter().position(|n| n.pins.contains(&(p as u32)));
        assert_eq!(net_of(&d, 0), net_of(&d, 4));
        assert_eq!(attach(&mut d, &[]), 1);
        // One EN label left, R1 beside U1 on its row, still joined.
        assert_eq!(d.tags.iter().filter(|t| t.text == "EN").count(), 1);
        assert_eq!(d.pins[4].at[1], 1800.0);
        assert!(d.pins[4].at[0] < 3000.0, "{:?}", d.pins[4].at);
        assert!(d.pins[3].at[0] > d.pins[4].at[0]);
        assert_eq!(net_of(&d, 0), net_of(&d, 4));
        assert!(d.tags.iter().any(|t| t.text == "OTHER"));
    }
}
