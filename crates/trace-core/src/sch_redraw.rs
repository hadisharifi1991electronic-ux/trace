//! Redraws a sheet as a vendor reference design draws it: each IC (any
//! part with three or more pins) with its own circuit round it, the
//! resistors, capacitors, inductors, beads and diodes wired straight to
//! its pins. From each pin a wire runs out; the two-pin parts on that net
//! hang down from it to GND (or to a labelled net), and one series part
//! (an inductor, bead or series resistor) carries the wire on to the next
//! net, which grows the same way. A net label (or the net's power port or
//! port) is drawn only where a net goes on somewhere else. Parts not
//! joined to an IC form rail groups: the rail's name, then its parts.
//! Every circuit is then packed on the sheet, left to right in rows.
//!
//! The sheet's nets are checked before and after: pins that were joined
//! stay joined and keep their names, or the sheet is left as it was.

use crate::sch_edit::Xf;
use crate::sch_select::SchSel;
use crate::schematic::{Drawing, NetTag, Pt, SchGeom, SchShape, SchText, TagKind};
use std::collections::{BTreeSet, HashMap, HashSet};

/// A sheet's connectivity: each group of joined pins (wires and same
/// names) and the names it carries.
pub type Sig = BTreeSet<(Vec<u32>, Vec<String>)>;

/// Pin groups joined by wires or by names on the sheet.
fn groups(d: &Drawing) -> (Vec<usize>, usize) {
    let n = d.nets.len();
    let mut up: Vec<usize> = (0..n).collect();
    fn root(up: &mut [usize], mut i: usize) -> usize {
        while up[i] != i {
            up[i] = up[up[i]];
            i = up[i];
        }
        i
    }
    let mut by_name: HashMap<&str, usize> = HashMap::new();
    for (k, net) in d.nets.iter().enumerate() {
        for &t in &net.tags {
            let Some(tag) = d.tags.get(t as usize) else {
                continue;
            };
            if tag.kind == TagKind::Directive {
                continue;
            }
            match by_name.get(tag.text.as_str()) {
                Some(&o) => {
                    let (a, b) = (root(&mut up, o), root(&mut up, k));
                    up[a] = b;
                }
                None => {
                    by_name.insert(tag.text.as_str(), k);
                }
            }
        }
    }
    let mut gid = vec![usize::MAX; d.pins.len()];
    let mut ids: HashMap<usize, usize> = HashMap::new();
    for (k, net) in d.nets.iter().enumerate() {
        let r = root(&mut up, k);
        let next = ids.len();
        let g = *ids.entry(r).or_insert(next);
        for &p in &net.pins {
            gid[p as usize] = g;
        }
    }
    // Pins on no net are groups of their own.
    let mut count = ids.len();
    for g in gid.iter_mut() {
        if *g == usize::MAX {
            *g = count;
            count += 1;
        }
    }
    (gid, count)
}

/// The sheet's connectivity, for checking a redraw.
pub fn signature(d: &Drawing) -> Sig {
    let (gid, n) = groups(d);
    let mut pins: Vec<Vec<u32>> = vec![Vec::new(); n];
    let mut names: Vec<BTreeSet<String>> = vec![BTreeSet::new(); n];
    for (p, &g) in gid.iter().enumerate() {
        pins[g].push(p as u32);
    }
    for net in &d.nets {
        let Some(&p) = net.pins.first() else {
            continue;
        };
        let g = gid[p as usize];
        for &t in &net.tags {
            if let Some(tag) = d.tags.get(t as usize) {
                if tag.kind != TagKind::Directive && !tag.text.starts_with("N$") {
                    names[g].insert(tag.text.clone());
                }
            }
        }
    }
    pins.into_iter()
        .zip(names)
        .filter(|(p, _)| !p.is_empty())
        .map(|(p, n)| (p, n.into_iter().collect()))
        .collect()
}

/// A net label, power port or port as drawn, to place again.
#[derive(Clone)]
struct Tpl {
    tag: NetTag,
    shapes: Vec<SchShape>,
    text: Option<SchText>,
}

struct Group {
    name: Option<String>,
    kind: TagKind,
    pins: Vec<usize>,
}

struct Ctx {
    gid: Vec<usize>,
    groups: Vec<Group>,
    /// Two-pin parts not yet drawn.
    loose: BTreeSet<usize>,
    fixed: HashSet<usize>,
    tpl: HashMap<String, Tpl>,
    ports_used: HashSet<String>,
    /// Names drawn with their power port or port drawing.
    drawn_kind: HashSet<String>,
    /// Names drawn as a plain label.
    labelled: HashSet<String>,
    directives: Vec<(usize, Tpl)>,
    /// Inductors and beads from a switch node to a rail: drawn in line
    /// from that node (group -> part), and the rail's parts after them.
    chain: HashMap<usize, usize>,
    chain_to: HashSet<usize>,
    /// The IC being drawn.
    ic: usize,
    /// Fixed parts drawn already (pulled into another's chain).
    drawn: HashSet<usize>,
    /// Parts hung so far (to tell whether a circuit hangs anything).
    hung: usize,
    /// The IC has many pins (an FPGA, transceiver, connector): its pins
    /// are labelled, and their parts drawn in groups beside it.
    big: bool,
    /// What the circuit being drawn holds.
    sel: SchSel,
}

/// A supply's name: a part like 1P8V, 12P0V, 3V3, VCC, VDD or VIN
/// anywhere in it (FMCA_VCC_12P0V, 1P0V_JESD_IN), and no part naming a
/// signal of the supply (1P8V_SW, 1P8V_FB, 1P8V_EN...).
fn rail_name(name: &str) -> bool {
    let n = name.to_uppercase();
    let parts: Vec<&str> = n.split(['_', '-']).collect();
    let signal = [
        "SW", "FB", "EN", "PG", "NRSS", "SCONF", "SENSE", "SYNC", "K",
    ];
    if parts.iter().any(|p| signal.contains(p)) {
        return false;
    }
    let volts = |p: &str| {
        let b = p.as_bytes();
        b.first().is_some_and(|c| c.is_ascii_digit())
            && (p.contains('P') || p.contains('V'))
            && p.ends_with(|c: char| c == 'V' || c.is_ascii_digit())
            && p.chars()
                .all(|c| c.is_ascii_digit() || c == 'P' || c == 'V')
    };
    parts
        .iter()
        .any(|p| volts(p) || ["VCC", "VDD", "VIN", "VBAT", "VCCO", "VDDA"].contains(p))
}

/// A ground: GND, AGND, DGND, PGND, GND_A... (not an RF ground net such
/// as RX1_RFGND, which is a signal here).
fn is_gnd(name: &str) -> bool {
    let n = name.to_uppercase();
    [
        "GND", "AGND", "DGND", "PGND", "SGND", "GNDA", "GNDD", "VSS", "0V",
    ]
    .contains(&n.as_str())
        || n.starts_with("GND_")
}

fn part_pins(d: &Drawing, part: usize) -> Vec<usize> {
    (0..d.pins.len())
        .filter(|&i| d.pins[i].part as usize == part)
        .collect()
}

fn same(a: Pt, b: Pt) -> bool {
    (a[0] - b[0]).abs() < 0.5 && (a[1] - b[1]).abs() < 0.5
}

impl Ctx {
    fn group_name(&self, g: usize, d: &Drawing) -> String {
        match &self.groups[g].name {
            Some(n) => n.clone(),
            None => {
                let p = self.groups[g].pins[0];
                let pin = &d.pins[p];
                let des = &d.parts[pin.part as usize].designator;
                format!("N${des}_{}", pin.number)
            }
        }
    }

    /// A supply rail: a power port's net, or a name like 1P8V, VCC or VDD.
    /// Chains stop at rails, and rails hang few parts each.
    fn rail(&self, g: usize) -> bool {
        let gr = &self.groups[g];
        gr.kind == TagKind::Power || gr.name.as_deref().is_some_and(rail_name)
    }

    fn gnd(&self, g: usize) -> bool {
        self.groups[g].name.as_deref().is_some_and(is_gnd)
    }

    /// Loose two-pin parts with a pin on group `g` (and the other pin
    /// elsewhere): (part, pin on g, other pin).
    fn loose_on(&self, d: &Drawing, g: usize) -> Vec<(usize, usize, usize)> {
        let mut out = Vec::new();
        for &p in &self.loose {
            let pp = part_pins(d, p);
            if pp.len() != 2 {
                continue;
            }
            let (a, b) = (pp[0], pp[1]);
            let (a, b) = match (self.gid[a] == g, self.gid[b] == g) {
                (true, false) => (a, b),
                (false, true) => (b, a),
                _ => continue,
            };
            // A rail leaves parts that belong to another IC's pin to it.
            if self.rail(g) && self.ic != usize::MAX {
                let o = self.gid[b];
                let other_ic = self.groups[o].pins.iter().any(|&q| {
                    let part = d.pins[q].part as usize;
                    self.fixed.contains(&part) && part != self.ic
                });
                if other_ic && !self.gnd(o) {
                    continue;
                }
            }
            out.push((p, a, b));
        }
        out
    }

    /// Turns and moves part `part` so pin `pin` lands on `at` and its
    /// other pin lies along `dir`; then sets its texts beside it.
    fn place(&mut self, d: &mut Drawing, part: usize, pin: usize, at: Pt, dir: Pt) {
        let other = part_pins(d, part)
            .into_iter()
            .find(|&q| q != pin)
            .unwrap_or(pin);
        let sel = SchSel {
            parts: vec![part],
            ..Default::default()
        };
        for _ in 0..4 {
            let (a, b) = (d.pins[pin].at, d.pins[other].at);
            let v = [b[0] - a[0], b[1] - a[1]];
            if v[0] * dir[0] + v[1] * dir[1] > 0.5 * v[0].hypot(v[1]) {
                break;
            }
            d.xf_sel_mode(&sel, Xf::Turn(a), false);
        }
        let a = d.pins[pin].at;
        d.xf_sel_mode(&sel, Xf::Shift([at[0] - a[0], at[1] - a[1]]), false);
        let (a, b) = (d.pins[pin].at, d.pins[other].at);
        let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        let des = d.parts[part].designator.clone();
        let vertical = (a[0] - b[0]).abs() < 1.0;
        let mut k = 0;
        for t in d.texts.iter_mut().filter(|t| t.part == Some(part as u32)) {
            t.rot = 0;
            let first = t.text.starts_with(&des);
            if vertical {
                let dy = if first {
                    15.0
                } else {
                    -15.0 - 110.0 * k as f64
                };
                t.at = [mid[0] + 70.0, mid[1] + dy];
                t.just = if first { 0 } else { 6 };
            } else {
                let dy = if first {
                    70.0
                } else {
                    -70.0 - 110.0 * k as f64
                };
                t.at = [mid[0], mid[1] + dy];
                t.just = if first { 1 } else { 7 };
            }
            if !first {
                k += 1;
            }
        }
        self.loose.remove(&part);
        self.sel.parts.push(part);
    }

    fn wire(&mut self, d: &mut Drawing, pts: Vec<Pt>) {
        if let Some(w) = d.add_wire(pts) {
            self.sel.wires.push(w);
        }
    }

    /// Puts group `g`'s name at `at` (the end of a wire running `dir`).
    fn put_tag(&mut self, d: &mut Drawing, g: usize, at: Pt, dir: Pt) {
        let name = self.group_name(g, d);
        let kind = self.groups[g].kind;
        let tpl = self.tpl.get(&name).cloned();
        let use_tpl = match (kind, &tpl) {
            (TagKind::Power, Some(_)) => true,
            (TagKind::Port, Some(_)) => self.ports_used.insert(name.clone()),
            _ => false,
        };
        let t = if let (true, Some(tp)) = (use_tpl, tpl) {
            let t = d.tags.len();
            let off = Xf::Shift([at[0] - tp.tag.at[0][0], at[1] - tp.tag.at[0][1]]);
            let mut xfs = vec![off];
            // A port's body points away from the wire it ends.
            if tp.tag.at.len() == 2 {
                let o = off.apply(tp.tag.at[1]);
                let v = [o[0] - at[0], o[1] - at[1]];
                if v[0] * dir[0] + v[1] * dir[1] < 0.0 {
                    xfs.push(if dir[0] != 0.0 {
                        Xf::MirrorX(at[0])
                    } else {
                        Xf::MirrorY(at[1])
                    });
                }
            } else if kind == TagKind::Power && dir[1] < 0.0 && !self.gnd(g) {
                // A rail's arrow or bar under a part points down, away
                // from it, its name below.
                let ys: Vec<f64> = tp
                    .shapes
                    .iter()
                    .flat_map(|s| match &s.geom {
                        SchGeom::Line(v) | SchGeom::Poly(v) => v.iter().map(|p| p[1]).collect(),
                        SchGeom::Rect { min, max, .. } => vec![min[1], max[1]],
                        SchGeom::Arc { c, .. } => vec![c[1]],
                    })
                    .collect();
                let mid = ys.iter().sum::<f64>() / ys.len().max(1) as f64;
                let up = !ys.is_empty() && mid > tp.tag.at[0][1] + 1.0;
                if up {
                    xfs.push(Xf::MirrorY(at[1]));
                }
            }
            let mut tag = tp.tag.clone();
            for x in &xfs {
                for p in tag.at.iter_mut() {
                    *p = x.apply(*p);
                }
            }
            tag.graphic = None;
            if let Some(mut tx) = tp.text.clone() {
                for x in &xfs {
                    x.text(&mut tx);
                }
                tag.graphic = Some(d.texts.len() as u32);
                d.texts.push(tx);
            }
            for s in &tp.shapes {
                let mut s = s.clone();
                for x in &xfs {
                    x.geom(&mut s.geom);
                }
                s.tag = Some(t as u32);
                d.shapes.push(s);
            }
            d.tags.push(tag);
            d.connect();
            self.drawn_kind.insert(name.clone());
            t
        } else {
            self.labelled.insert(name.clone());
            let t = d.add_label(at, &name);
            if dir[0] < 0.0 {
                if let Some(g) = d.tags[t].graphic {
                    d.texts[g as usize].just = 2;
                }
            }
            t
        };
        self.sel.tags.push(t);
    }

    /// Draws group `g` from `start` (a pin end or a part's far pin)
    /// outward along `dir`; `count` pins of g are already on it.
    /// Returns how far the circuit reaches along `dir` (its x or y).
    #[allow(clippy::too_many_arguments)]
    fn grow(
        &mut self,
        d: &mut Drawing,
        g: usize,
        start: Pt,
        dir: Pt,
        count: usize,
        named: bool,
        depth: u32,
    ) -> f64 {
        let mut count = count;
        let horiz = dir[0] != 0.0;
        let along = |p: Pt| if horiz { p[0] } else { p[1] };
        if self.gnd(g) {
            let end = [start[0] + dir[0] * 100.0, start[1] + dir[1] * 100.0];
            self.wire(d, vec![start, end]);
            self.put_tag(d, g, end, [0.0, -1.0]);
            return along(end);
        }
        let mut parts = self.loose_on(d, g);
        // Pins on a part's top or bottom edge sit 100 mil apart: parts
        // hung there would run into the next pin's wire.
        if !horiz || (self.big && depth == 0) {
            parts.clear();
        }
        // A rail fed by an inductor is drawn after that inductor.
        if depth == 0 && self.chain_to.contains(&g) {
            parts.clear();
        }
        if depth > 0 {
            self.chain_to.remove(&g);
        }
        let chained = self
            .chain
            .get(&g)
            .copied()
            .filter(|p| self.loose.contains(p));
        // One series part carries the wire on; the others hang from it.
        let mut series = None;
        if let Some(cp) = chained.filter(|_| horiz) {
            if let Some(i) = parts.iter().position(|x| x.0 == cp) {
                series = Some(parts.remove(i));
            }
        }
        if series.is_none() && depth < 4 && horiz {
            let score = |c: &Self, d: &Drawing, (_, _, b): &(usize, usize, usize)| -> i64 {
                let o = c.gid[*b];
                if c.gnd(o) || c.rail(o) {
                    return -1;
                }
                let more = c.loose_on(d, o).len() as i64;
                let fixed = c.groups[o]
                    .pins
                    .iter()
                    .any(|&q| c.fixed.contains(&(d.pins[q].part as usize)));
                more * 2 + (!fixed) as i64
            };
            if let Some((i, s)) = parts
                .iter()
                .enumerate()
                .map(|(i, x)| (i, score(self, d, x)))
                .max_by_key(|x| x.1)
            {
                if s > 0 && (parts.len() > 1 || s > 1 || depth > 0) {
                    series = Some(parts.remove(i));
                }
            }
        }
        // A rail hangs a few parts here; the rest go to its rail group.
        if self.rail(g) && parts.len() > 6 {
            parts.truncate(6);
        }
        let mut cur = [start[0] + dir[0] * 200.0, start[1] + dir[1] * 200.0];
        let mut pts = vec![start];
        let mut reach = along(cur);
        // Hanging parts: down from a wire across, sideways from one down.
        let hang = if horiz { [0.0, -1.0] } else { [1.0, 0.0] };
        let width = |d: &Drawing, p: usize| -> f64 {
            let w = d
                .texts
                .iter()
                .filter(|t| t.part == Some(p as u32))
                .map(|t| t.text.chars().count() as f64 * 0.6 * t.size)
                .fold(0.0, f64::max);
            (((w + 230.0) / 50.0).ceil() * 50.0).max(350.0)
        };
        // Texts sit right of a hanging part: going left, each part first
        // leaves room for its own texts.
        let back = horiz && dir[0] < 0.0;
        if back {
            cur = start;
        }
        for (p, a, b) in parts {
            if back {
                cur = [cur[0] - width(d, p), cur[1]];
            }
            self.place(d, p, a, cur, hang);
            self.hung += 1;
            d.add_junction(cur);
            pts.push(cur);
            count += 1;
            let o = self.gid[b];
            let far = d.pins[b].at;
            let o_has_more = self.groups[o].pins.len() > 1 || self.groups[o].name.is_some();
            if o_has_more {
                let end = [far[0] + hang[0] * 100.0, far[1] + hang[1] * 100.0];
                self.wire(d, vec![far, end]);
                self.put_tag(d, o, end, hang);
            }
            reach = along(cur);
            if !back {
                let step = width(d, p);
                cur = [cur[0] + dir[0] * step, cur[1] + dir[1] * step];
            }
        }
        let last = *pts.last().unwrap_or(&start);
        if let Some((p, a, b)) = series {
            let at = if pts.len() > 1 && !back {
                cur
            } else if pts.len() > 1 {
                [cur[0] - 300.0, cur[1]]
            } else {
                [start[0] + dir[0] * 400.0, start[1] + dir[1] * 400.0]
            };
            self.place(d, p, a, at, dir);
            pts.push(at);
            self.wire(d, pts);
            count += 1;
            let far = d.pins[b].at;
            let o = self.gid[b];
            let n = self.groups[g].pins.len();
            reach = self.grow(d, o, far, dir, 1, false, depth + 1);
            // g still needs naming where it goes elsewhere.
            if !named && (n > count || self.groups[g].name.is_some()) {
                self.name_on_wire(d, g, start, at);
            }
            return reach;
        }
        if pts.len() == 1 {
            // Nothing hangs here: a stub, and the name if it goes on.
            let n = self.groups[g].pins.len();
            if depth > 0 && n == count + 1 {
                if let Some(r) = self.absorb(d, g, start, dir) {
                    if !named && self.groups[g].name.is_some() {
                        let to = [start[0] + dir[0] * 600.0, start[1]];
                        self.name_on_wire(d, g, start, to);
                    }
                    return r;
                }
            }
            if !named && (n > count || self.groups[g].name.is_some()) {
                let end = [start[0] + dir[0] * 200.0, start[1] + dir[1] * 200.0];
                self.wire(d, vec![start, end]);
                self.put_tag(d, g, end, dir);
                let w = self.groups[g].name.clone().unwrap_or_default().len().max(6) as f64 * 60.0;
                return along(end) + if horiz { dir[0] } else { dir[1] } * (w + 100.0);
            }
            return along(start);
        }
        // The wire runs on past the last hanging part to the name, or to
        // the part it leads to.
        let n = self.groups[g].pins.len();
        if n == count + 1 && horiz {
            let from = [last[0] + dir[0] * 150.0, last[1]];
            let mut run = pts.clone();
            run.push(from);
            if let Some(r) = self.absorb(d, g, from, dir) {
                self.wire(d, run);
                if !named && self.groups[g].name.is_some() {
                    self.name_on_wire(d, g, start, from);
                }
                return r;
            }
        }
        if !named && (n > count || self.groups[g].name.is_some()) {
            let end = [last[0] + dir[0] * 200.0, last[1] + dir[1] * 200.0];
            pts.push(end);
            self.wire(d, pts);
            self.put_tag(d, g, end, dir);
            let w = self.groups[g].name.clone().unwrap_or_default().len().max(6) as f64 * 60.0;
            return along(end) + if horiz { dir[0] } else { dir[1] } * (w + 100.0);
        }
        self.wire(d, pts);
        reach + if horiz { dir[0] } else { dir[1] } * 250.0
    }

    /// Draws the circuits on `ic`'s pins (but `skip`, the pin a chain
    /// reached it by; pins on side `back` are only named).
    fn draw_pins(&mut self, d: &mut Drawing, ic: usize, skip: Option<usize>, back: Option<f64>) {
        let (pmin, pmax) = (d.parts[ic].min, d.parts[ic].max);
        let mut pins = part_pins(d, ic);
        if let Some(q) = skip {
            let at = d.pins[q].at;
            pins.retain(|&p| !same(d.pins[p].at, at));
        }
        // Sides: (pin, outward direction).
        let side = |d: &Drawing, p: usize| {
            let (a, b) = (d.pins[p].at, d.pins[p].base);
            let v = [a[0] - b[0], a[1] - b[1]];
            if v[0].abs() >= v[1].abs() {
                [v[0].signum(), 0.0]
            } else {
                [0.0, v[1].signum()]
            }
        };
        for s in [-1.0, 1.0] {
            let mut row: Vec<usize> = pins
                .iter()
                .copied()
                .filter(|&p| side(d, p) == [s, 0.0])
                .collect();
            // Lowest pin first: its circuit lies nearest the part. Pins
            // stacked on one spot are drawn once.
            row.sort_by(|a, b| d.pins[*a].at[1].total_cmp(&d.pins[*b].at[1]));
            row.dedup_by(|a, b| same(d.pins[*a].at, d.pins[*b].at));
            let edge = if s < 0.0 { pmin[0] } else { pmax[0] };
            // The side an absorbed part was reached from: labels only.
            let save_big = self.big;
            if back == Some(s) {
                self.big = true;
            }
            // How far each drawn pin's circuit reaches. A pin's circuit
            // starts past those of the pins just below it, whose parts
            // hang down; pins further down are out of its way.
            let mut done: Vec<(f64, f64)> = Vec::new();
            for p in row {
                let g = self.gid[p];
                let at = d.pins[p].at;
                let has = !self.loose_on(d, g).is_empty() && !self.gnd(g) && !self.big;
                let hung = self.hung;
                let near = done
                    .iter()
                    .filter(|(y, _)| at[1] - y < 800.0)
                    .map(|(_, r)| r * s)
                    .fold(f64::MIN, f64::max);
                let lane = if near == f64::MIN {
                    edge + s * 300.0
                } else {
                    (near * s + s * 250.0) * 1.0
                };
                let lane = if s < 0.0 {
                    lane.min(edge - 300.0)
                } else {
                    lane.max(edge + 300.0)
                };
                let reach = if has {
                    let mid = [lane, at[1]];
                    if (mid[0] - at[0]).abs() > 1.0 {
                        self.wire(d, vec![at, mid]);
                    }
                    self.grow(d, g, mid, [s, 0.0], 1, false, 0)
                } else {
                    self.grow(d, g, at, [s, 0.0], 1, false, 0)
                };
                // Parts hung from the pins above come down over this
                // pin's circuit, its labels and ports too.
                let _ = hung;
                done.push((at[1], reach));
            }
            self.big = save_big;
        }
        for s in [-1.0, 1.0] {
            let mut col: Vec<usize> = pins
                .iter()
                .copied()
                .filter(|&p| side(d, p) == [0.0, s])
                .collect();
            col.sort_by(|a, b| d.pins[*a].at[0].total_cmp(&d.pins[*b].at[0]));
            col.dedup_by(|a, b| same(d.pins[*a].at, d.pins[*b].at));
            for p in col {
                let g = self.gid[p];
                let at = d.pins[p].at;
                self.grow(d, g, at, [0.0, s], 1, false, 0);
            }
        }
    }

    /// At the end of a chain on group `g` (at `from`, running `dir`):
    /// when the only pin left on g belongs to a small part not drawn yet
    /// (a balun, filter, connector), that part joins the chain and its
    /// own circuits grow from it. Returns how far it all reaches.
    fn absorb(&mut self, d: &mut Drawing, g: usize, from: Pt, dir: Pt) -> Option<f64> {
        if dir[1] != 0.0 || self.ic == usize::MAX || self.rail(g) || self.gnd(g) {
            return None;
        }
        let left: Vec<usize> = self.groups[g]
            .pins
            .iter()
            .copied()
            .filter(|&q| {
                let f = d.pins[q].part as usize;
                !self.sel.parts.contains(&f) && !self.loose.contains(&f)
            })
            .collect();
        let [q] = left.as_slice() else {
            return None;
        };
        let q = *q;
        let f = d.pins[q].part as usize;
        if !self.fixed.contains(&f) || self.drawn.contains(&f) || part_pins(d, f).len() > 12 {
            return None;
        }
        let v = [
            d.pins[q].at[0] - d.pins[q].base[0],
            d.pins[q].at[1] - d.pins[q].base[1],
        ];
        if v[0].abs() < v[1].abs() {
            return None;
        }
        // Its other nets must be new to this circuit (not a second
        // footprint option on the same nets), so nothing loops back.
        for p in part_pins(d, f) {
            let h = self.gid[p];
            if p == q || self.gnd(h) {
                continue;
            }
            if self.groups[h].pins.iter().any(|&o| {
                let part = d.pins[o].part as usize;
                part != f && self.sel.parts.contains(&part)
            }) {
                return None;
            }
        }
        let sel = SchSel {
            parts: vec![f],
            no_erc: no_erc_of(d, f),
            ..Default::default()
        };
        if v[0] * dir[0] > 0.0 {
            d.xf_sel_mode(&sel, Xf::MirrorX(d.pins[q].at[0]), false);
        }
        let to = [from[0] + dir[0] * 600.0, from[1]];
        let a = d.pins[q].at;
        d.xf_sel_mode(&sel, Xf::Shift([to[0] - a[0], to[1] - a[1]]), false);
        self.wire(d, vec![from, to]);
        self.drawn.insert(f);
        self.sel.parts.push(f);
        self.sel.no_erc.extend(sel.no_erc);
        let (save_ic, save_big) = (self.ic, self.big);
        self.ic = f;
        self.big = false;
        self.draw_pins(d, f, Some(q), Some(-dir[0]));
        self.ic = save_ic;
        self.big = save_big;
        let b = sel_box(d, &self.sel);
        Some(if dir[0] > 0.0 { b[2] } else { b[0] })
    }

    /// A short branch up from the wire start..at carrying g's name.
    fn name_on_wire(&mut self, d: &mut Drawing, g: usize, start: Pt, at: Pt) {
        let sgn = (at[0] - start[0]).signum();
        let x = start[0] + sgn * ((at[0] - start[0]).abs() / 2.0).min(150.0);
        let x = (x / 10.0).round() * 10.0;
        let p = [x, start[1]];
        // The label sits on the wire itself.
        let name = self.group_name(g, d);
        self.labelled.insert(name.clone());
        let t = d.add_label(p, &name);
        if let Some(gr) = d.tags[t].graphic {
            d.texts[gr as usize].just = 1;
            d.texts[gr as usize].at = [x, start[1] + 20.0];
        }
        self.sel.tags.push(t);
    }
}

/// Box of everything in `sel`: x0, y0, x1, y1.
fn sel_box(d: &Drawing, sel: &SchSel) -> [f64; 4] {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut add = |p: Pt| {
        b[0] = b[0].min(p[0]);
        b[1] = b[1].min(p[1]);
        b[2] = b[2].max(p[0]);
        b[3] = b[3].max(p[1]);
    };
    for &p in &sel.parts {
        add(d.parts[p].min);
        add(d.parts[p].max);
        for t in d.texts.iter().filter(|t| t.part == Some(p as u32)) {
            let r = crate::sch_attach::text_box(t);
            add([r[0], r[1]]);
            add([r[2], r[3]]);
        }
    }
    for &w in &sel.wires {
        for &p in &d.wires[w] {
            add(p);
        }
    }
    for &t in &sel.tags {
        for &p in &d.tags[t].at {
            add(p);
        }
        if let Some(g) = d.tags[t].graphic {
            let r = crate::sch_attach::text_box(&d.texts[g as usize]);
            add([r[0], r[1]]);
            add([r[2], r[3]]);
        }
        for s in d.shapes.iter().filter(|s| s.tag == Some(t as u32)) {
            if let SchGeom::Line(v) | SchGeom::Poly(v) = &s.geom {
                for &p in v {
                    add(p);
                }
            }
        }
    }
    b
}

/// The No-ERC markers on a part's pins.
fn no_erc_of(d: &Drawing, part: usize) -> Vec<usize> {
    let pins: Vec<Pt> = part_pins(d, part).iter().map(|&p| d.pins[p].at).collect();
    (0..d.no_erc.len())
        .filter(|&i| pins.iter().any(|&p| same(p, d.no_erc[i])))
        .collect()
}

fn tpl_of(d: &Drawing, t: usize) -> Tpl {
    Tpl {
        tag: d.tags[t].clone(),
        shapes: d
            .shapes
            .iter()
            .filter(|s| s.tag == Some(t as u32))
            .cloned()
            .collect(),
        text: d.tags[t].graphic.map(|g| d.texts[g as usize].clone()),
    }
}

/// Redraws the sheet (see the module notes). Returns the number of
/// circuits drawn, or why the sheet was left alone.
pub fn redraw(d: &mut Drawing) -> Result<usize, String> {
    if !d.links.is_empty() || !d.harnesses.is_empty() || !d.buses.is_empty() {
        return Err("sheet symbols, buses or harnesses: left alone".into());
    }
    if d.parts.is_empty() {
        return Ok(0);
    }
    d.connect();
    let before = signature(d);
    let keep = d.clone();
    match redraw_in(d) {
        Ok(n) => {
            d.connect();
            let after = signature(d);
            if after != before {
                let lost: Vec<_> = before.difference(&after).collect();
                let show = |(pins, names): &(Vec<u32>, Vec<String>)| {
                    let p: Vec<String> = pins
                        .iter()
                        .take(4)
                        .map(|&q| {
                            let pin = &d.pins[q as usize];
                            format!("{}.{}", d.parts[pin.part as usize].designator, pin.number)
                        })
                        .collect();
                    format!("{} [{}]", p.join(" "), names.join(","))
                };
                let mut first = lost.first().map(|x| show(x)).unwrap_or_default();
                if let Some((pins, _)) = lost.first() {
                    if let Some(a) = after.iter().find(|(p, _)| p.contains(&pins[0])) {
                        first = format!("{first} -> {}", show(a));
                    }
                }
                let n = lost.len();
                if std::env::var_os("TRACE_REDRAW_KEEP").is_none() {
                    *d = keep;
                }
                return Err(format!("{n} nets would change (e.g. {first}): left alone"));
            }
            Ok(n)
        }
        Err(e) => {
            *d = keep;
            Err(e)
        }
    }
}

fn redraw_in(d: &mut Drawing) -> Result<usize, String> {
    let (gid, n) = groups(d);
    let mut gs: Vec<Group> = (0..n)
        .map(|_| Group {
            name: None,
            kind: TagKind::Label,
            pins: Vec::new(),
        })
        .collect();
    for (p, &g) in gid.iter().enumerate() {
        gs[g].pins.push(p);
    }
    let rank = |k: TagKind| match k {
        TagKind::Power => 3,
        TagKind::Port => 2,
        TagKind::Label => 1,
        _ => 0,
    };
    let mut tpl: HashMap<String, Tpl> = HashMap::new();
    let mut directives = Vec::new();
    for net in &d.nets {
        let Some(&p) = net.pins.first() else {
            continue;
        };
        let g = gid[p as usize];
        for &t in &net.tags {
            let tag = &d.tags[t as usize];
            if tag.kind == TagKind::Directive {
                directives.push((g, tpl_of(d, t as usize)));
                continue;
            }
            if rank(tag.kind) > rank(gs[g].kind) || gs[g].name.is_none() {
                gs[g].name = Some(tag.text.clone());
                gs[g].kind = tag.kind;
            }
            let e = tpl
                .entry(tag.text.clone())
                .or_insert_with(|| tpl_of(d, t as usize));
            if rank(tag.kind) > rank(e.tag.kind) {
                *e = tpl_of(d, t as usize);
            }
        }
    }
    // A name's kind and drawing from every tag on the sheet, whether or
    // not its wire reaches a pin.
    for (t, tag) in d.tags.iter().enumerate() {
        if tag.kind == TagKind::Directive {
            continue;
        }
        let e = tpl.entry(tag.text.clone()).or_insert_with(|| tpl_of(d, t));
        if rank(tag.kind) > rank(e.tag.kind) {
            *e = tpl_of(d, t);
        }
    }
    for g in gs.iter_mut() {
        if let Some(tp) = g.name.as_ref().and_then(|n| tpl.get(n)) {
            g.kind = tp.tag.kind;
        }
    }
    if d.tags.iter().any(|t| t.kind == TagKind::SheetEntry) {
        return Err("sheet entries: left alone".into());
    }
    let mut movable = HashSet::new();
    let mut fixed = HashSet::new();
    for i in 0..d.parts.len() {
        // Connectors, transformers, ICs and crystals stay put even with
        // two pins: circuits start from them.
        let des = d.parts[i].designator.to_uppercase();
        let anchor = ["J", "P", "T", "U", "Y", "X", "SW"].iter().any(|k| {
            des.starts_with(k) && des[k.len()..].starts_with(|ch: char| ch.is_ascii_digit())
        });
        if part_pins(d, i).len() == 2 && !anchor {
            movable.insert(i);
        } else {
            fixed.insert(i);
        }
    }
    // Clear the wiring and every name on the sheet.
    d.wires.clear();
    d.junctions.clear();
    let tag_texts: HashSet<u32> = d.tags.iter().filter_map(|t| t.graphic).collect();
    d.shapes.retain(|s| {
        s.wire.is_none()
            && s.tag.is_none()
            && !(s.part.is_none()
                && s.stroke.is_none()
                && matches!(s.geom, SchGeom::Arc { r, .. } if r[0] <= 25.0))
    });
    let mut k = 0u32;
    d.texts.retain(|_| {
        let keep = !tag_texts.contains(&k);
        k += 1;
        keep
    });
    d.tags.clear();
    // Park every part far off, apart, so nothing touches by chance.
    let mut x = -400_000.0;
    let order: Vec<usize> = (0..d.parts.len()).collect();
    for &i in &order {
        let sel = SchSel {
            parts: vec![i],
            no_erc: no_erc_of(d, i),
            ..Default::default()
        };
        let (mn, mx) = (d.parts[i].min, d.parts[i].max);
        d.xf_sel_mode(&sel, Xf::Shift([x - mn[0], -400_000.0 - mn[1]]), false);
        x += (mx[0] - mn[0]).max(200.0) + 2000.0;
    }
    d.connect();
    let mut c = Ctx {
        gid,
        groups: gs,
        loose: movable.iter().copied().collect(),
        fixed: fixed.clone(),
        tpl,
        ports_used: HashSet::new(),
        drawn_kind: HashSet::new(),
        labelled: HashSet::new(),
        directives,
        chain: HashMap::new(),
        chain_to: HashSet::new(),
        ic: usize::MAX,
        drawn: HashSet::new(),
        hung: 0,
        big: false,
        sel: SchSel::default(),
    };
    // ICs in reading order of where they were.
    let mut ics: Vec<usize> = fixed.into_iter().collect();
    ics.sort_unstable();
    // Switch nodes: an IC pin's net (not a rail) with an inductor or
    // bead to a rail.
    for &ic in &ics {
        for p in part_pins(d, ic) {
            let g = c.gid[p];
            if c.rail(g) || c.gnd(g) || c.chain.contains_key(&g) {
                continue;
            }
            for (part, _, b) in c.loose_on(d, g) {
                let des = d.parts[part].designator.to_uppercase();
                let coil = des.starts_with('L') || des.starts_with('E') || des.starts_with("FB");
                let o = c.gid[b];
                if coil && c.rail(o) && !c.gnd(o) {
                    c.chain.insert(g, part);
                    c.chain_to.insert(o);
                    break;
                }
            }
        }
    }
    let scratch = [400_000.0, 400_000.0];
    let mut boxes: Vec<(SchSel, [f64; 4])> = Vec::new();
    // RF chains: a connector whose signal runs through series parts into
    // a balun, each on a row of its own.
    let mut chains = 0;
    for &j in &ics {
        let des = d.parts[j].designator.to_uppercase();
        if !(des.starts_with('J') || des.starts_with('P')) || c.drawn.contains(&j) {
            continue;
        }
        let sig = part_pins(d, j).into_iter().find(|&q| {
            let g = c.gid[q];
            !c.gnd(g) && balun_ahead(&c, d, g, 6, &mut HashSet::new()).is_some()
        });
        let Some(sig) = sig else { continue };
        c.sel = SchSel::default();
        c.ic = j;
        c.chain(d, j, sig);
        c.drawn.insert(j);
        // Out of the way of the next one until the sheet is packed.
        let sel = std::mem::take(&mut c.sel);
        boxes.push(stash(d, sel, boxes.len()));
        chains += 1;
    }
    c.ic = usize::MAX;
    // Connectors first: signal chains start from them.
    ics.sort_by_key(|&i| {
        let des = d.parts[i].designator.to_uppercase();
        (!(des.starts_with('J') || des.starts_with('P')), i)
    });
    for &ic in &ics {
        if c.drawn.contains(&ic) {
            continue;
        }
        c.drawn.insert(ic);
        c.ic = ic;
        c.big = part_pins(d, ic).len() >= 24;
        c.sel = SchSel {
            parts: vec![ic],
            no_erc: no_erc_of(d, ic),
            ..Default::default()
        };
        let mn = d.parts[ic].min;
        let sel = c.sel.clone();
        d.xf_sel_mode(
            &sel,
            Xf::Shift([scratch[0] - mn[0], scratch[1] - mn[1]]),
            false,
        );
        c.draw_pins(d, ic, None, None);
        place_directives(&mut c, d);
        let sel = std::mem::take(&mut c.sel);
        boxes.push(stash(d, sel, boxes.len()));
    }
    c.ic = usize::MAX;
    c.big = false;
    c.chain_to.clear();
    // Rail groups: parts joined to no IC.
    while let Some(&p) = c.loose.iter().next() {
        let pp = part_pins(d, p);
        let (a, b) = (pp[0], pp[1]);
        let (ga, gb) = (c.gid[a], c.gid[b]);
        let root = if c.gnd(ga)
            || (c.groups[ga].name.is_none() && c.groups[gb].name.is_some() && !c.gnd(gb))
        {
            gb
        } else {
            ga
        };
        c.sel = SchSel::default();
        let start = scratch;
        c.put_tag(d, root, start, [-1.0, 0.0]);
        c.grow(d, root, start, [1.0, 0.0], 0, true, 0);
        if c.loose.contains(&p) && ga != gb {
            // Not drawn from either net (both grounds): on its own, a
            // name at each end.
            let at = [scratch[0], scratch[1] - 600.0];
            c.place(d, p, a, at, [1.0, 0.0]);
            let (pa, pb) = (d.pins[a].at, d.pins[b].at);
            let (ea, eb) = ([pa[0] - 100.0, pa[1]], [pb[0] + 100.0, pb[1]]);
            c.wire(d, vec![pa, ea]);
            c.wire(d, vec![pb, eb]);
            c.put_tag(d, ga, ea, [-1.0, 0.0]);
            c.put_tag(d, gb, eb, [1.0, 0.0]);
        }
        if c.loose.contains(&p) {
            // Both pins on one net: leave it parked.
            c.loose.remove(&p);
            continue;
        }
        place_directives(&mut c, d);
        let sel = std::mem::take(&mut c.sel);
        boxes.push(stash(d, sel, boxes.len()));
    }
    // A name drawn only as labels whose sheet had it as a port or power
    // port: a label wired to that port, so the sheet still has it.
    let mut bridge: Vec<String> = c
        .labelled
        .iter()
        .filter(|n| !c.drawn_kind.contains(*n))
        .filter(|n| c.tpl.get(*n).is_some_and(|t| t.tag.kind != TagKind::Label))
        .cloned()
        .collect();
    bridge.sort();
    if !bridge.is_empty() {
        c.sel = SchSel::default();
        for (k, name) in bridge.iter().enumerate() {
            let g = c
                .groups
                .iter()
                .position(|gr| gr.name.as_deref() == Some(name.as_str()));
            let Some(g) = g else { continue };
            let y = scratch[1] - 250.0 * k as f64;
            let (a, b) = ([scratch[0], y], [scratch[0] + 1200.0, y]);
            c.wire(d, vec![a, b]);
            let t = d.add_label([scratch[0] + 100.0, y], name);
            c.sel.tags.push(t);
            c.ports_used.remove(name);
            c.put_tag(d, g, b, [1.0, 0.0]);
        }
        let bx = sel_box(d, &c.sel);
        boxes.push((std::mem::take(&mut c.sel), bx));
    }
    // Pack the circuits in rows inside the frame, under the title.
    let [fmin, fmax] = crate::sch_style::frame(d);
    let gap = 450.0;
    let (left, right, top) = (fmin[0] + 300.0, fmax[0] - 300.0, fmax[1] - 700.0);
    let (mut x, mut y, mut row_h) = (left, top, 0.0f64);
    let n = boxes.len();
    let mut left = left;
    if chains > 0 {
        // The chains down the left, spread over the sheet's height; the
        // rest in the room to their right.
        let rows: Vec<(SchSel, [f64; 4])> = boxes.drain(..chains).collect();
        let used: f64 = rows.iter().map(|(_, b)| b[3] - b[1]).sum();
        let bottom = fmin[1] + 1500.0;
        let spare = ((top - bottom) - used).max(0.0) / rows.len() as f64;
        let gap_r = spare.clamp(gap, 4000.0);
        let mut yy = top - (spare - gap_r).max(0.0) / 2.0;
        let mut wide = left;
        for (sel, b) in rows {
            d.xf_sel_mode(&sel, Xf::Shift([left - b[0], yy - b[3]]), false);
            yy -= b[3] - b[1] + gap_r;
            wide = wide.max(left + b[2] - b[0]);
        }
        // The rest in rows in the room to their right, wrapping at the
        // frame.
        left = wide + 1000.0;
        x = left;
        y = top;
    }
    // Rows first, then spread over the sheet as ADI spreads its pages:
    // the spare height between the rows, the spare width between the
    // circuits of each row, each gap at most a few inches.
    let mut rows: Vec<Vec<(SchSel, [f64; 4])>> = Vec::new();
    let mut used_w = 0.0;
    for (sel, b) in boxes {
        let w = b[2] - b[0];
        if rows.is_empty() || (used_w + w > right - left && used_w > 0.0) {
            rows.push(Vec::new());
            used_w = 0.0;
        }
        used_w += w + gap;
        rows.last_mut().unwrap().push((sel, b));
    }
    let heights: Vec<f64> = rows
        .iter()
        .map(|r| r.iter().map(|(_, b)| b[3] - b[1]).fold(0.0, f64::max))
        .collect();
    let bottom = fmin[1] + 1800.0;
    let room = y - bottom;
    let used_h: f64 = heights.iter().sum::<f64>() + gap * rows.len().saturating_sub(1) as f64;
    let gap_y = if rows.len() > 1 && room > used_h {
        gap + ((room - used_h) / (rows.len() - 1) as f64).min(2500.0)
    } else {
        gap
    };
    for (row, h) in rows.into_iter().zip(heights) {
        let widths: f64 = row.iter().map(|(_, b)| b[2] - b[0]).sum();
        let spare = (right - x) - widths - gap * row.len().saturating_sub(1) as f64;
        let gap_x = if row.len() > 1 && spare > 0.0 {
            gap + (spare / (row.len() - 1) as f64).min(3000.0)
        } else {
            gap
        };
        for (sel, b) in row {
            d.xf_sel_mode(&sel, Xf::Shift([x - b[0], y - b[3]]), false);
            x += b[2] - b[0] + gap_x;
        }
        x = left;
        y -= h + gap_y;
        row_h = 0.0;
    }
    y += gap_y - gap;
    // Parts never drawn (both pins on one net) go below the rest.
    let rest: Vec<usize> = (0..d.parts.len())
        .filter(|&i| d.parts[i].min[1] < -100_000.0)
        .collect();
    let mut x = left;
    for i in rest {
        let sel = SchSel {
            parts: vec![i],
            no_erc: no_erc_of(d, i),
            ..Default::default()
        };
        let (mn, mx) = (d.parts[i].min, d.parts[i].max);
        d.xf_sel_mode(&sel, Xf::Shift([x - mn[0], y - row_h - gap - mx[1]]), false);
        x += mx[0] - mn[0] + 400.0;
    }
    ease_labels(d);
    d.connect();
    Ok(n)
}

/// A text's box (min x, min y, max x, max y), unrotated texts only.
fn text_box(t: &SchText) -> Option<[f64; 4]> {
    if !t.rot.is_multiple_of(2) || t.text.is_empty() {
        return None;
    }
    let w = t.text.chars().count() as f64 * 0.6 * t.size;
    let h = t.size;
    let x0 = t.at[0] - w * (t.just % 3) as f64 / 2.0;
    let y0 = t.at[1] - h * (t.just / 3) as f64 / 2.0;
    Some([x0, y0, x0 + w, y0 + h])
}

fn hits(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Net labels whose names run into another text, a port or a part slide
/// along their own wire to the nearest free place, if there is one.
fn ease_labels(d: &mut Drawing) {
    let mut boxes: Vec<(Option<usize>, [f64; 4])> = Vec::new();
    for (i, t) in d.texts.iter().enumerate() {
        if let Some(b) = text_box(t) {
            boxes.push((Some(i), b));
        }
    }
    for s in &d.shapes {
        if s.tag.is_none() {
            continue;
        }
        let pts: Vec<Pt> = match &s.geom {
            SchGeom::Line(v) | SchGeom::Poly(v) => v.clone(),
            SchGeom::Rect { min, max, .. } => vec![*min, *max],
            SchGeom::Arc { c, r, .. } => {
                vec![[c[0] - r[0], c[1] - r[1]], [c[0] + r[0], c[1] + r[1]]]
            }
        };
        if pts.is_empty() {
            continue;
        }
        let b = pts
            .iter()
            .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
                [
                    b[0].min(p[0]),
                    b[1].min(p[1]),
                    b[2].max(p[0]),
                    b[3].max(p[1]),
                ]
            });
        boxes.push((None, b));
    }
    for p in &d.parts {
        boxes.push((None, [p.min[0], p.min[1], p.max[0], p.max[1]]));
    }
    for k in 0..d.tags.len() {
        if d.tags[k].kind != TagKind::Label {
            continue;
        }
        let Some(g) = d.tags[k].graphic.map(|g| g as usize) else {
            continue;
        };
        let Some(own) = d.texts.get(g).and_then(text_box) else {
            continue;
        };
        let at = d.tags[k].at[0];
        // The horizontal stretch of wire it sits on.
        let mut span = None;
        for w in &d.wires {
            for s in w.windows(2) {
                let (a, b) = (s[0], s[1]);
                if (a[1] - at[1]).abs() < 0.5 && (b[1] - at[1]).abs() < 0.5 {
                    let (lo, hi) = (a[0].min(b[0]), a[0].max(b[0]));
                    if at[0] >= lo - 0.5 && at[0] <= hi + 0.5 {
                        span = Some((lo, hi));
                    }
                }
            }
        }
        let Some((lo, hi)) = span else { continue };
        // Above the wire as drawn, or as far below it.
        let h = own[3] - own[1];
        let gap = own[1] - at[1];
        let drop = -(2.0 * gap + h);
        let free = |dx: f64, dy: f64, boxes: &[(Option<usize>, [f64; 4])]| {
            let b = [own[0] + dx, own[1] + dy, own[2] + dx, own[3] + dy];
            !boxes.iter().any(|(i, o)| *i != Some(g) && hits(&b, o))
        };
        if free(0.0, 0.0, &boxes) {
            continue;
        }
        let w = own[2] - own[0];
        let mut best = None;
        'search: for step in 0..400 {
            let m = step as f64 * 25.0;
            for dx in [m, -m] {
                let x = at[0] + dx;
                // The anchor stays on the wire, the name along it.
                let (l, r) = (own[0] + dx, own[0] + dx + w);
                if x < lo || x > hi || l < lo - 50.0 || r > hi + 50.0 {
                    continue;
                }
                for dy in [0.0, drop] {
                    if free(dx, dy, &boxes) {
                        best = Some((dx, dy));
                        break 'search;
                    }
                }
            }
        }
        if let Some((dx, dy)) = best {
            d.tags[k].at[0][0] += dx;
            d.texts[g].at[0] += dx;
            d.texts[g].at[1] += dy;
            for (i, b) in boxes.iter_mut() {
                if *i == Some(g) {
                    *b = [b[0] + dx, b[1] + dy, b[2] + dx, b[3] + dy];
                }
            }
        }
    }
}

/// Moves a circuit just drawn out of the way of the next (each is drawn
/// at the same spot) until the sheet is packed. Returns it with its box.
/// A net reached next and the (part, pin, other pin) steps that reach it.
type Branch = (usize, Vec<(usize, usize, usize)>);

fn stash(d: &mut Drawing, mut sel: SchSel, k: usize) -> (SchSel, [f64; 4]) {
    // The junction dots on its wires go with it.
    let ends: Vec<Pt> = sel.wires.iter().flat_map(|&w| d.wires[w].clone()).collect();
    for (j, &at) in d.junctions.iter().enumerate() {
        if !sel.junctions.contains(&j) && ends.iter().any(|&e| same(e, at)) {
            sel.junctions.push(j);
        }
    }
    let b = sel_box(d, &sel);
    let to = [-200_000.0, 200_000.0 + 40_000.0 * k as f64];
    d.xf_sel_mode(&sel, Xf::Shift([to[0] - b[0], to[1] - b[1]]), false);
    let b = sel_box(d, &sel);
    (sel, b)
}

/// Directives of nets drawn in this circuit: on the circuit's first
/// wire of that net.
fn place_directives(c: &mut Ctx, d: &mut Drawing) {
    let wires = c.sel.wires.clone();
    let mut left = Vec::new();
    for (g, tp) in std::mem::take(&mut c.directives) {
        let spot = wires.iter().find_map(|&w| {
            let pts = &d.wires[w];
            let on = d.nets.iter().find(|n| n.wires.contains(&(w as u32)))?;
            let p = on.pins.first()?;
            (c.gid[*p as usize] == g).then(|| {
                let (a, b) = (pts[0], pts[1]);
                [((a[0] + b[0]) / 2.0 / 10.0).round() * 10.0, a[1]]
            })
        });
        match spot {
            Some(at)
                if (d.wires.iter().any(|w| {
                    w.windows(2)
                        .any(|s| (s[0][1] - at[1]).abs() < 0.5 && (s[1][1] - at[1]).abs() < 0.5)
                })) =>
            {
                let t = d.tags.len();
                let off = Xf::Shift([at[0] - tp.tag.at[0][0], at[1] - tp.tag.at[0][1]]);
                let mut tag = tp.tag.clone();
                for p in tag.at.iter_mut() {
                    *p = off.apply(*p);
                }
                tag.graphic = None;
                if let Some(mut tx) = tp.text.clone() {
                    off.text(&mut tx);
                    tag.graphic = Some(d.texts.len() as u32);
                    d.texts.push(tx);
                }
                for s in &tp.shapes {
                    let mut s = s.clone();
                    off.geom(&mut s.geom);
                    s.tag = Some(t as u32);
                    d.shapes.push(s);
                }
                d.tags.push(tag);
                c.sel.tags.push(t);
            }
            _ => left.push((g, tp)),
        }
    }
    c.directives = left;
}

// ---- RF chains, drawn as Analog Devices' evaluation boards draw them ----
//
// A connector whose signal runs through series parts into a balun is a
// receive or transmit chain. It is drawn on one row, left to right:
// the connector, then each net in turn with its shunt parts dropping to
// ground and its series parts in line (options not fitted stacked above
// and below the fitted one), the balun, and the balanced side as two
// rails, the parts across the pair standing between them.

/// The direction a pin points out of its part, along x or y.
fn pin_dir(d: &Drawing, p: usize) -> Pt {
    let (a, b) = (d.pins[p].at, d.pins[p].base);
    let v = [a[0] - b[0], a[1] - b[1]];
    if v[0].abs() >= v[1].abs() {
        [v[0].signum(), 0.0]
    } else {
        [0.0, v[1].signum()]
    }
}

fn is_dni(d: &Drawing, p: usize) -> bool {
    d.texts
        .iter()
        .any(|t| t.part == Some(p as u32) && t.text.trim().eq_ignore_ascii_case("DNI"))
}

/// Room a hanging part takes along the wire, its texts included.
fn text_width(d: &Drawing, p: usize) -> f64 {
    let w = d
        .texts
        .iter()
        .filter(|t| t.part == Some(p as u32))
        .map(|t| t.text.chars().count() as f64 * 0.6 * t.size)
        .fold(0.0, f64::max);
    (((w + 230.0) / 50.0).ceil() * 50.0).max(350.0)
}

fn add(a: Pt, v: Pt, k: f64) -> Pt {
    [a[0] + v[0] * k, a[1] + v[1] * k]
}

/// A balun on the way from net `g`: a transformer (T…) with three or more
/// pins, fitted, reached through at most `steps` series parts.
fn balun_ahead(
    c: &Ctx,
    d: &Drawing,
    g: usize,
    steps: u32,
    seen: &mut HashSet<usize>,
) -> Option<usize> {
    if !seen.insert(g) {
        return None;
    }
    if let Some(t) = c.balun_on(d, g) {
        return Some(t);
    }
    if steps == 0 {
        return None;
    }
    for (_, _, b) in c.loose_on(d, g) {
        let o = c.gid[b];
        if c.gnd(o) || c.rail(o) {
            continue;
        }
        if let Some(t) = balun_ahead(c, d, o, steps - 1, seen) {
            return Some(t);
        }
    }
    None
}

impl Ctx {
    /// A fitted transformer with a pin on `g`, not drawn yet.
    fn balun_on(&self, d: &Drawing, g: usize) -> Option<usize> {
        let mut found: Vec<usize> = self.groups[g]
            .pins
            .iter()
            .map(|&q| d.pins[q].part as usize)
            .filter(|&p| {
                let des = d.parts[p].designator.to_uppercase();
                des.starts_with('T') && !self.drawn.contains(&p) && part_pins(d, p).len() >= 3
            })
            .collect();
        found.sort_unstable();
        found.dedup();
        found.sort_by_key(|&p| is_dni(d, p));
        found.first().copied().filter(|&p| !is_dni(d, p))
    }

    /// Turns fixed part `part` until pin `pin` points along `want`, and
    /// moves it so the pin's end lands on `at`.
    fn put_fixed(&mut self, d: &mut Drawing, part: usize, pin: usize, want: Pt, at: Pt) {
        let sel = SchSel {
            parts: vec![part],
            no_erc: no_erc_of(d, part),
            ..Default::default()
        };
        for _ in 0..4 {
            let v = pin_dir(d, pin);
            if v[0] * want[0] + v[1] * want[1] > 0.5 {
                break;
            }
            let a = d.pins[pin].at;
            d.xf_sel_mode(&sel, Xf::Turn(a), false);
        }
        let a = d.pins[pin].at;
        d.xf_sel_mode(&sel, Xf::Shift([at[0] - a[0], at[1] - a[1]]), false);
        self.drawn.insert(part);
        self.sel.parts.push(part);
        self.sel.no_erc.extend(sel.no_erc);
    }

    /// Part `p` hung from `at` along `dir` (pin `a` there); its far pin
    /// ends in its net's name (a ground or supply symbol, or a label).
    fn hang(&mut self, d: &mut Drawing, p: usize, a: usize, b: usize, at: Pt, dir: Pt) {
        self.place(d, p, a, at, dir);
        let e = d.pins[b].at;
        let end = add(e, dir, 100.0);
        self.wire(d, vec![e, end]);
        let o = self.gid[b];
        self.put_tag(d, o, end, dir);
    }

    /// Series parts between two nets side by side: the fitted one on the
    /// wire at `y`, the others stacked above and below it, joined at both
    /// ends. Starts at x `x0`; returns where it ends.
    fn bundle(
        &mut self,
        d: &mut Drawing,
        mut parts: Vec<(usize, usize, usize)>,
        x0: f64,
        y: f64,
        up: f64,
    ) -> f64 {
        parts.sort_by_key(|&(p, _, _)| {
            let des = d.parts[p].designator.to_uppercase();
            let kind = if des.starts_with('L') || des.starts_with('E') || des.starts_with("FB") {
                0
            } else if des.starts_with('R') {
                1
            } else {
                2
            };
            (is_dni(d, p), kind)
        });
        let mut ys = Vec::new();
        for i in 0..parts.len() {
            let k = i.div_ceil(2) as f64;
            // The first extra part goes away from the pair's middle.
            let side = if i % 2 == 1 { up } else { -up };
            ys.push(y + side * k * 450.0);
        }
        let start = x0 + 250.0;
        let mut ends = Vec::new();
        for (&(p, a, b), &yk) in parts.iter().zip(&ys) {
            self.place(d, p, a, [start, yk], [1.0, 0.0]);
            ends.push(d.pins[b].at);
        }
        let x1 = ends.iter().map(|e| e[0]).fold(start + 200.0, f64::max) + 250.0;
        let (lo, hi) = ys.iter().fold((y, y), |(l, h), &v| (l.min(v), h.max(v)));
        if hi > lo {
            self.wire(d, vec![[x0, lo], [x0, hi]]);
            self.wire(d, vec![[x1, lo], [x1, hi]]);
        }
        for (k, &yk) in ys.iter().enumerate() {
            self.wire(d, vec![[x0, yk], [start, yk]]);
            self.wire(d, vec![ends[k], [x1, yk]]);
        }
        x1
    }

    /// Names net `g` on the wire it starts with, from `a` to `b`, when it
    /// has a name of its own or reaches parts drawn elsewhere.
    fn name_rail(&mut self, d: &mut Drawing, g: usize, a: Pt, b: Pt) {
        let named = self.groups[g].name.is_some();
        if named && !self.gnd(g) {
            self.name_on_wire(d, g, a, b);
        }
    }

    /// Draws the chain from connector `j`'s signal pin `sig`, its row on
    /// y = 0 from x = 0. False when it is not a chain.
    fn chain(&mut self, d: &mut Drawing, j: usize, sig: usize) -> bool {
        let y = 0.0;
        self.put_fixed(d, j, sig, [1.0, 0.0], [0.0, y]);
        self.stubs(d, j, &[sig]);
        let mut pen = [0.0, y];
        let mut g = self.gid[sig];
        let mut x = 900.0;
        for _ in 0..40 {
            self.wire(d, vec![pen, [x, y]]);
            self.name_rail(d, g, pen, [x, y]);
            pen = [x, y];
            x += 400.0;
            if let Some(t) = self.balun_on(d, g) {
                self.wire(d, vec![pen, [x, y]]);
                let pin = part_pins(d, t)
                    .into_iter()
                    .find(|&q| self.gid[q] == g)
                    .unwrap_or(sig);
                self.put_fixed(d, t, pin, [-1.0, 0.0], [x, y]);
                self.balanced(d, t, pin);
                return true;
            }
            let parts = self.loose_on(d, g);
            let mut by_next: Vec<Branch> = Vec::new();
            let mut hangs = Vec::new();
            for (p, a, b) in parts {
                let o = self.gid[b];
                if self.gnd(o) || self.rail(o) {
                    hangs.push((p, a, b));
                } else if let Some(e) = by_next.iter_mut().find(|e| e.0 == o) {
                    e.1.push((p, a, b));
                } else {
                    by_next.push((o, vec![(p, a, b)]));
                }
            }
            // Carry on toward the balun; other series parts hang off.
            let pick = by_next
                .iter()
                .position(|(o, _)| balun_ahead(self, d, *o, 6, &mut HashSet::from([g])).is_some())
                .or(if by_next.len() == 1 { Some(0) } else { None });
            let next = pick.map(|i| by_next.remove(i));
            for (_, v) in by_next {
                hangs.extend(v);
            }
            for (p, a, b) in hangs {
                self.wire(d, vec![pen, [x, y]]);
                pen = [x, y];
                d.add_junction(pen);
                self.hang(d, p, a, b, pen, [0.0, -1.0]);
                x += text_width(d, p) + 200.0;
            }
            let Some((o, series)) = next else {
                let end = [x, y];
                self.wire(d, vec![pen, end]);
                self.put_tag(d, g, end, [1.0, 0.0]);
                return true;
            };
            self.wire(d, vec![pen, [x, y]]);
            let x1 = self.bundle(d, series, x, y, 1.0);
            pen = [x1, y];
            g = o;
            x = x1 + 1200.0;
        }
        true
    }

    /// A fixed part's pins other than `skip`: a short wire and the net's
    /// name (ground and supply symbols, labels), pins left open alone.
    fn stubs(&mut self, d: &mut Drawing, part: usize, skip: &[usize]) {
        let mut done: Vec<Pt> = Vec::new();
        for q in part_pins(d, part) {
            if skip.contains(&q) {
                continue;
            }
            let at = d.pins[q].at;
            if done.iter().any(|&p| same(p, at)) {
                continue;
            }
            done.push(at);
            let g = self.gid[q];
            if self.groups[g].pins.len() == 1 && self.groups[g].name.is_none() {
                continue;
            }
            let dir = pin_dir(d, q);
            let end = add(at, dir, 100.0);
            self.wire(d, vec![at, end]);
            let gd = if self.gnd(g) { [0.0, -1.0] } else { dir };
            self.put_tag(d, g, end, gd);
        }
    }

    /// The balun's other side: its ground and RF-ground pins, then the
    /// balanced pair as two rails.
    fn balanced(&mut self, d: &mut Drawing, t: usize, unbal: usize) {
        let pins = part_pins(d, t);
        let mut pair = Vec::new();
        let mut rest = vec![unbal];
        for &q in &pins {
            if q == unbal {
                continue;
            }
            let g = self.gid[q];
            if self.gnd(g) || (self.groups[g].pins.len() == 1 && self.groups[g].name.is_none()) {
                continue;
            }
            let parts = self.loose_on(d, g);
            let to_gnd = !parts.is_empty()
                && parts.iter().all(|&(_, _, b)| {
                    let o = self.gid[b];
                    self.gnd(o) || self.rail(o)
                });
            if to_gnd {
                // An RF ground or feed: its parts hang from a short wire.
                rest.push(q);
                let dir = pin_dir(d, q);
                let at = d.pins[q].at;
                // Out of the pin, then down under the balun, the parts
                // dropping from a wire running back under it.
                let (s0, run) = if dir[0] == 0.0 {
                    (add(at, dir, 200.0), [1.0, 0.0])
                } else {
                    let p1 = add(at, dir, 250.0);
                    let low = d.parts[t].min[1] - 350.0;
                    self.wire(d, vec![at, p1, [p1[0], low]]);
                    ([p1[0], low], [-dir[0], 0.0])
                };
                if dir[0] == 0.0 {
                    self.wire(d, vec![at, s0]);
                }
                let hang = if dir[0] == 0.0 && dir[1] < 0.0 {
                    dir
                } else {
                    [0.0, -1.0]
                };
                let mut pen = s0;
                let mut k = 400.0;
                for (i, (p, a, b)) in parts.into_iter().enumerate() {
                    let n = add(s0, run, k);
                    self.wire(d, vec![pen, n]);
                    if i == 0 {
                        self.name_rail(d, g, pen, n);
                    }
                    pen = n;
                    d.add_junction(n);
                    self.hang(d, p, a, b, n, hang);
                    k += text_width(d, p);
                }
            } else {
                pair.push(q);
            }
        }
        self.stubs(d, t, &rest.iter().chain(&pair).copied().collect::<Vec<_>>());
        if pair.len() != 2 {
            for q in pair {
                let dir = pin_dir(d, q);
                let at = d.pins[q].at;
                let end = add(at, dir, 300.0);
                self.wire(d, vec![at, end]);
                self.put_tag(d, self.gid[q], end, dir);
            }
            return;
        }
        // The + side on top.
        let plus = |c: &Self, q: usize| {
            let n = c.groups[c.gid[q]].name.clone().unwrap_or_default();
            (n.contains('+') || n.ends_with('P'), d.pins[q].at[1])
        };
        pair.sort_by(|&a, &b| plus(self, b).partial_cmp(&plus(self, a)).unwrap());
        let (qp, qn) = (pair[0], pair[1]);
        let (ap, an) = (d.pins[qp].at, d.pins[qn].at);
        let xs = ap[0].max(an[0]) + 500.0;
        let (yp, yn) = (ap[1].max(an[1]) + 850.0, ap[1].min(an[1]) - 850.0);
        self.wire(d, vec![ap, [xs, ap[1]], [xs, yp]]);
        self.wire(d, vec![an, [xs + 100.0, an[1]], [xs + 100.0, yn]]);
        let mut pens = [[xs, yp], [xs + 100.0, yn]];
        let mut gs = [Some(self.gid[qp]), Some(self.gid[qn])];
        let rails = [yp, yn];
        let out = [1.0, -1.0];
        let mut x = xs + 500.0;
        for _ in 0..40 {
            for k in 0..2 {
                if let Some(g) = gs[k] {
                    let to = [x, rails[k]];
                    self.wire(d, vec![pens[k], to]);
                    self.name_rail(d, g, pens[k], to);
                    pens[k] = to;
                }
            }
            x += 400.0;
            // Parts across the pair.
            if let [Some(gp), Some(gn)] = gs {
                let across: Vec<(usize, usize, usize)> = self
                    .loose_on(d, gp)
                    .into_iter()
                    .filter(|&(_, _, b)| self.gid[b] == gn)
                    .collect();
                for (p, a, b) in across {
                    let top = [x, yp];
                    self.wire(d, vec![pens[0], top]);
                    pens[0] = top;
                    d.add_junction(top);
                    self.place(d, p, a, top, [0.0, -1.0]);
                    let e = d.pins[b].at;
                    let bot = [x, yn];
                    self.wire(d, vec![e, bot]);
                    self.wire(d, vec![pens[1], bot]);
                    pens[1] = bot;
                    d.add_junction(bot);
                    x += text_width(d, p) + 200.0;
                }
            }
            let mut next: [Option<Branch>; 2] = [None, None];
            for k in 0..2 {
                let Some(g) = gs[k] else { continue };
                let other = gs[1 - k];
                let mut by_next: Vec<Branch> = Vec::new();
                let mut hangs = Vec::new();
                for (p, a, b) in self.loose_on(d, g) {
                    let o = self.gid[b];
                    if Some(o) == other {
                        continue;
                    }
                    if self.gnd(o) || self.rail(o) {
                        hangs.push((p, a, b));
                    } else if let Some(e) = by_next.iter_mut().find(|e| e.0 == o) {
                        e.1.push((p, a, b));
                    } else {
                        by_next.push((o, vec![(p, a, b)]));
                    }
                }
                by_next.sort_by_key(|e| std::cmp::Reverse(e.1.len()));
                if !by_next.is_empty() {
                    next[k] = Some(by_next.remove(0));
                }
                for (_, v) in by_next {
                    hangs.extend(v);
                }
                for (p, a, b) in hangs {
                    let at = [x, rails[k]];
                    self.wire(d, vec![pens[k], at]);
                    pens[k] = at;
                    d.add_junction(at);
                    self.hang(d, p, a, b, at, [0.0, out[k]]);
                    x += text_width(d, p) + 200.0;
                }
            }
            if next.iter().all(|n| n.is_none()) {
                for k in 0..2 {
                    if let Some(g) = gs[k] {
                        let end = [x, rails[k]];
                        self.wire(d, vec![pens[k], end]);
                        self.put_tag(d, g, end, [1.0, 0.0]);
                    }
                }
                return;
            }
            let x0 = x;
            let mut x1 = x0;
            let mut ends = [0.0; 2];
            for k in 0..2 {
                if let Some((_, parts)) = next[k].take().map(|(o, v)| {
                    gs[k] = Some(o);
                    (o, v)
                }) {
                    self.wire(d, vec![pens[k], [x0, rails[k]]]);
                    ends[k] = self.bundle(d, parts, x0, rails[k], out[k]);
                    x1 = x1.max(ends[k]);
                } else if let Some(g) = gs[k].take() {
                    // This side ends here.
                    let end = [x0 + 100.0, rails[k]];
                    self.wire(d, vec![pens[k], end]);
                    self.put_tag(d, g, end, [1.0, 0.0]);
                    ends[k] = f64::NAN;
                }
            }
            for k in 0..2 {
                if gs[k].is_some() && !ends[k].is_nan() {
                    if ends[k] < x1 {
                        self.wire(d, vec![[ends[k], rails[k]], [x1, rails[k]]]);
                    }
                    pens[k] = [x1, rails[k]];
                }
            }
            x = x1 + 1200.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::*;

    fn part(d: &mut Drawing, des: &str, min: Pt, max: Pt) -> u32 {
        d.parts.push(SchPart {
            designator: des.into(),
            symbol: 0,
            min,
            max,
            gate: 0,
        });
        (d.parts.len() - 1) as u32
    }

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
    fn rail_names() {
        for r in ["1P8V", "FMCA_VCC_12P0V", "1P0V_JESD_IN", "3V3", "VDD"] {
            assert!(rail_name(r), "{r}");
        }
        for r in [
            "1P8V_SW", "1P8V_FB", "1P0VJ_EN", "RX1_IN", "GPIO_14", "N$C1_2",
        ] {
            assert!(!rail_name(r), "{r}");
        }
    }

    #[test]
    fn a_regulator_gets_its_parts_wired_to_its_pins() {
        let mut d = Drawing {
            size: [17000.0, 11000.0],
            ..Default::default()
        };
        // U1: VIN on the left, SW and VO on the right.
        let u = part(&mut d, "U1", [2000.0, 2000.0], [2600.0, 2400.0]);
        pin(&mut d, u, [1900.0, 2300.0], [2000.0, 2300.0], "1");
        pin(&mut d, u, [2700.0, 2300.0], [2600.0, 2300.0], "2");
        pin(&mut d, u, [2700.0, 2100.0], [2600.0, 2100.0], "3");
        // Every pin joined to its parts by labels only.
        for (k, (p, name)) in [(0usize, "VIN"), (1, "SW"), (2, "1P8V")].iter().enumerate() {
            let at = d.pins[*p].at;
            let dx = if k == 0 { -100.0 } else { 100.0 };
            d.add_wire(vec![at, [at[0] + dx, at[1]]]);
            d.add_label([at[0] + dx, at[1]], name);
        }
        // C1 VIN-GND, L1 SW-1P8V, C2 1P8V-GND, far off.
        let two = |d: &mut Drawing, des: &str, x: f64, a: &str, b: &str| {
            let p = part(d, des, [x, 8000.0], [x + 300.0, 8040.0]);
            pin(d, p, [x, 8000.0], [x + 50.0, 8000.0], "1");
            pin(d, p, [x + 300.0, 8000.0], [x + 250.0, 8000.0], "2");
            d.add_wire(vec![[x, 8000.0], [x - 100.0, 8000.0]]);
            d.add_label([x - 100.0, 8000.0], a);
            d.add_wire(vec![[x + 300.0, 8000.0], [x + 400.0, 8000.0]]);
            d.add_label([x + 400.0, 8000.0], b);
        };
        two(&mut d, "C1", 6000.0, "VIN", "GND");
        two(&mut d, "L1", 7000.0, "SW", "1P8V");
        two(&mut d, "C2", 8000.0, "1P8V", "GND");
        d.connect();
        let before = signature(&d);
        assert!(redraw(&mut d).is_ok());
        assert_eq!(signature(&d), before);
        // C1 now hangs from U1's VIN wire, L1 runs on from SW.
        let wired = |d: &Drawing, a: usize, b: usize| {
            d.nets
                .iter()
                .any(|n| n.pins.contains(&(a as u32)) && n.pins.contains(&(b as u32)))
        };
        assert!(wired(&d, 0, 3), "C1 on VIN by wire");
        assert!(wired(&d, 1, 5), "L1 on SW by wire");
        // SW is joined by wire alone; its name stays on it.
        assert!(d
            .tags
            .iter()
            .all(|t| t.text != "VIN" || t.kind == TagKind::Label));
    }
}
