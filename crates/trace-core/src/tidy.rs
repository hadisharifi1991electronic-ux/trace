//! A start mesh put in order: cells far thinner than they are long, left by
//! lines drawn through the whole model for one small part, are merged away.
//!
//! Nodes go one at a time, each into a neighbour or to a better place among
//! them, and only where every region (a metal, a dielectric, the air) keeps
//! its volume and every cell its orientation: a surface node then can only
//! slide in its own plane, one on an edge only along it, a corner not at all.

use crate::fem3d::{Mesh, Model};

type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn long(a: P, b: P) -> f64 {
    let d = sub(a, b);
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// Six times the volume, signed.
fn volume(p: [P; 4]) -> f64 {
    let [a, b, c] = [1, 2, 3].map(|i| sub(p[i], p[0]));
    a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
        + a[2] * (b[0] * c[1] - b[1] * c[0])
}

/// 1 for the regular tetrahedron, 0 for a flat one.
fn quality(p: [P; 4]) -> f64 {
    let mut s = 0.0;
    for i in 1..4 {
        for j in 0..i {
            s += long(p[i], p[j]).powi(2);
        }
    }
    (2.0f64).sqrt() * volume(p).abs() / (s / 6.0).powf(1.5)
}

/// The mesh's qualities, worst first.
pub fn qualities(mesh: &Mesh) -> Vec<f64> {
    let mut v: Vec<f64> = (mesh.tets.iter())
        .map(|t| quality(t.map(|i| mesh.nodes[i as usize])))
        .collect();
    v.sort_by(f64::total_cmp);
    v
}

/// Cells given up for others, and the worst quality of those.
type Swap = (f64, Vec<u32>, Vec<[u32; 4]>);

struct Work<'a> {
    nodes: Vec<P>,
    tets: Vec<[u32; 4]>,
    gone: Vec<bool>,
    label: Vec<u32>,
    /// The cells at each node.
    at: Vec<Vec<u32>>,
    what: &'a dyn Fn(P) -> u32,
}

impl Work<'_> {
    fn points(&self, t: u32) -> [P; 4] {
        self.tets[t as usize].map(|i| self.nodes[i as usize])
    }

    fn least(&self, a: u32) -> f64 {
        (self.at[a as usize].iter())
            .map(|t| quality(self.points(*t)))
            .fold(f64::MAX, f64::min)
    }

    fn around(&self, a: u32) -> Vec<u32> {
        let mut v: Vec<u32> = (self.at[a as usize].iter())
            .flat_map(|t| self.tets[*t as usize])
            .filter(|i| *i != a)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Node `a` put at `to`, the cells it shares with `into` gone: the worst
    /// quality after it and the longest edge, if it may be.
    fn moved(&self, a: u32, to: P, into: Option<u32>, floor: f64) -> Option<(f64, f64)> {
        let (mut least, mut most) = (f64::MAX, 0.0f64);
        // Each region's volume, before less after.
        let mut left: Vec<(u32, f64, f64)> = Vec::new();
        for t in &self.at[a as usize] {
            let p = self.points(*t);
            let of = self.tets[*t as usize];
            let old = volume(p);
            let l = self.label[*t as usize];
            let i = left.iter().position(|v| v.0 == l).unwrap_or_else(|| {
                left.push((l, 0.0, 0.0));
                left.len() - 1
            });
            left[i].1 += old.abs();
            left[i].2 += old.abs();
            if into.is_some_and(|b| of.contains(&b)) {
                continue;
            }
            let q = [0, 1, 2, 3].map(|i| if of[i] == a { to } else { p[i] });
            let new = volume(q);
            if new * old <= 0.0 {
                return None;
            }
            left[i].1 -= new.abs();
            let w = quality(q);
            if w <= floor {
                return None;
            }
            least = least.min(w);
            for i in 0..4 {
                if of[i] != a {
                    most = most.max(long(to, p[i]));
                }
            }
        }
        if left.iter().any(|(_, d, all)| d.abs() > 1e-9 * all) {
            return None;
        }
        // (As many cubic millimetres can still be others.)
        if left.len() > 1 {
            for t in &self.at[a as usize] {
                let of = self.tets[*t as usize];
                if into.is_some_and(|b| of.contains(&b)) {
                    continue;
                }
                let p = self.points(*t);
                let q = [0, 1, 2, 3].map(|i| if of[i] == a { to } else { p[i] });
                let c = [0, 1, 2].map(|k| q.iter().map(|p| p[k]).sum::<f64>() / 4.0);
                if (self.what)(c) != self.label[*t as usize] {
                    return None;
                }
            }
        }
        (least < f64::MAX).then_some((least, most))
    }

    fn merge(&mut self, a: u32, b: u32) {
        for t in std::mem::take(&mut self.at[a as usize]) {
            let of = self.tets[t as usize];
            if of.contains(&b) {
                self.gone[t as usize] = true;
                for i in of {
                    if i != a {
                        self.at[i as usize].retain(|v| *v != t);
                    }
                }
            } else {
                self.tets[t as usize] = of.map(|i| if i == a { b } else { i });
                self.at[b as usize].push(t);
            }
        }
    }
}

impl Work<'_> {
    fn put(&mut self, of: [u32; 4], label: u32) {
        let k = self.tets.len() as u32;
        self.tets.push(of);
        self.gone.push(false);
        self.label.push(label);
        for i in of {
            self.at[i as usize].push(k);
        }
    }

    fn take(&mut self, t: u32) {
        self.gone[t as usize] = true;
        for i in self.tets[t as usize] {
            self.at[i as usize].retain(|v| *v != t);
        }
    }

    /// The cells `old` of one region given up for `new` ones in the same
    /// room: where they fill it, and the worst is better than it was.
    fn better(&self, old: &[u32], new: &[[u32; 4]], floor: f64) -> Option<f64> {
        let v = |t: &[u32; 4]| volume(t.map(|i| self.nodes[i as usize]));
        let all: f64 = old.iter().map(|t| v(&self.tets[*t as usize]).abs()).sum();
        let sum: f64 = new.iter().map(|t| v(t).abs()).sum();
        if (sum - all).abs() > 1e-9 * all {
            return None;
        }
        let q = (new.iter())
            .map(|t| quality(t.map(|i| self.nodes[i as usize])))
            .fold(f64::MAX, f64::min);
        (q > floor).then_some(q)
    }

    /// The cells round an edge cut another way, or the face between two
    /// given up for an edge: as long as the worst gets better.
    fn swap(&mut self, held: &[bool]) -> usize {
        let mut done = 0;
        for t in 0..self.tets.len() as u32 {
            if self.gone[t as usize] {
                continue;
            }
            let was = quality(self.points(t));
            if was > 0.35 {
                continue;
            }
            let of = self.tets[t as usize];
            if of.iter().any(|i| held[*i as usize]) {
                continue;
            }
            let label = self.label[t as usize];
            let mut best: Option<Swap> = None;
            let floor = |b: &Option<Swap>| b.as_ref().map_or(0.0, |v| v.0);
            for i in 1..4 {
                for j in 0..i {
                    let Some((cells, ring)) = self.ring(of[i], of[j], label) else {
                        continue;
                    };
                    let old = (cells.iter())
                        .map(|t| quality(self.points(*t)))
                        .fold(f64::MAX, f64::min);
                    let m = ring.len();
                    for from in 0..if m == 3 { 1 } else { m } {
                        let at = |k: usize| ring[(from + k) % m];
                        let mut new = Vec::with_capacity(2 * m);
                        for k in 1..m - 1 {
                            new.push([at(0), at(k), at(k + 1), of[i]]);
                            new.push([at(0), at(k), at(k + 1), of[j]]);
                        }
                        let over = (1.02 * old).max(floor(&best));
                        if let Some(q) = self.better(&cells, &new, over) {
                            best = Some((q, cells.clone(), new));
                        }
                    }
                }
            }
            for i in 0..4 {
                let face = [0, 1, 2, 3].map(|k| of[k]);
                let face: Vec<u32> = face.into_iter().filter(|v| *v != of[i]).collect();
                let over = (self.at[face[0] as usize].iter())
                    .copied()
                    .find(|k| *k != t && face.iter().all(|v| self.tets[*k as usize].contains(v)));
                let Some(o) = over.filter(|o| self.label[*o as usize] == label) else {
                    continue;
                };
                let Some(far) = (self.tets[o as usize].into_iter()).find(|v| !face.contains(v))
                else {
                    continue;
                };
                let old = was.min(quality(self.points(o)));
                let new = [[0, 1], [1, 2], [2, 0]].map(|[a, b]| [face[a], face[b], of[i], far]);
                if let Some(q) = self.better(&[t, o], &new, (1.02 * old).max(floor(&best))) {
                    best = Some((q, vec![t, o], new.to_vec()));
                }
            }
            if let Some((_, old, new)) = best {
                for t in old {
                    self.take(t);
                }
                for t in new {
                    self.put(t, label);
                }
                done += 1;
            }
        }
        done
    }

    /// The cells about the edge from `a` to `b` and the nodes round it in
    /// order: none on a surface, between regions, or of more than seven.
    fn ring(&self, a: u32, b: u32, label: u32) -> Option<(Vec<u32>, Vec<u32>)> {
        let cells: Vec<u32> = (self.at[a as usize].iter().copied())
            .filter(|t| self.tets[*t as usize].contains(&b))
            .collect();
        if !(3..=7).contains(&cells.len()) || cells.iter().any(|t| self.label[*t as usize] != label)
        {
            return None;
        }
        let mut sides: Vec<[u32; 2]> = (cells.iter())
            .map(|t| {
                let mut v = (self.tets[*t as usize].into_iter()).filter(|i| *i != a && *i != b);
                [v.next().unwrap_or(a), v.next().unwrap_or(a)]
            })
            .collect();
        let [first, mut last] = sides.pop()?;
        let mut ring = vec![first];
        while last != first {
            ring.push(last);
            let k = sides.iter().position(|s| s.contains(&last))?;
            let s = sides.swap_remove(k);
            last = if s[0] == last { s[1] } else { s[0] };
        }
        (sides.is_empty() && ring.len() >= 3).then_some((cells, ring))
    }
}

/// Thin cells merged and the rest evened out, towards edges as long as `size`
/// says at each place. Nodes that `keep` holds stay as they are (a port's).
pub fn tidy(model: &Model, mesh: &mut Mesh, size: &dyn Fn(P) -> f64, keep: &dyn Fn(P) -> bool) {
    let what = |p: P| -> u32 {
        // The last solid there wins; 0 is the air.
        let (e, pec) = model.at(p);
        match pec {
            Some(n) => 1 << 31 | n,
            None => ((e.re * 1e4).round() as u32) ^ ((e.im.abs() * 1e4).round() as u32) << 12,
        }
    };
    let n = mesh.nodes.len();
    let mut w = Work {
        nodes: std::mem::take(&mut mesh.nodes),
        gone: vec![false; mesh.tets.len()],
        label: Vec::new(),
        at: vec![Vec::new(); n],
        tets: std::mem::take(&mut mesh.tets),
        what: &what,
    };
    for (k, t) in w.tets.iter().enumerate() {
        let c = [0, 1, 2].map(|k| t.iter().map(|i| w.nodes[*i as usize][k]).sum::<f64>() / 4.0);
        w.label.push(what(c));
        for i in t {
            w.at[*i as usize].push(k as u32);
        }
    }
    let held: Vec<bool> = w.nodes.iter().map(|p| keep(*p)).collect();
    for round in 0..14 {
        let mut changed = 0;
        for a in 0..n as u32 {
            if held[a as usize] || w.at[a as usize].is_empty() {
                continue;
            }
            let here = w.nodes[a as usize];
            let now = w.least(a);
            let want = size(here);
            // Into the neighbour that leaves the best cells: where that is
            // better than it is, or the edge is far shorter than wanted and
            // what is left is good.
            let mut best: Option<(f64, u32)> = None;
            for b in w.around(a) {
                let to = w.nodes[b as usize];
                let l = long(here, to);
                if l > want || (now > 0.25 && l > 0.5 * want) {
                    continue;
                }
                let floor = best.map_or(0.0, |v| v.0);
                if let Some((q, most)) = w.moved(a, to, Some(b), floor) {
                    let fits = most <= 1.5 * want;
                    if fits && (q > now || (q > 0.15 && l < 0.5 * want)) {
                        best = Some((q, b));
                    }
                }
            }
            if let Some((_, b)) = best {
                w.merge(a, b);
                changed += 1;
                continue;
            }
            // Or to a better place.
            if round == 0 || now > 0.5 {
                continue;
            }
            let near = w.around(a);
            let mid = |of: &[u32]| -> P {
                [0, 1, 2].map(|k| {
                    of.iter().map(|i| w.nodes[*i as usize][k]).sum::<f64>() / of.len().max(1) as f64
                })
            };
            let mut goals = vec![mid(&near)];
            // On a plane: among those on it.
            for (k, flat) in here.iter().enumerate() {
                let of: Vec<u32> = (near.iter().copied())
                    .filter(|i| (w.nodes[*i as usize][k] - flat).abs() < 1e-9)
                    .collect();
                if of.len() > 2 {
                    goals.push(mid(&of));
                }
            }
            let mut best: Option<(f64, P)> = None;
            for g in goals {
                for s in [1.0, 0.5, 0.25] {
                    let to = [0, 1, 2].map(|k| here[k] + s * (g[k] - here[k]));
                    let floor = best.map_or(now * 1.02, |v| v.0);
                    if let Some((q, _)) = w.moved(a, to, None, floor) {
                        best = Some((q, to));
                    }
                }
            }
            if let Some((_, to)) = best {
                w.nodes[a as usize] = to;
                changed += 1;
            }
        }
        changed += w.swap(&held);
        if changed * 500 < n {
            break;
        }
    }
    if std::env::var_os("TRACE_FEM_MESH").is_some() {
        let mut v: Vec<f64> = (0..w.tets.len())
            .filter(|t| !w.gone[*t] && w.label[*t] >> 31 == 0)
            .map(|t| quality(w.points(t as u32)))
            .collect();
        v.sort_by(f64::total_cmp);
        let at = |s: f64| v[((v.len() - 1) as f64 * s) as usize];
        eprintln!(
            "  tidied: {} cells outside the metal, quality {:.4} at worst, {:.3} at 1 %, {:.3} at 10 %, {:.3} half way",
            v.len(),
            at(0.0),
            at(0.01),
            at(0.1),
            at(0.5)
        );
    }
    // Only what is used, by new numbers.
    let mut id = vec![u32::MAX; n];
    for (t, gone) in w.tets.iter().zip(&w.gone) {
        if *gone {
            continue;
        }
        mesh.tets.push(t.map(|i| {
            if id[i as usize] == u32::MAX {
                id[i as usize] = mesh.nodes.len() as u32;
                mesh.nodes.push(w.nodes[i as usize]);
            }
            id[i as usize]
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fem3d::{Fill, Shape, Solid, Wall};

    /// A box of cells with a few lines far too close, a metal bar through it:
    /// the thin cells go, the bar and the box keep their volumes.
    #[test]
    fn thin_cells_go_and_regions_stay() {
        let line = |fine: bool| -> Vec<f64> {
            let mut v: Vec<f64> = (0..=8).map(f64::from).collect();
            if fine {
                v.extend([4.02, 4.05]);
            }
            v.sort_by(f64::total_cmp);
            v
        };
        let (x, y, z) = (line(true), line(true), line(false));
        let id = |i: usize, j: usize, k: usize| ((k * y.len() + j) * x.len() + i) as u32;
        let mut mesh = Mesh::default();
        for c in &z {
            for b in &y {
                for a in &x {
                    mesh.nodes.push([*a, *b, *c]);
                }
            }
        }
        for k in 0..z.len() - 1 {
            for j in 0..y.len() - 1 {
                for i in 0..x.len() - 1 {
                    for o in [
                        [0, 1, 2],
                        [0, 2, 1],
                        [1, 0, 2],
                        [1, 2, 0],
                        [2, 0, 1],
                        [2, 1, 0],
                    ] {
                        let mut at = [i, j, k];
                        let mut t = [id(i, j, k); 4];
                        for (n, a) in o.into_iter().enumerate() {
                            at[a] += 1;
                            t[n + 1] = id(at[0], at[1], at[2]);
                        }
                        mesh.tets.push(t);
                    }
                }
            }
        }
        let bar = Solid {
            shape: Shape::Box {
                lo: [2.0, 2.0, 0.0],
                hi: [3.0, 3.0, 8.0],
            },
            fill: Fill::Pec { net: 1 },
        };
        let model = Model {
            spec_ghz: None,
            lo: [0.0; 3],
            hi: [8.0; 3],
            walls: [Wall::Radiation; 6],
            er: 1.0,
            solids: vec![bar],
            sheets: Vec::new(),
            ports: Vec::new(),
            copper: None,
            lumped: Vec::new(),
        };
        let of = |m: &Mesh| {
            let mut v = [0.0; 2];
            for t in &m.tets {
                let p = t.map(|i| m.nodes[i as usize]);
                let c = [0, 1, 2].map(|k| p.iter().map(|p| p[k]).sum::<f64>() / 4.0);
                v[model.at(c).1.is_some() as usize] += volume(p).abs() / 6.0;
            }
            v
        };
        let (before, q) = (of(&mesh), qualities(&mesh)[0]);
        let n = mesh.tets.len();
        tidy(&model, &mut mesh, &|_| 1.5, &|p| p == [8.0; 3]);
        let after = of(&mesh);
        for (a, b) in before.iter().zip(&after) {
            assert!((a - b).abs() < 1e-9, "{before:?} {after:?}");
        }
        assert!((after[1] - 8.0).abs() < 1e-9);
        let least = qualities(&mesh)[0];
        assert!(q < 0.03 && least > 0.1, "{q} then {least}");
        assert!(mesh.tets.len() < n * 3 / 4);
        assert!(mesh.nodes.contains(&[8.0; 3]));
        // Every face is one cell's (outside) or two's.
        let mut faces: std::collections::HashMap<[u32; 3], usize> = Default::default();
        for t in &mesh.tets {
            for i in 0..4 {
                let mut f: Vec<u32> = (0..4).filter(|k| *k != i).map(|k| t[k]).collect();
                f.sort_unstable();
                *faces.entry([f[0], f[1], f[2]]).or_default() += 1;
            }
        }
        assert!(faces.values().all(|n| *n <= 2));
        for (f, _) in faces.iter().filter(|v| *v.1 == 1) {
            let p = f.map(|i| mesh.nodes[i as usize]);
            assert!((0..3).any(|a| [0.0, 8.0].iter().any(|b| p.iter().all(|p| p[a] == *b))));
        }
    }
}
