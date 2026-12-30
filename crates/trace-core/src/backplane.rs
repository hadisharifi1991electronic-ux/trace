//! A right-angle backplane header (`trace fem backplane key=value`), for the
//! 3D FEM: Samtec's EBTM-4-xx-2.0-x-RA, ExaMAX with four pairs a column.
//!
//! What is the maker's: the contacts (footprint, print, STEP model), the
//! board's holes, and the way the ground leads go through a wafer: level to
//! 5.45 mm behind the mating face, down at 37 degrees, then upright into
//! their tails. The STEP model is solid inside, but the windows in its outer
//! wafer lie over the ground leads (13.35, 9.75 and 6.15 mm over the board).
//! From the return loss Samtec publishes for a mated pair (High-Speed
//! Board-to-Board Design Guide, 100 and 85 ohm): 87.7 ohm in all four rows,
//! and 85, 108, 132 and 152 ps, some 22.3 ps a row. A row is 5.4 mm longer
//! than the one inside it, so a wave goes as in a permittivity of 1.55: the
//! leads are mostly in air. `er` is that mixture of air and plastic.
//!
//! What is not the maker's: the signals' width in a wafer and the distance
//! to its shield. One of them is free once the other is set by the 87.7 ohm.
//! The wafer's shield stands behind its leads, joined to every ground lead
//! all along ("embossed ground plane"). The lowest contact of an even column
//! and the second of an odd one are grounds whose way over the board's edge
//! is not known: here their two ends join the shield, not one another.
//!
//! A port is at the board's surface and at the contact's tip, each from the
//! signal to a ground plane there; the vias and the mating half are not in
//! it. Axes: x across the columns, y back from the mating face of the body,
//! z over the board. mm; the leads are smooth copper.

use crate::fem3d::{
    c64, Copper, Fill, Lumped, Mesh, Model, Setup, Shape, Sheet, Solid, Solution, Wall,
};
use crate::pinfield::Seen;

#[derive(Clone, Debug, PartialEq)]
pub struct Backplane {
    /// How many columns, and the first one's number (odd: A is a signal).
    pub cols: f64,
    pub first: f64,
    /// A signal's width in a wafer, and its shield's distance.
    pub w: f64,
    pub d: f64,
    /// Lead and shield, thick.
    pub t: f64,
    /// In the wafer, and among the contacts.
    pub er: f64,
    pub tand: f64,
    pub er_c: f64,
    /// Cells along the slope.
    pub cells: f64,
    /// Cells across a lead and across a gap.
    pub across: f64,
    /// Rows kept, from A: 14, or the first few.
    pub rows: f64,
}

/// Columns, rows in the footprint; the first row's tail behind the face.
const PITCH: f64 = 2.0;
const ROW: f64 = 1.2;
const TAIL: f64 = 3.9;
/// The contacts reach this far out, to a port and its plane.
const TIP: f64 = 3.7;
const FACE: f64 = 3.9;
/// How much the slope falls a mm, and where a level lead's middle meets it:
/// its height and this.
const FALL: f64 = 0.757;
const BEND: f64 = 4.126;
/// A tail ends in its port this high.
const PORT: f64 = 0.1;

/// A lead: what it is, its contact's height and its tail's place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lead {
    pub row: usize,
    pub ground: bool,
    pub h: f64,
    pub s: f64,
}

/// Row A to N of an odd or an even column, as the footprint has them.
pub fn leads(odd: bool) -> Vec<Lead> {
    // Up from C of an odd column, and from B of an even one: S, S, G.
    const UP: [f64; 3] = [0.0, 1.0, 2.3];
    (0..14)
        .map(|row| {
            let (i, h, s) = if odd {
                (row + 1, 1.25 - 3.6, TAIL)
            } else {
                (row + 2, 0.25 - 3.6, TAIL + 0.2)
            };
            Lead {
                row,
                ground: i % 3 == 2,
                h: h + 3.6 * (i / 3) as f64 + UP[i % 3],
                s: s + ROW * row as f64,
            }
        })
        .collect()
}

/// One line of the mesh from the contacts to the board: its height at the
/// contacts, over the board's edge, the slope's, and its place at the tails.
#[derive(Clone, Copy, Debug)]
struct Way {
    h: f64,
    over: f64,
    c: f64,
    s: f64,
}

impl Way {
    fn mid(a: Way, b: Way, t: f64) -> Way {
        let m = |a: f64, b: f64| a + (b - a) * t;
        Way {
            h: m(a.h, b.h),
            over: m(a.over, b.over),
            c: m(a.c, b.c),
            s: m(a.s, b.s),
        }
    }

    /// Its corners (y, z), contact's tip to the board.
    fn corners(&self) -> [[f64; 2]; 8] {
        [
            [-FACE, self.h],
            [-TIP, self.h],
            [0.0, self.h],
            [0.3, self.h],
            [2.0, self.over],
            [(self.c - self.over) / FALL, self.over],
            [self.s, self.c - FALL * self.s],
            [self.s, PORT],
        ]
    }

    /// The same with the cells' corners between, and on the board.
    fn points(&self, cells: usize) -> Vec<[f64; 2]> {
        let n = [1, 3, 1, 2, 3, cells, 2];
        let c = self.corners();
        let mut v = Vec::new();
        for (k, n) in n.iter().enumerate() {
            for i in 0..*n {
                let t = i as f64 / *n as f64;
                v.push([0, 1].map(|a| c[k][a] + (c[k + 1][a] - c[k][a]) * t));
            }
        }
        v.push(c[7]);
        v.push([self.s, 0.0]);
        v
    }
}

impl Default for Backplane {
    fn default() -> Self {
        Backplane {
            cols: 1.0,
            first: 1.0,
            w: 0.48,
            d: 0.3,
            t: 0.2,
            er: 1.55,
            tand: 0.002,
            er_c: 1.6,
            cells: 6.0,
            across: 2.0,
            rows: 14.0,
        }
    }
}

/// A port: its column (from 1), its row (from 0), and at the contact's tip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct End {
    pub col: usize,
    pub row: usize,
    pub tip: bool,
}

impl End {
    pub fn name(&self) -> String {
        let end = if self.tip { "contact" } else { "board" };
        format!("{}{} {end}", (b'A' + self.row as u8) as char, self.col)
    }
}

impl Backplane {
    pub const KEYS: [&'static str; 11] = [
        "cols", "first", "w", "d", "t", "er", "tand", "er_c", "cells", "across", "rows",
    ];

    pub fn set(&mut self, k: &str, v: f64) -> bool {
        *match k {
            "cols" => &mut self.cols,
            "first" => &mut self.first,
            "w" => &mut self.w,
            "d" => &mut self.d,
            "t" => &mut self.t,
            "er" => &mut self.er,
            "tand" => &mut self.tand,
            "er_c" => &mut self.er_c,
            "cells" => &mut self.cells,
            "across" => &mut self.across,
            "rows" => &mut self.rows,
            _ => return false,
        } = v;
        true
    }

    fn check(&self) -> Result<(), String> {
        let ok = |n: &str, v: f64, lo: f64, hi: f64| {
            if (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(format!("{n}={v}: {lo} to {hi}"))
            }
        };
        ok("cols", self.cols, 1.0, 10.0)?;
        ok("first", self.first, 1.0, 10.0)?;
        ok("w", self.w, 0.3, 0.7)?;
        ok("t", self.t, 0.05, 0.3)?;
        ok("d", self.d, 0.1, PITCH - 3.0 * self.t)?;
        ok("er", self.er, 1.0, 6.0)?;
        ok("er_c", self.er_c, 1.0, 6.0)?;
        ok("cells", self.cells, 1.0, 40.0)?;
        ok("across", self.across, 1.0, 8.0)?;
        ok("rows", self.rows, 4.0, 14.0)
    }

    pub(crate) fn columns(&self) -> Vec<(usize, f64)> {
        (0..self.cols as usize)
            .map(|i| (self.first as usize + i, i as f64 * PITCH))
            .collect()
    }

    pub(crate) fn rows(&self, col: usize) -> Vec<Lead> {
        let mut v = leads(col % 2 == 1);
        v.truncate(self.rows as usize);
        v
    }

    pub fn ports(&self) -> Vec<End> {
        let mut v = Vec::new();
        for (col, _) in self.columns() {
            for l in self.rows(col).iter().filter(|l| !l.ground) {
                for tip in [false, true] {
                    v.push(End {
                        col,
                        row: l.row,
                        tip,
                    });
                }
            }
        }
        v
    }

    /// The pairs: name (CD1), column and first row.
    pub fn pairs(&self) -> Vec<(String, usize, usize)> {
        let mut v = Vec::new();
        for (col, _) in self.columns() {
            for w in self.rows(col).windows(2) {
                if !w[0].ground && !w[1].ground {
                    let c = |r: usize| (b'A' + r as u8) as char;
                    v.push((
                        format!("{}{}{col}", c(w[0].row), c(w[1].row)),
                        col,
                        w[0].row,
                    ));
                }
            }
        }
        v
    }

    /// How long each signal contact of a solved piece takes from the board
    /// to its tip, ps, as a leg of its pair: the two legs differ.
    pub fn delays(&self, sol: &Solution) -> Result<Vec<(String, f64)>, String> {
        let ports = self.ports();
        let n = ports.len();
        if n != sol.n() {
            return Err("the solution is of another connector".into());
        }
        let mut out = Vec::new();
        for (_, col, row) in self.pairs() {
            let at = |row: usize, tip: bool| {
                let p = |p: &End| p.col == col && p.row == row && p.tip == tip;
                ports.iter().position(p).ok_or("a contact without its port")
            };
            let from = [at(row, false)?, at(row + 1, false)?];
            for (leg, sign) in [(0, 1.0), (1, -1.0)] {
                let to = at(row + leg, true)?;
                // Up to 8 GHz: the slope of the phase, weighted by f.
                let (mut turned, mut last) = (0.0, 0.0f64);
                let (mut a, mut b) = (0.0, 0.0);
                for (f, s) in sol.f.iter().zip(&sol.s) {
                    if *f <= 0.0 || (*f > 8.0 && b > 0.0) {
                        continue;
                    }
                    let v = (s[to * n + from[0]] - s[to * n + from[1]]) * sign;
                    let p = v.im.atan2(v.re);
                    let turn = 2.0 * std::f64::consts::PI;
                    turned += (p - last) - turn * ((p - last) / turn).round();
                    last = p;
                    a -= turned * f;
                    b += f * f;
                }
                let c = (b'A' + (row + leg) as u8) as char;
                let ps = a / b.max(1e-12) / (2.0 * std::f64::consts::PI) * 1e3;
                out.push((format!("{c}{col}"), ps));
            }
        }
        Ok(out)
    }

    /// The pair nearest the middle: of them all it hears the most.
    pub fn middle(&self) -> String {
        let p = self.pairs();
        let col = self.first as usize + self.cols as usize / 2;
        let v: Vec<_> = p.iter().filter(|p| p.1 == col).collect();
        v[v.len() / 2].0.clone()
    }

    /// What a pair sends back and passes on, board to contact, and what the
    /// other pairs hear of it: near at the board, far at the contacts. All
    /// in 100 ohm.
    pub fn seen(&self, sol: &Solution, pair: &str) -> Result<Seen, String> {
        let (all, ports) = (self.pairs(), self.ports());
        if ports.len() != sol.n() {
            return Err("the solution is of another connector".into());
        }
        let all: Vec<(&str, usize)> = (all.iter())
            .map(|(n, col, row)| {
                let at = |p: &End| p.col == *col && p.row == *row && !p.tip;
                (n.as_str(), ports.iter().position(at).unwrap_or(0))
            })
            .collect();
        let Some(&(_, a)) = all.iter().find(|p| p.0 == pair) else {
            let n: Vec<&str> = all.iter().map(|p| p.0).collect();
            return Err(format!("no pair {pair}: {}", n.join(" ")));
        };
        let mut v = Seen {
            f: sol.f.clone(),
            ..Seen::default()
        };
        v.heard = (all.iter().filter(|p| p.1 != a))
            .map(|p| (p.0.to_string(), Vec::new(), Vec::new()))
            .collect();
        let n = ports.len();
        for s in &sol.s {
            // (A signal's two ends are ports side by side, its partner's
            // the next two.)
            let at = |i: usize, j: usize| {
                let s = |i: usize, j: usize| s[i * n + j];
                (s(i, j) - s(i, j + 2) - s(i + 2, j) + s(i + 2, j + 2)) * 0.5
            };
            v.back.push(at(a, a));
            v.on.push(at(a + 1, a));
            v.back2.push(at(a + 1, a + 1));
            let others = all.iter().filter(|p| p.1 != a);
            for (h, (_, i)) in v.heard.iter_mut().zip(others) {
                h.1.push(at(*i, a));
                h.2.push(at(i + 1, a));
            }
        }
        // The loudest first.
        let peak = |h: &(String, Vec<c64>, Vec<c64>)| {
            (h.1.iter().chain(&h.2))
                .map(|s| s.norm())
                .fold(0.0, f64::max)
        };
        v.heard.sort_by(|a, b| peak(b).total_cmp(&peak(a)));
        Ok(v)
    }

    /// Its HFSS script: HFSS makes its own mesh.
    pub fn script(&self, ghz: f64, name: &str) -> Result<String, String> {
        let setup = Setup {
            f_adapt: ghz * 0.75,
            sweep: (1..=400).map(|k| ghz * k as f64 / 400.0).collect(),
            max_passes: 12,
            z_ref: Some(50.0),
            ..Setup::default()
        };
        let opt = crate::hfss::Options {
            name: name.into(),
            ..Default::default()
        };
        let title = format!("EBTM-4 right-angle header, {} column(s)", self.cols);
        Ok(crate::hfss::script_with(&self.model()?, &setup, &title, &opt).script)
    }

    /// The two edges of a lead.
    fn sides(&self, l: &Lead, odd: bool) -> [Way; 2] {
        let gap = 0.805 - self.w;
        let ground = (2.898 - 2.0 * self.w - 3.0 * gap) / 2.0;
        let (a, b) = if l.ground {
            (0.6, ground)
        } else {
            (0.3, self.w / 2.0)
        };
        let cos = 1.0 / (1.0 + FALL * FALL).sqrt();
        [-1.0, 1.0].map(|k| {
            let mut w = Way {
                h: l.h + k * a,
                over: l.h + k * a,
                c: l.h + BEND + k * b / cos,
                s: l.s + k * 0.36,
            };
            // The lowest two pass over the board's edge in what room there is.
            let low = match (odd, l.row) {
                (true, 0) => Some([(0.15, 0.03), (0.42, 0.15)]),
                (true, 1) => Some([(0.55, 0.15), (0.75, 0.25)]),
                (false, 0) => Some([(0.13, 0.01), (0.18, 0.03)]),
                (false, 1) => Some([(0.3, 0.12), (0.72, 0.3)]),
                _ => None,
            };
            if let Some(v) = low {
                let (over, cut) = v[usize::from(k > 0.0)];
                (w.over, w.c) = (over, over + FALL * w.s - cut);
            }
            w
        })
    }

    /// Where the lines between two edges are, closer at the edges: the field
    /// is strongest there.
    fn steps(&self) -> impl Iterator<Item = f64> {
        let n = self.across as usize;
        (1..n).map(move |i| {
            let t = i as f64 / n as f64;
            t - 0.6 * (2.0 * std::f64::consts::PI * t).sin() / (2.0 * std::f64::consts::PI)
        })
    }

    /// Every line of the mesh across a column, the leads' edges among them.
    fn ways(&self, col: usize) -> Vec<Way> {
        let odd = col % 2 == 1;
        let r = self.rows(col);
        let e: Vec<Way> = r.iter().flat_map(|l| self.sides(l, odd)).collect();
        let (a, z) = (e[0], e[e.len() - 1]);
        let first = Way {
            h: a.h - 0.5,
            over: 0.11,
            c: 0.11 + FALL * (a.s - 0.4) - 0.005,
            s: a.s - 0.4,
        };
        let last = Way {
            h: z.h + 0.6,
            over: z.over + 0.6,
            c: z.c + 0.75,
            s: z.s + 0.5,
        };
        let mut v = vec![first];
        for w in &e {
            let was = v[v.len() - 1];
            v.extend(self.steps().map(|t| Way::mid(was, *w, t)));
            v.push(*w);
        }
        v.extend(self.steps().map(|t| Way::mid(z, last, t)));
        v.push(last);
        v
    }

    /// The outline between two of those lines, from corner to corner of the
    /// way.
    fn between(a: &Way, b: &Way, from: usize, to: usize) -> Vec<[f64; 2]> {
        let (p, q) = (a.corners(), b.corners());
        let mut v: Vec<[f64; 2]> = p[from..=to].to_vec();
        v.extend(q[from..=to].iter().rev());
        // (Corners on a straight line, or on one another, are no corners.)
        v.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9);
        v
    }

    pub fn model(&self) -> Result<Model, String> {
        self.check()?;
        let cols = self.columns();
        let (t, d) = (self.t, self.d);
        let mm = |v: f64| v * 1e-3;
        let prism = |poly: Vec<[f64; 2]>, lo: f64, hi: f64, net: u32| Solid {
            shape: Shape::Prism {
                axis: 0,
                poly: poly.iter().map(|p| p.map(mm)).collect(),
                lo: mm(lo),
                hi: mm(hi),
            },
            fill: Fill::Pec { net },
        };
        let end = PITCH * self.cols;
        let (x0, x1) = (-d - t - 0.5, end - d + 0.5);
        let mut lo = [x0, -FACE, f64::MAX];
        let mut hi = [x1, f64::MIN, f64::MIN];
        for (col, _) in &cols {
            for w in self.ways(*col) {
                for p in w.points(1) {
                    (hi[1], hi[2]) = (hi[1].max(p[0]), hi[2].max(p[1]));
                    lo[2] = lo[2].min(p[1]);
                }
            }
        }
        let diel = |er: f64, y: [f64; 2]| Solid {
            shape: Shape::Box {
                lo: [x0, y[0], lo[2]].map(mm),
                hi: [x1, y[1], hi[2]].map(mm),
            },
            fill: Fill::Dielectric {
                er,
                tand: self.tand,
            },
        };
        let mut solids = vec![diel(self.er_c, [-FACE, 0.0]), diel(self.er, [0.0, hi[1]])];
        let mut lumped = Vec::new();
        // A shield behind each column, and the next one's.
        for i in 0..=cols.len() {
            let col = cols[i.min(cols.len() - 1)].0;
            let w = self.ways(col);
            let x = i as f64 * PITCH - d;
            solids.push(prism(
                Self::between(&w[0], &w[w.len() - 1], 2, 7),
                x - t,
                x,
                0,
            ));
        }
        for (col, x) in &cols {
            let odd = col % 2 == 1;
            for l in self.rows(*col) {
                let [a, b] = self.sides(&l, odd);
                let net = if l.ground {
                    0
                } else {
                    (col * 14 + l.row) as u32
                };
                if !l.ground {
                    solids.push(prism(Self::between(&a, &b, 1, 7), *x, x + t, net));
                    for tip in [false, true] {
                        let (lo, hi) = if tip {
                            ([-FACE, a.h], [-TIP, b.h])
                        } else {
                            ([a.s, 0.0], [b.s, PORT])
                        };
                        lumped.push(Lumped {
                            name: End {
                                col: *col,
                                row: l.row,
                                tip,
                            }
                            .name(),
                            axis: 0,
                            z: mm(*x),
                            lo: lo.map(mm),
                            hi: hi.map(mm),
                            dir: usize::from(!tip),
                            r: 50.0,
                            film: false,
                        });
                    }
                    continue;
                }
                // A ground is the shield's all along, and goes on to both planes.
                let broken = l.row < 2;
                let parts: &[(usize, usize)] = if broken { &[(2, 3), (6, 7)] } else { &[(2, 7)] };
                for (i, j) in parts {
                    solids.push(prism(Self::between(&a, &b, *i, *j), x - d, x + t, 0));
                }
                solids.push(prism(Self::between(&a, &b, 0, 2), *x, x + t, 0));
                let foot = vec![[a.s, 0.0], [b.s, 0.0], [b.s, PORT], [a.s, PORT]];
                solids.push(prism(foot, x - d, x + t, 0));
            }
        }
        let board = Sheet {
            axis: 2,
            at: 0.0,
            poly: [[x0, 2.4], [x1, 2.4], [x1, hi[1]], [x0, hi[1]]]
                .map(|p| p.map(mm))
                .to_vec(),
            holes: Vec::new(),
            disc: None,
            net: 0,
        };
        let r = Wall::Radiation;
        Ok(Model {
            spec_ghz: None,
            lo: lo.map(mm),
            hi: hi.map(mm),
            walls: [r, r, Wall::Pec, r, r, r],
            er: 1.0,
            solids,
            sheets: vec![board],
            ports: Vec::new(),
            copper: Some(Copper {
                rough_um: 0.0,
                sigma: crate::filter_line::COPPER,
                walls: [false; 6],
            }),
            lumped,
        })
    }

    /// The mesh, its lines along the leads. Of several columns the odd ones'
    /// and the even ones' lines differ: between two they go from one's to the
    /// other's.
    pub fn mesh(&self) -> Mesh {
        let cells = self.cells as usize;
        let cols = self.columns();
        let (t, d) = (self.t, self.d);
        let mut x = vec![-d - t - 0.5];
        for i in 0..=cols.len() {
            let a = i as f64 * PITCH - d;
            x.extend([a - t, a]);
            if i < cols.len() {
                x.extend(self.steps().map(|u| a + d * u));
                x.push(a + d);
                if self.across > 3.0 {
                    x.push(a + d + t / 2.0);
                }
                x.push(a + d + t);
                let free = PITCH - d - 2.0 * t;
                x.extend([a + d + t + free * 0.3, a + d + t + free * 0.65]);
            }
        }
        x.push(PITCH * self.cols - d + 0.5);
        let grid = |col: usize| -> Vec<Vec<[f64; 2]>> {
            self.ways(col).iter().map(|w| w.points(cells)).collect()
        };
        let g: Vec<_> = cols.iter().map(|c| grid(c.0)).collect();
        let (nq, np) = (g[0].len(), g[0][0].len());
        let y: Vec<f64> = (0..np).map(|i| i as f64).collect();
        let z: Vec<f64> = (0..nq).map(|i| i as f64).collect();
        crate::fem3d::grid_warped(&x, &y, &z, |p| {
            let (i, j) = (p[1] as usize, p[2] as usize);
            // From one lead's back to the next one's shield it changes over.
            let c = ((p[0] + d + t + 1e-9) / PITCH).floor().max(0.0) as usize;
            let c = c.min(g.len() - 1);
            let a = g[c][j][i];
            let u = p[0] - c as f64 * PITCH;
            let free = PITCH - d - 2.0 * t;
            let m = ((u - t) / free).clamp(0.0, 1.0);
            let b = g[(c + 1).min(g.len() - 1)][j][i];
            [
                p[0] * 1e-3,
                (a[0] + (b[0] - a[0]) * m) * 1e-3,
                (a[1] + (b[1] - a[1]) * m) * 1e-3,
            ]
        })
    }

    pub fn setup(&self, ghz: f64, n: usize) -> Setup {
        Setup {
            f_adapt: ghz / 2.0,
            sweep: (1..=n).map(|k| ghz * k as f64 / n as f64).collect(),
            max_passes: 1,
            max_unknowns: 1_500_000,
            z_ref: None,
            iterative: Some(false),
            // Pairs of columns resonate sharply above 16 GHz: 20 points missed it.
            interp_max: 60,
            start: Some(self.mesh()),
            ..Setup::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows as the footprint and the print have them.
    #[test]
    fn rows_are_the_prints() {
        let (o, e) = (leads(true), leads(false));
        let kinds =
            |v: &[Lead]| -> String { v.iter().map(|l| if l.ground { 'G' } else { 'S' }).collect() };
        assert_eq!(kinds(&o), "SGSSGSSGSSGSSG");
        assert_eq!(kinds(&e), "GSSGSSGSSGSSGS");
        let h = |v: &[Lead], i: usize| (v[i].h * 1e3).round() / 1e3;
        assert_eq!(
            [0, 1, 2, 3, 4, 13].map(|i| h(&o, i)),
            [-1.35, -0.05, 1.25, 2.25, 3.55, 14.35]
        );
        assert_eq!(
            [0, 1, 2, 3, 12, 13].map(|i| h(&e, i)),
            [-1.05, 0.25, 1.25, 2.55, 13.35, 14.65]
        );
        assert!((o[13].s - 19.5).abs() < 1e-9 && (e[0].s - 4.1).abs() < 1e-9);
    }

    /// One column solved: a row adds the time and the impedance Samtec's
    /// chart has (22.3 ps, 87.7 ohm), and nothing gives power out.
    #[test]
    fn a_row_adds_what_the_makers_does() {
        let b = Backplane {
            rows: 11.0,
            cells: 4.0,
            ..Default::default()
        };
        let s = Setup {
            sweep: vec![0.3],
            ..b.setup(1.0, 1)
        };
        let sol = crate::fem3d::solve(&b.model().unwrap(), &s, |_| true).unwrap();
        assert_eq!(b.middle(), "FG1");
        // Inductance and capacitance of each, from its two-port.
        let lc = |pair: &str| {
            let v = b.seen(&sol, pair).unwrap();
            let one = crate::fem3d::c64::new(1.0, 0.0);
            let (a, on, d) = (v.back[0], v.on[0], v.back2[0]);
            let ad = ((one + a) * (one - d) + on * on) / (on * 2.0);
            let b = ((one + a) * (one + d) - on * on) / (on * 2.0) * 100.0;
            let c = ((one - a) * (one - d) - on * on) / (on * 2.0) / 100.0;
            let da = ((one - a) * (one + d) + on * on) / (on * 2.0);
            let t = ((ad + da) * 0.5).re.acos() / std::f64::consts::TAU / 0.3 * 1e3;
            let z = (b / c).sqrt().re;
            assert!(v.back[0].norm_sqr() + v.on[0].norm_sqr() < 1.001);
            (z * t, t / z)
        };
        let (f, i) = (lc("FG1"), lc("IJ1"));
        let (l, c) = (i.0 - f.0, i.1 - f.1);
        let (z, t) = ((l / c).sqrt(), (l * c).sqrt());
        assert!((z - 87.7).abs() < 3.0, "{z} ohm");
        assert!((t - 22.3).abs() < 0.6, "{t} ps");
    }

    #[test]
    fn hfss_gets_the_leads() {
        let b = Backplane {
            cols: 2.0,
            ..Default::default()
        };
        let s = b.script(28.0, "ebtm").unwrap();
        // 18 signals and 3 shields, each one body.
        let bent = s.lines().filter(|l| l.starts_with("prism(")).count();
        assert!(bent > 40, "{bent}");
        assert_eq!(b.pairs().len(), 8);
    }

    /// No cell of the mesh is turned inside out, and every lead has its own.
    #[test]
    fn mesh_fits_the_leads() {
        for (first, cols) in [(1.0, 1.0), (2.0, 1.0), (1.0, 3.0)] {
            let b = Backplane {
                first,
                cols,
                ..Default::default()
            };
            let m = b.mesh();
            let vol = |t: &[u32; 4]| {
                let p = t.map(|i| m.nodes[i as usize]);
                let e = |i: usize| [0, 1, 2].map(|k| p[i][k] - p[0][k]);
                let (a, b, c) = (e(1), e(2), e(3));
                a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                    + a[2] * (b[0] * c[1] - b[1] * c[0])
            };
            // (Kuhn's six are three of either hand.)
            for (i, six) in m.tets.chunks(6).enumerate() {
                let v: Vec<f64> = six.iter().map(vol).collect();
                let hands = [1.0, -1.0, -1.0, 1.0, 1.0, -1.0];
                for (v, h) in v.iter().zip(hands) {
                    assert!(v * h > 0.0, "cell {i} of {first}, {cols}: {v}");
                }
            }
            let n = b.model().unwrap();
            assert_eq!(n.lumped.len(), 18 * cols as usize);
        }
    }
}
