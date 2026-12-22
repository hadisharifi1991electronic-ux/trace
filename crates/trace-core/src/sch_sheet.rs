//! Sheet symbols as one object: the box, its name and file texts and its
//! sheet entries move, resize and go together. The drawing holds these
//! apart (`links`, `tags`, `shapes`, `texts`), as read from a file, so
//! what belongs to a symbol is found by where it lies.

use crate::sch_edit::{drag_line_ends, same, Xf};
use crate::schematic::*;

/// How long an entry's arrow is and half how wide, in mil.
const ENTRY: [f64; 2] = [100.0, 40.0];
/// Name and file texts this near a box may be its own, in mil.
const TEXT_REACH: f64 = 500.0;

/// One entry of a sheet symbol being edited.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SymbolEntry {
    /// Its tag, or none for a new entry.
    pub tag: Option<usize>,
    pub name: String,
    /// 0 left, 1 right, 2 top, 3 bottom, as Altium numbers them.
    pub side: u8,
    /// Below the top edge, or right of the left edge, in mil.
    pub dist: f64,
}

/// A sheet symbol, whole.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SheetSymbol {
    pub min: Pt,
    pub max: Pt,
    pub name: String,
    pub file: String,
    pub entries: Vec<SymbolEntry>,
}

impl SheetSymbol {
    /// Where an entry connects.
    pub fn entry_at(&self, e: &SymbolEntry) -> Pt {
        match e.side {
            1 => [self.max[0], self.max[1] - e.dist],
            2 => [self.min[0] + e.dist, self.max[1]],
            3 => [self.min[0] + e.dist, self.min[1]],
            _ => [self.min[0], self.max[1] - e.dist],
        }
    }

    /// How long the edge of `side` is.
    pub fn edge(&self, side: u8) -> f64 {
        let k = usize::from(side < 2);
        self.max[k] - self.min[k]
    }

    /// Adds an entry at the first free 100 mil step of `side`, making the
    /// box larger when that edge is full.
    pub fn add_entry(&mut self, name: &str, side: u8) {
        let used = |d: f64| {
            (self.entries.iter()).any(|e| e.side == side && (e.dist - d).abs() < ENTRY[1] * 2.0)
        };
        let mut dist = 100.0;
        while used(dist) {
            dist += 100.0;
        }
        self.entries.push(SymbolEntry {
            tag: None,
            name: name.to_string(),
            side,
            dist,
        });
        self.fit();
    }

    /// Makes the box hold every entry: it grows down and to the right.
    pub fn fit(&mut self) {
        for e in &self.entries {
            let need = e.dist + 100.0;
            if e.side < 2 {
                self.min[1] = self.min[1].min(self.max[1] - need);
            } else {
                self.max[0] = self.max[0].max(self.min[0] + need);
            }
        }
    }

    /// Moved, turned or mirrored. It keeps reading upright, as ports do: a
    /// turn only carries it round, mirrors swap its sides.
    pub fn moved(&self, xf: Xf) -> SheetSymbol {
        let mut n = self.clone();
        let (a, b) = (xf.apply(self.min), xf.apply(self.max));
        n.min = [a[0].min(b[0]), a[1].min(b[1])];
        n.max = [a[0].max(b[0]), a[1].max(b[1])];
        let flip = |n: &mut SheetSymbol, pair: [u8; 2]| {
            for e in &mut n.entries {
                if e.side == pair[0] {
                    e.side = pair[1];
                } else if e.side == pair[1] {
                    e.side = pair[0];
                } else {
                    e.dist = self.edge(e.side) - e.dist;
                }
            }
        };
        match xf {
            Xf::Shift(_) => {}
            Xf::Turn(_) => {
                let half = [self.edge(2) / 2.0, self.edge(0) / 2.0];
                let mid = xf.apply([self.min[0] + half[0], self.min[1] + half[1]]);
                // On the grid the corner was on.
                let to = [mid[0] - half[0], mid[1] - half[1]];
                let d = crate::sch_edit::snap([to[0] - self.min[0], to[1] - self.min[1]], 50.0);
                n.min = [self.min[0] + d[0], self.min[1] + d[1]];
                n.max = [self.max[0] + d[0], self.max[1] + d[1]];
            }
            Xf::MirrorX(_) => flip(&mut n, [0, 1]),
            Xf::MirrorY(_) => flip(&mut n, [2, 3]),
        }
        n
    }
}

/// How an entry on `side` is drawn at `at`: its arrow, and where its name
/// goes with its turn and justification.
pub fn entry_art(side: u8, at: Pt) -> (Vec<Pt>, Pt, u8, u8) {
    let (inward, rot, just): (Pt, u8, u8) = match side {
        1 => ([-1.0, 0.0], 0, 5),
        2 => ([0.0, -1.0], 1, 5),
        3 => ([0.0, 1.0], 1, 3),
        _ => ([1.0, 0.0], 0, 3),
    };
    let [l, h] = ENTRY;
    let q = |a: f64, b: f64| {
        [
            at[0] + inward[0] * a - inward[1] * b,
            at[1] + inward[1] * a + inward[0] * b,
        ]
    };
    let arrow = vec![q(0.0, h), q(l - h, h), q(l, 0.0), q(l - h, -h), q(0.0, -h)];
    (arrow, q(l + 30.0, 0.0), rot, just)
}

fn free(s: &SchShape) -> bool {
    s.part.is_none() && s.wire.is_none() && s.tag.is_none()
}

/// Whether `s` is the arrow of a sheet entry at `at`.
fn is_arrow(s: &SchShape, at: Pt) -> bool {
    let SchGeom::Poly(v) = &s.geom else {
        return false;
    };
    free(s)
        && v.len() == 5
        && same([(v[0][0] + v[4][0]) / 2.0, (v[0][1] + v[4][1]) / 2.0], at)
        && ((v[0][0] - v[4][0]).hypot(v[0][1] - v[4][1]) - ENTRY[1] * 2.0).abs() < 1.0
}

fn is_box(s: &SchShape, l: &SheetLink) -> bool {
    free(s)
        && matches!(&s.geom, SchGeom::Rect { min, max, .. }
            if same(*min, l.min) && same(*max, l.max))
}

fn on_edge(p: Pt, l: &SheetLink) -> bool {
    let near = |a: f64, b: f64| (a - b).abs() < 1.0;
    let within = |k: usize| p[k] >= l.min[k] - 1.0 && p[k] <= l.max[k] + 1.0;
    ((near(p[0], l.min[0]) || near(p[0], l.max[0])) && within(1))
        || ((near(p[1], l.min[1]) || near(p[1], l.max[1])) && within(0))
}

/// How far `p` lies from a symbol's box.
fn away(p: Pt, l: &SheetLink) -> f64 {
    let d = |k: usize| (l.min[k] - p[k]).max(p[k] - l.max[k]).max(0.0);
    d(0).hypot(d(1))
}

impl Drawing {
    /// The sheet symbol tag `t`, a sheet entry, sits on: the smallest box
    /// that holds it, where boxes touch.
    pub fn entry_symbol(&self, t: usize) -> Option<usize> {
        let tag = self.tags.get(t)?;
        if tag.kind != TagKind::SheetEntry {
            return None;
        }
        let p = *tag.at.first()?;
        let area = |l: &SheetLink| (l.max[0] - l.min[0]) * (l.max[1] - l.min[1]);
        (self.links.iter().enumerate())
            .filter(|(_, l)| on_edge(p, l))
            .min_by(|a, b| area(a.1).total_cmp(&area(b.1)))
            .map(|(i, _)| i)
    }

    /// The texts that show symbol `i`'s name and file.
    pub fn symbol_texts(&self, i: usize) -> [Option<usize>; 2] {
        let Some(l) = self.links.get(i) else {
            return [None; 2];
        };
        let find = |want: &str, of: fn(&SheetLink) -> &str, not: Option<usize>| {
            let want = want.trim();
            if want.is_empty() {
                return None;
            }
            (0..self.texts.len())
                .filter(|&k| Some(k) != not && self.texts[k].part.is_none())
                .filter(|&k| self.texts[k].text.trim() == want)
                .filter(|&k| !self.tags.iter().any(|t| t.graphic == Some(k as u32)))
                .map(|k| (k, away(self.texts[k].at, l)))
                .filter(|&(k, d)| {
                    // Not a nearer symbol's text of the same words.
                    d < TEXT_REACH
                        && !(self.links.iter().enumerate()).any(|(j, o)| {
                            j != i && of(o).trim() == want && away(self.texts[k].at, o) < d
                        })
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(k, _)| k)
        };
        let name = find(&l.name, |l| &l.name, None);
        [name, find(&l.file, |l| &l.file, name)]
    }

    /// Whether text `k` is a sheet symbol's name or file.
    pub(crate) fn is_symbol_text(&self, k: usize) -> bool {
        let Some(t) = self.texts.get(k).map(|t| t.text.trim()) else {
            return false;
        };
        (0..self.links.len()).any(|i| {
            let l = &self.links[i];
            (l.name.trim() == t || l.file.trim() == t) && self.symbol_texts(i).contains(&Some(k))
        })
    }

    /// Whether shape `s` is a sheet symbol's box or an entry's arrow.
    pub(crate) fn is_symbol_shape(&self, s: &SchShape) -> bool {
        match &s.geom {
            SchGeom::Rect { .. } => self.links.iter().any(|l| is_box(s, l)),
            SchGeom::Poly(v) if v.len() == 5 => self
                .tags
                .iter()
                .any(|t| t.kind == TagKind::SheetEntry && t.at.iter().any(|&p| is_arrow(s, p))),
            _ => false,
        }
    }

    /// The shapes sheet symbol `i` is drawn with.
    pub(crate) fn symbol_shapes(&self, i: usize) -> Vec<usize> {
        let Some(l) = self.links.get(i) else {
            return Vec::new();
        };
        let at: Vec<Pt> = (0..self.tags.len())
            .filter(|&t| self.entry_symbol(t) == Some(i))
            .flat_map(|t| self.tags[t].at.iter().copied())
            .collect();
        (0..self.shapes.len())
            .filter(|&k| {
                let s = &self.shapes[k];
                is_box(s, l) || at.iter().any(|&p| is_arrow(s, p))
            })
            .collect()
    }

    /// The entries (`tags`) of sheet symbol `i`.
    pub fn symbol_entries(&self, i: usize) -> Vec<usize> {
        (0..self.tags.len())
            .filter(|&t| self.entry_symbol(t) == Some(i))
            .collect()
    }

    /// Sheet symbol `i`, whole, to change and put back.
    pub fn sheet_symbol(&self, i: usize) -> Option<SheetSymbol> {
        let l = self.links.get(i)?;
        let near = |a: f64, b: f64| (a - b).abs() < 1.0;
        let entries = self
            .symbol_entries(i)
            .into_iter()
            .map(|t| {
                let p = self.tags[t].at[0];
                let (side, dist) = if near(p[0], l.min[0]) {
                    (0, l.max[1] - p[1])
                } else if near(p[0], l.max[0]) {
                    (1, l.max[1] - p[1])
                } else if near(p[1], l.max[1]) {
                    (2, p[0] - l.min[0])
                } else {
                    (3, p[0] - l.min[0])
                };
                SymbolEntry {
                    tag: Some(t),
                    name: self.tags[t].text.clone(),
                    side,
                    dist,
                }
            })
            .collect();
        Some(SheetSymbol {
            min: l.min,
            max: l.max,
            name: l.name.clone(),
            file: l.file.clone(),
            entries,
        })
    }

    /// Places a sheet symbol, drawn as Altium draws one. Returns its index.
    pub fn add_sheet_symbol(&mut self, s: &SheetSymbol) -> usize {
        self.links.push(SheetLink {
            min: s.min,
            max: s.max,
            ..Default::default()
        });
        self.shapes.push(SchShape {
            geom: SchGeom::Rect {
                min: s.min,
                max: s.max,
                r: [0.0, 0.0],
            },
            width: 0.0,
            stroke: Some([0, 0, 0]),
            fill: Some([176, 255, 176]),
            dashed: false,
            part: None,
            wire: None,
            tag: None,
        });
        let i = self.links.len() - 1;
        self.set_sheet_symbol(i, s);
        i
    }

    /// Draws sheet symbol `i` anew as `s`: entries keep their tags where
    /// `s` names them, others come and go, and wiring on the entries
    /// follows them.
    pub fn set_sheet_symbol(&mut self, i: usize, s: &SheetSymbol) {
        let moves = self.put_sheet_symbol(i, s);
        self.drag_ends(&moves, &[]);
        for line in self.signal_harnesses.iter_mut().chain(&mut self.buses) {
            drag_line_ends(line, &moves);
        }
        let near: Vec<Pt> = moves.iter().flat_map(|&(a, b)| [a, b]).collect();
        self.fix_junctions(&near);
        self.connect();
    }

    /// The same without the wiring: returns where each entry went.
    pub(crate) fn put_sheet_symbol(&mut self, i: usize, s: &SheetSymbol) -> Vec<(Pt, Pt)> {
        let Some(old) = self.links.get(i).cloned() else {
            return Vec::new();
        };
        let had = self.symbol_entries(i);
        let texts = self.symbol_texts(i);
        // The arrows, found before anything moves.
        let arrow_of = |d: &Drawing, t: usize| {
            let p = d.tags[t].at[0];
            d.shapes.iter().position(|x| is_arrow(x, p))
        };
        let arrows: Vec<Option<usize>> = had.iter().map(|&t| arrow_of(self, t)).collect();
        let look = arrows
            .iter()
            .flatten()
            .next()
            .map(|&k| (self.shapes[k].stroke, self.shapes[k].fill));
        let text_look = had
            .iter()
            .filter_map(|&t| self.texts.get(self.tags[t].graphic? as usize))
            .next()
            .cloned();
        for x in &mut self.shapes {
            if is_box(x, &old) {
                if let SchGeom::Rect { min, max, .. } = &mut x.geom {
                    (*min, *max) = (s.min, s.max);
                }
            }
        }
        // Texts above the box keep to its top left, the rest to its bottom.
        for (k, (was, now)) in [(&old.name, &s.name), (&old.file, &s.file)]
            .into_iter()
            .enumerate()
        {
            match texts[k] {
                Some(t) => {
                    let t = &mut self.texts[t];
                    let dy = if t.at[1] >= (old.min[1] + old.max[1]) / 2.0 {
                        s.max[1] - old.max[1]
                    } else {
                        s.min[1] - old.min[1]
                    };
                    t.at = [t.at[0] + s.min[0] - old.min[0], t.at[1] + dy];
                    t.text = now.clone();
                }
                None if was != now && !now.trim().is_empty() => self.texts.push(SchText {
                    at: [s.min[0], s.max[1] + [120.0, 20.0][k]],
                    text: now.clone(),
                    size: 100.0,
                    color: [0, 0, 128],
                    rot: 0,
                    just: 0,
                    bold: false,
                    italic: false,
                    wrap: None,
                    part: None,
                }),
                None => {}
            }
        }
        self.links[i] = SheetLink {
            min: s.min,
            max: s.max,
            file: s.file.clone(),
            name: s.name.clone(),
        };
        let mut moves = Vec::new();
        for e in &s.entries {
            let at = s.entry_at(e);
            let (pts, text_at, rot, just) = entry_art(e.side, at);
            let slot = e.tag.and_then(|t| had.iter().position(|&h| h == t));
            let (t, arrow) = match slot {
                Some(k) => {
                    moves.push((self.tags[had[k]].at[0], at));
                    (had[k], arrows[k])
                }
                None => {
                    self.tags.push(NetTag {
                        at: vec![at],
                        text: String::new(),
                        kind: TagKind::SheetEntry,
                        graphic: None,
                        params: Vec::new(),
                    });
                    (self.tags.len() - 1, None)
                }
            };
            match arrow {
                Some(k) => self.shapes[k].geom = SchGeom::Poly(pts),
                None => {
                    let (stroke, fill) = look.unwrap_or((Some([128, 0, 0]), Some([255, 255, 128])));
                    self.shapes.push(SchShape {
                        geom: SchGeom::Poly(pts),
                        width: 0.0,
                        stroke,
                        fill,
                        dashed: false,
                        part: None,
                        wire: None,
                        tag: None,
                    });
                }
            }
            let shown = self.tags[t].graphic.map(|g| g as usize);
            let g = shown.filter(|&g| g < self.texts.len()).unwrap_or_else(|| {
                self.texts.push(text_look.clone().unwrap_or(SchText {
                    at,
                    text: String::new(),
                    size: 100.0,
                    color: [128, 0, 0],
                    rot,
                    just,
                    bold: false,
                    italic: false,
                    wrap: None,
                    part: None,
                }));
                self.texts.len() - 1
            });
            let x = &mut self.texts[g];
            (x.at, x.rot, x.just) = (text_at, rot, just);
            x.text = e.name.clone();
            let tag = &mut self.tags[t];
            tag.at = vec![at];
            tag.text = e.name.clone();
            tag.graphic = Some(g as u32);
        }
        // Entries taken out, last first.
        let mut gone: Vec<(usize, Option<usize>)> = had.into_iter().zip(arrows).collect();
        gone.retain(|(t, _)| !s.entries.iter().any(|e| e.tag == Some(*t)));
        self.drop_entries(gone);
        moves
    }

    /// Removes entries with their arrows (by shape) and names.
    fn drop_entries(&mut self, mut gone: Vec<(usize, Option<usize>)>) {
        let mut shapes: Vec<usize> = gone.iter().filter_map(|g| g.1).collect();
        shapes.sort_unstable();
        shapes.dedup();
        for k in shapes.into_iter().rev() {
            self.shapes.remove(k);
        }
        let texts: Vec<usize> = gone
            .iter()
            .filter_map(|g| self.tags[g.0].graphic.map(|x| x as usize))
            .collect();
        let keep: Vec<bool> = (0..self.texts.len()).map(|k| !texts.contains(&k)).collect();
        self.retain_texts(&keep);
        gone.sort_unstable();
        for (t, _) in gone.into_iter().rev() {
            self.delete_tag(t);
        }
    }

    /// Deletes sheet symbol `i` with its texts and entries; the sheet it
    /// stood for and the wires stay.
    pub fn delete_sheet_symbol(&mut self, i: usize) {
        let Some(l) = self.links.get(i).cloned() else {
            return;
        };
        let texts = self.symbol_texts(i);
        let entries = self.symbol_entries(i);
        let gone: Vec<(usize, Option<usize>)> = entries
            .into_iter()
            .map(|t| {
                let p = self.tags[t].at[0];
                (t, self.shapes.iter().position(|x| is_arrow(x, p)))
            })
            .collect();
        let named: Vec<bool> = (0..self.texts.len())
            .map(|k| !texts.contains(&Some(k)))
            .collect();
        self.retain_texts(&named);
        self.drop_entries(gone);
        if let Some(k) = self.shapes.iter().position(|x| is_box(x, &l)) {
            self.shapes.remove(k);
        }
        self.links.remove(i);
        self.connect();
    }

    /// `name`, or name_2, name_3... when a sheet symbol already has it: two
    /// symbols of one name would be one channel.
    pub fn free_symbol_name(&self, name: &str) -> String {
        let taken = |n: &str| {
            (self.links.iter()).any(|l| !n.is_empty() && l.name.trim().eq_ignore_ascii_case(n))
        };
        let name = name.trim();
        if !taken(name) {
            return name.to_string();
        }
        (2..)
            .map(|k| format!("{name}_{k}"))
            .find(|n| !taken(n))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sch_select::SchSel;

    /// A symbol with CLK on the left and OUT on the right, both wired, a
    /// second symbol of the same file, and a note.
    fn sheet() -> Sheet {
        let mut s = Sheet::default();
        let d = &mut s.drawing;
        d.size = [11000.0, 8500.0];
        let mut a = SheetSymbol {
            min: [2000.0, 3000.0],
            max: [3000.0, 4000.0],
            name: "CH1".into(),
            file: "Amp.SchDoc".into(),
            entries: Vec::new(),
        };
        a.add_entry("CLK", 0);
        a.add_entry("OUT", 1);
        d.add_sheet_symbol(&a);
        let mut b = a.moved(Xf::Shift([0.0, -2000.0]));
        b.name = "CH2".into();
        d.add_sheet_symbol(&b);
        d.add_wire(vec![[1500.0, 3900.0], [2000.0, 3900.0]]);
        d.add_wire(vec![[3000.0, 3900.0], [3500.0, 3900.0]]);
        d.add_free_text([5000.0, 5000.0], "note");
        d.connect();
        s
    }

    fn whole(d: &Drawing) -> [usize; 4] {
        [
            d.links.len(),
            d.tags.len(),
            d.shapes.iter().filter(|s| free(s)).count(),
            d.texts.len(),
        ]
    }

    #[test]
    fn a_symbol_is_one_thing_to_pick() {
        let d = sheet().drawing;
        assert_eq!(whole(&d), [2, 4, 6, 9]);
        let all = d.select_all();
        assert_eq!(all.links, [0, 1]);
        assert!(all.shapes.is_empty() && all.tags.is_empty());
        assert_eq!(all.texts.len(), 1);
        let one = d.select_box([1900.0, 2900.0], [3100.0, 4300.0], false);
        assert_eq!((one.links.as_slice(), one.len()), (&[0][..], 1));
    }

    #[test]
    fn moving_takes_entries_texts_and_wires_along() {
        let mut d = sheet().drawing;
        let sel = SchSel {
            links: vec![0],
            ..Default::default()
        };
        d.xf_sel(&sel, Xf::Shift([200.0, 100.0]));
        let s = d.sheet_symbol(0).unwrap();
        assert_eq!((s.min, s.max), ([2200.0, 3100.0], [3200.0, 4100.0]));
        assert_eq!(s.entries.len(), 2);
        assert_eq!(d.wires[0].last(), Some(&[2200.0, 4000.0]));
        assert_eq!(d.wires[0].first(), Some(&[1500.0, 3900.0]));
        assert_eq!(d.symbol_shapes(0).len(), 3);
        assert!(d.symbol_texts(0).iter().all(Option::is_some));
        assert_eq!(whole(&d), [2, 4, 6, 9]);
        // Its nets are still what they were.
        assert!(d.nets.iter().any(|n| n.tags == [0] && n.wires == [0]));
        // Mirrored, the entries swap sides.
        d.xf_sel(&sel, Xf::MirrorX(2700.0));
        let s = d.sheet_symbol(0).unwrap();
        assert_eq!((s.entries[0].side, s.entries[1].side), (1, 0));
        assert_eq!(d.symbol_shapes(0).len(), 3);
        // The other one never moved.
        assert_eq!(d.sheet_symbol(1).unwrap().min, [2000.0, 1000.0]);
    }

    #[test]
    fn a_turn_keeps_it_upright_and_on_the_grid() {
        let mut d = sheet().drawing;
        let sel = SchSel {
            links: vec![0],
            ..Default::default()
        };
        for _ in 0..4 {
            let c = d.sel_centre(&sel).unwrap();
            d.xf_sel(&sel, Xf::Turn(c));
            let s = d.sheet_symbol(0).unwrap();
            assert_eq!([s.edge(2), s.edge(0)], [1000.0, 1000.0]);
            assert_eq!(s.min[0] % 50.0, 0.0);
            assert_eq!(s.entries.len(), 2);
        }
    }

    #[test]
    fn editing_entries() {
        let mut d = sheet().drawing;
        let mut s = d.sheet_symbol(0).unwrap();
        s.name = "FRONT".into();
        s.entries.remove(0);
        s.entries[0].dist = 300.0;
        s.entries[0].name = "OUTP".into();
        for n in ["A", "B"] {
            s.add_entry(n, 1);
        }
        d.set_sheet_symbol(0, &s);
        let s = d.sheet_symbol(0).unwrap();
        let mut got: Vec<_> = (s.entries.iter())
            .map(|e| (e.name.as_str(), e.side, e.dist))
            .collect();
        got.sort_by(|a, b| a.0.cmp(b.0));
        assert_eq!(got, [("A", 1, 100.0), ("B", 1, 200.0), ("OUTP", 1, 300.0)]);
        // OUT's wire followed it down.
        assert_eq!(d.wires[1].first(), Some(&[3000.0, 3700.0]));
        assert_eq!(whole(&d), [2, 5, 7, 10]);
        let t = d.symbol_texts(0)[0].unwrap();
        assert_eq!(d.texts[t].text, "FRONT");
        for t in &d.tags {
            assert_eq!(d.texts[t.graphic.unwrap() as usize].text, t.text);
        }
    }

    #[test]
    fn delete_copy_and_paste() {
        let mut s = sheet();
        let sel = SchSel {
            links: vec![0],
            ..Default::default()
        };
        let clip = s.clip(&sel);
        assert_eq!(whole(&clip.drawing), [1, 2, 3, 4]);
        s.drawing.delete_sel(&sel);
        assert_eq!(whole(&s.drawing), [1, 2, 3, 5]);
        assert_eq!(s.drawing.wires.len(), 2);
        let got = s.paste_clip(&clip, [4000.0, 0.0], &Default::default());
        assert_eq!((got.links.as_slice(), got.len()), (&[1][..], 1));
        assert_eq!(whole(&s.drawing), [2, 4, 6, 9]);
        // Pasted again it takes a name of its own.
        s.paste_clip(&clip, [6000.0, 0.0], &Default::default());
        assert_eq!(s.drawing.links[2].name, "CH1_2");
        let t = s.drawing.symbol_texts(2)[0].unwrap();
        assert_eq!(s.drawing.texts[t].text, "CH1_2");
    }

    #[test]
    fn a_full_edge_grows_the_box() {
        let mut s = SheetSymbol {
            max: [500.0, 300.0],
            ..Default::default()
        };
        (0..5).for_each(|k| s.add_entry(&format!("N{k}"), 0));
        assert_eq!(s.min[1], -300.0);
        assert_eq!(s.max, [500.0, 300.0]);
    }
}
