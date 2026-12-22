//! Reshaping placed buses and signal harnesses by their corners and
//! segments, and changing harness connectors, with what hangs on them.

use crate::sch_edit::{drag_line_ends, inside_segment, same, tidy_line, Xf};
use crate::schematic::*;

/// The thick lines that carry many nets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThickLine {
    Bus,
    Signal,
}

impl Drawing {
    pub fn thick_lines(&self, of: ThickLine) -> &Vec<Vec<Pt>> {
        match of {
            ThickLine::Bus => &self.buses,
            ThickLine::Signal => &self.signal_harnesses,
        }
    }

    fn thick_lines_mut(&mut self, of: ThickLine) -> &mut Vec<Vec<Pt>> {
        match of {
            ThickLine::Bus => &mut self.buses,
            ThickLine::Signal => &mut self.signal_harnesses,
        }
    }

    /// Whether a port, sheet entry or harness connector holds a thick
    /// line's end at `p`. (Labels do not: they go with the line.)
    fn thick_held(&self, p: Pt) -> bool {
        self.tags
            .iter()
            .any(|t| t.kind != TagKind::Label && t.at.iter().any(|&q| same(q, p)))
            || self.harnesses.iter().any(|h| same(h.bundle_at(), p))
    }

    /// Drags segment `k` of a bus or signal harness by `d`: across itself
    /// only, its neighbours stretching. An end on a port, sheet entry or
    /// connector keeps hold with a new leg; bus entries, labels and lines
    /// ending on the segment go with it, and the entries' wires follow.
    pub fn drag_thick_segment(&mut self, of: ThickLine, i: usize, k: usize, d: Pt) {
        let Some(line) = self.thick_lines(of).get(i) else {
            return;
        };
        if k + 1 >= line.len() {
            return;
        }
        let (a, b) = (line[k], line[k + 1]);
        let d = if (a[1] - b[1]).abs() < 0.5 {
            [0.0, d[1]]
        } else if (a[0] - b[0]).abs() < 0.5 {
            [d[0], 0.0]
        } else {
            d
        };
        if d == [0.0, 0.0] {
            return;
        }
        let last = line.len() - 2;
        let xf = Xf::Shift(d);
        let (keep_a, keep_b) = (
            k == 0 && self.thick_held(a),
            k == last && self.thick_held(b),
        );
        let on = |p: Pt| same(p, a) || same(p, b) || inside_segment(p, a, b);
        let line = &mut self.thick_lines_mut(of)[i];
        (line[k], line[k + 1]) = (xf.apply(a), xf.apply(b));
        if keep_b {
            line.push(b);
        }
        if keep_a {
            line.insert(0, a);
        }
        tidy_line(line);
        // What hangs on it.
        let mut moves: Vec<(Pt, Pt)> = Vec::new();
        if of == ThickLine::Bus {
            for e in &mut self.bus_entries {
                if on(e[0]) || on(e[1]) {
                    for p in e.iter_mut() {
                        if !on(*p) {
                            moves.push((*p, xf.apply(*p)));
                        }
                        *p = xf.apply(*p);
                    }
                }
            }
        }
        for t in 0..self.tags.len() {
            if self.tags[t].kind == TagKind::Label && self.tags[t].at.iter().any(|&p| on(p)) {
                self.shift_label(t, d);
            }
        }
        for (j, o) in self.thick_lines_mut(of).iter_mut().enumerate() {
            if j != i {
                let ends: Vec<(Pt, Pt)> = [o.first(), o.last()]
                    .into_iter()
                    .flatten()
                    .filter(|&&p| on(p))
                    .map(|&p| (p, xf.apply(p)))
                    .collect();
                drag_line_ends(o, &ends);
            }
        }
        self.drag_ends(&moves, &[]);
        let near: Vec<Pt> = moves.iter().flat_map(|&(a, b)| [a, b]).collect();
        self.fix_junctions(&near);
        self.connect();
    }

    /// Drags corner or end `k` of a bus or signal harness by `d`, which
    /// also makes it longer or shorter.
    pub fn drag_thick_corner(&mut self, of: ThickLine, i: usize, k: usize, d: Pt) {
        let Some(line) = self.thick_lines_mut(of).get_mut(i) else {
            return;
        };
        let Some(p) = line.get_mut(k) else { return };
        *p = [p[0] + d[0], p[1] + d[1]];
        let mut new = line.clone();
        tidy_line(&mut new);
        if new.len() >= 2 {
            *line = new;
        }
        self.connect();
    }

    fn shift_label(&mut self, t: usize, d: Pt) {
        let xf = Xf::Shift(d);
        let graphic = self.tags[t].graphic;
        for p in &mut self.tags[t].at {
            *p = xf.apply(*p);
        }
        if let Some(x) = graphic.and_then(|g| self.texts.get_mut(g as usize)) {
            xf.text(x);
        }
    }

    /// Puts harness connector `i` back as `new`. `from` gives, for each of
    /// its entries, the entry it was; the wires on those follow, and the
    /// signal harness follows its point.
    pub fn set_harness(&mut self, i: usize, new: Harness, from: &[Option<usize>]) {
        let Some(old) = self.harnesses.get(i).cloned() else {
            return;
        };
        let moves: Vec<(Pt, Pt)> = (new.entries.iter().zip(from))
            .filter_map(|(e, f)| Some((old.entry_at(old.entries.get((*f)?)?), new.entry_at(e))))
            .collect();
        let bundle = [(old.bundle_at(), new.bundle_at())];
        self.harnesses[i] = new;
        self.drag_ends(&moves, &[]);
        for line in &mut self.signal_harnesses {
            drag_line_ends(line, &bundle);
        }
        let near: Vec<Pt> = moves.iter().flat_map(|&(a, b)| [a, b]).collect();
        self.fix_junctions(&near);
        self.connect();
    }
}

impl Harness {
    /// Adds an entry below the last, the box growing to hold it. Returns
    /// where it went in the list.
    pub fn add_entry(&mut self, name: &str) -> usize {
        let side = u8::from(self.entries.is_empty() || self.entries_right());
        let dist = self.entries.iter().map(|e| e.dist).fold(0.0, f64::max) + 100.0;
        self.entries.push(HarnessEntry {
            name: name.to_string(),
            side,
            dist,
        });
        self.fit();
        self.entries.len() - 1
    }

    /// Makes the box hold every entry and its signal harness's point.
    pub fn fit(&mut self) {
        let low = (self.entries.iter().map(|e| e.dist)).fold(self.primary, f64::max);
        self.min[1] = self.min[1].min(self.max[1] - low - 100.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bus from a port along, up and along, with an entry and wire off
    /// its first leg and a label on it.
    fn bus() -> Drawing {
        let mut d = Drawing::default();
        d.tags.push(NetTag {
            at: vec![[500.0, 1000.0], [1000.0, 1000.0]],
            text: "D[0..7]".into(),
            kind: TagKind::Port,
            graphic: None,
            params: Vec::new(),
        });
        d.add_bus(vec![
            [1000.0, 1000.0],
            [3000.0, 1000.0],
            [3000.0, 2000.0],
            [4000.0, 2000.0],
        ]);
        d.add_bus_entry([2000.0, 1000.0], [2100.0, 1100.0]);
        d.add_wire(vec![[2100.0, 1100.0], [2100.0, 1800.0]]);
        d.add_label([1500.0, 1000.0], "D[0..7]");
        d
    }

    #[test]
    fn a_bus_segment_takes_its_entries_and_labels() {
        let mut d = bus();
        d.drag_thick_segment(ThickLine::Bus, 0, 0, [70.0, 200.0]);
        assert_eq!(
            d.buses[0],
            [
                [1000.0, 1000.0],
                [1000.0, 1200.0],
                [3000.0, 1200.0],
                [3000.0, 2000.0],
                [4000.0, 2000.0]
            ]
        );
        assert_eq!(d.bus_entries[0], [[2000.0, 1200.0], [2100.0, 1300.0]]);
        assert_eq!(d.wires[0], [[2100.0, 1300.0], [2100.0, 1800.0]]);
        let l = d.tags.iter().find(|t| t.kind == TagKind::Label).unwrap();
        assert_eq!(l.at, [[1500.0, 1200.0]]);
        // The far leg, whose end is free, moves whole.
        d.drag_thick_segment(ThickLine::Bus, 0, 3, [0.0, 100.0]);
        assert_eq!(d.buses[0].last(), Some(&[4000.0, 2100.0]));
        assert_eq!(d.buses[0].len(), 5);
    }

    #[test]
    fn a_bus_end_stretches() {
        let mut d = bus();
        d.drag_thick_corner(ThickLine::Bus, 0, 3, [500.0, 0.0]);
        assert_eq!(d.buses[0].last(), Some(&[4500.0, 2000.0]));
        assert_eq!(d.bus_entries[0][0], [2000.0, 1000.0]);
        // Onto its neighbour: that leg is gone, never the bus.
        let mut d = Drawing::default();
        d.add_bus(vec![[0.0, 0.0], [100.0, 0.0]]);
        d.drag_thick_corner(ThickLine::Bus, 0, 1, [-100.0, 0.0]);
        assert_eq!(d.buses[0].len(), 2);
    }

    #[test]
    fn harness_entries_change_with_their_wires() {
        let mut d = Drawing::default();
        let h = Harness::new([1000.0, 2000.0], "SPI", &["MOSI", "MISO", "SCK"], false);
        let (at, b) = (h.entry_at(&h.entries[1]), h.bundle_at());
        let sck = h.entry_at(&h.entries[2]);
        d.add_harness(h);
        d.add_wire(vec![at, [at[0] + 500.0, at[1]]]);
        d.add_wire(vec![sck, [sck[0] + 500.0, sck[1]]]);
        d.add_signal_harness(vec![b, [b[0] - 500.0, b[1]]]);
        let mut n = d.harnesses[0].clone();
        n.entries.remove(0);
        n.entries[0].dist = 100.0;
        n.entries[0].name = "SDO".into();
        n.primary = 100.0;
        assert_eq!(n.add_entry("CS"), 2);
        d.set_harness(0, n, &[Some(1), Some(2), None]);
        assert_eq!(d.wires[0][0], [at[0], 1900.0]);
        assert_eq!(d.wires[1][0], sck);
        assert_eq!(d.signal_harnesses[0][0], [b[0], 1900.0]);
        let h = &d.harnesses[0];
        assert_eq!(h.entries[2].dist, 400.0);
        assert_eq!(h.max[1] - h.min[1], 500.0);
    }
}
