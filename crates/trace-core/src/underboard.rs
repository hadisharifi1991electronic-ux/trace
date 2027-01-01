//! The board under a backplane header (`trace fem backplane under=1`): its
//! press-fit holes from the contacts' tails down to the layer the traces
//! leave on, joined to the header's own S-parameters.
//!
//! The holes are Samtec's (footprint EBTM-4-xx-2.0-x-RA): signals drilled
//! 0.45 mm with 0.70 pads, grounds 0.60 with 0.84. The board is anyone's:
//! ground on top, at the bottom and on every other layer, equal
//! dielectrics. What the vias do to one another comes from `viafield`.
//! Against the 3D solver (`against_3d`, a pair, layer 4 of 8, 1.6 mm): with
//! its stub within 1 dB of what is sent back to 16 GHz; drilled, 3D sends
//! 1 dB more back at 8 GHz, 2 at 12 and 4 at 20 (its trace has 0.06 pF more
//! at the pad). Both call the same antipad the better one.
//! A trace starts at its via's pad: its own length is not in it.

use crate::backplane::Backplane;
use crate::fdtd::ViaSetup;
use crate::fem3d::{c64, Solution};
use crate::viafield::Field;
use crate::{LayerKind, Length, StackLayer, Stackup};

const MIL: f64 = 0.0254;
/// Drills and the signals' pad, mm.
const DRILL: f64 = 0.45;
const PAD: f64 = 0.7;
const DRILL_G: f64 = 0.6;
/// Copper, mm.
const CU: f64 = 0.018;

#[derive(Clone, Debug, PartialEq)]
pub struct Under {
    /// Copper layers, and all of the board's thickness, mm.
    pub layers: f64,
    pub thick: f64,
    /// The traces' layer, from 1 on top: an even one.
    pub on: f64,
    /// What a back-drill leaves of the barrel under that layer, mm; under 0:
    /// not drilled.
    pub stub: f64,
    /// The hole in the planes, mm: across, and one for both of a pair.
    pub antipad: f64,
    pub oval: bool,
    pub er: f64,
    pub tand: f64,
}

impl Default for Under {
    fn default() -> Self {
        Under {
            layers: 12.0,
            thick: 2.4,
            on: 4.0,
            stub: -1.0,
            antipad: 1.1,
            oval: true,
            er: 3.6,
            tand: 0.006,
        }
    }
}

/// S-parameters of a board or a part, at one frequency: row by row.
type S = Vec<Vec<c64>>;

impl Under {
    pub const KEYS: [&'static str; 8] = [
        "layers", "thick", "on", "stub", "antipad", "oval", "ber", "btand",
    ];

    pub fn set(&mut self, k: &str, v: f64) -> bool {
        *match k {
            "layers" => &mut self.layers,
            "thick" => &mut self.thick,
            "on" => &mut self.on,
            "stub" => &mut self.stub,
            "antipad" => &mut self.antipad,
            "oval" => {
                self.oval = v != 0.0;
                return true;
            }
            "ber" => &mut self.er,
            "btand" => &mut self.tand,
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
        ok("layers", self.layers, 4.0, 32.0)?;
        ok("thick", self.thick, 0.8, 8.0)?;
        ok("on", self.on, 2.0, self.layers - 1.0)?;
        if self.on as usize % 2 == 1 {
            return Err(format!(
                "layer {} is a ground here: traces are on 2, 4, 6…",
                self.on
            ));
        }
        // (Wider and it meets the ground hole beside the pair.)
        ok("antipad", self.antipad, PAD + 0.1, 1.5)?;
        ok("ber", self.er, 1.5, 12.0)?;
        ok("btand", self.tand, 0.0, 0.1)?;
        if self.gap() < 0.05 {
            return Err(format!(
                "{} layers do not fit in {} mm",
                self.layers, self.thick
            ));
        }
        Ok(())
    }

    /// Dielectric between two copper layers, mm.
    fn gap(&self) -> f64 {
        (self.thick - self.layers * CU) / (self.layers - 1.0)
    }

    fn grounds(&self) -> Vec<bool> {
        let n = self.layers as usize;
        (0..n).map(|l| l % 2 == 0 || l + 1 == n).collect()
    }

    pub fn stackup(&self) -> Stackup {
        let plane = self.grounds();
        let layer = |name: String, kind, mm: f64| StackLayer {
            name,
            altium_id: None,
            kind,
            thickness: Length::from_mil(mm / MIL),
            dielectric_constant: (kind == LayerKind::Dielectric).then_some(self.er),
            loss_tangent: (kind == LayerKind::Dielectric).then_some(self.tand),
            roughness_um: None,
            material: None,
            spec_ghz: None,
            etch_factor: None,
        };
        let mut layers = Vec::new();
        for (i, p) in plane.iter().enumerate() {
            let what = if *p { "GND" } else { "Signal" };
            layers.push(layer(format!("{what} {}", i + 1), LayerKind::Copper, CU));
            if i + 1 < plane.len() {
                let n = format!("Dielectric {}", i + 1);
                layers.push(layer(n, LayerKind::Dielectric, self.gap()));
            }
        }
        Stackup { layers }
    }

    /// The last layer the barrels reach, and what hangs under the traces' one.
    fn ends(&self) -> (usize, f64) {
        let (on, last) = (self.on as usize - 1, self.layers as usize - 1);
        let step = self.gap() + CU;
        let l = if self.stub < 0.0 {
            last
        } else {
            // (To the nearest layer.)
            (on + (self.stub / step).round() as usize).min(last)
        };
        (l, (l - on) as f64 * step)
    }

    /// How much of the barrels hangs under the traces, mm.
    pub fn hangs(&self) -> f64 {
        self.ends().1
    }

    fn field(&self, of: &Backplane) -> Result<Field, String> {
        self.check()?;
        let mil = |v: f64| v / MIL;
        let mut set = ViaSetup::new(0, self.on as u8 - 1);
        set.drill = mil(DRILL);
        set.pad = mil(PAD);
        set.antipad = mil(self.antipad);
        set.antipad_oval = self.oval;
        set.pair = Some(mil(1.2));
        set.returns = 0;
        // (There is no trace on top; to find 50 ohm for one took seconds.)
        set.w_from = Some(8.0);
        set.rough_um = 0.5;
        let mut signal = Vec::new();
        let mut ground = Vec::new();
        for (col, x) in of.columns() {
            let r = of.rows(col);
            for (i, l) in r.iter().enumerate() {
                let at = [mil(x), mil(l.s)];
                if l.ground {
                    ground.push(at);
                } else {
                    let next =
                        |k: Option<usize>| k.and_then(|k| r.get(k)).is_some_and(|l| !l.ground);
                    let lone = !next(Some(i + 1)) && !next(i.checked_sub(1));
                    signal.push((at, lone));
                }
            }
        }
        let (last, _) = self.ends();
        Field::connector(
            &self.stackup(),
            &set,
            &self.grounds(),
            last,
            &signal,
            &ground,
            mil(DRILL_G) / 2.0,
        )
    }

    /// The board alone under `of`: each signal's tail, then its trace, in
    /// the order of `Backplane::ports`; 50 ohm.
    pub fn alone(&self, of: &Backplane, f: &[f64]) -> Result<Vec<S>, String> {
        use rayon::prelude::*;
        let field = self.field(of)?;
        Ok(f.par_iter().map(|f| field.single(*f)).collect())
    }

    /// The header's solution with the board under it: a signal's first port
    /// is on its trace.
    pub fn join(&self, of: &Backplane, sol: &Solution) -> Result<Solution, String> {
        use rayon::prelude::*;
        let n = of.ports().len();
        if sol.n() != n {
            return Err("the solution is of another connector".into());
        }
        let board = self.alone(of, &sol.f)?;
        let s = (sol.s.par_iter().zip(&board))
            .map(|(s, b)| joined(b, s, n))
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Solution {
            s,
            ports: (sol.ports.iter())
                .map(|p| p.replace(" board", " trace"))
                .collect(),
            ..sol.clone()
        })
    }

    /// The antipad that passes the most on, up to `ghz` and over all pairs
    /// (the mean of the power: what a stub takes counts, which what comes
    /// back does not tell), in steps of 0.05 mm; and what each one passed on
    /// in the mean, dB. No wider than leaves `channel` mm of plane between
    /// two columns for the traces to run over.
    pub fn best(
        &self,
        of: &Backplane,
        sol: &Solution,
        ghz: f64,
        channel: f64,
    ) -> Result<(Under, Vec<(f64, f64)>), String> {
        let most = (2.0 - channel).min(1.5);
        // (A dozen frequencies tell.)
        let n = sol.f.iter().filter(|f| **f <= ghz + 1e-9).count();
        if n == 0 {
            return Err(format!("nothing was solved up to {ghz} GHz"));
        }
        let few: Vec<usize> = (0..n).rev().step_by(n.div_ceil(12)).collect();
        let part = Solution {
            f: few.iter().map(|k| sol.f[*k]).collect(),
            s: few.iter().map(|k| sol.s[*k].clone()).collect(),
            info: Vec::new(),
            ..sol.clone()
        };
        let mut tried = Vec::new();
        let mut a = PAD + 0.1;
        while a < most + 1e-9 {
            let u = Under {
                antipad: a,
                ..self.clone()
            };
            let r = u.join(of, &part)?;
            let mut sum = 0.0;
            let pairs = of.pairs();
            for (p, ..) in &pairs {
                let v = of.seen(&r, p)?;
                sum += v.on.iter().map(|s| s.norm_sqr()).sum::<f64>();
            }
            let mean = sum / (pairs.len() * part.f.len()) as f64;
            tried.push((a, 10.0 * mean.log10()));
            a += 0.05;
        }
        let best = (tried.iter())
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .ok_or("no antipad fits")?;
        Ok((
            Under {
                antipad: (best.0 * 100.0).round() / 100.0,
                ..self.clone()
            },
            tried,
        ))
    }
}

/// `board` (tail, trace of each signal in turn) under `part` (tail, contact):
/// what is left is trace, contact of each.
pub(crate) fn joined(board: &S, part: &[c64], n: usize) -> Result<Vec<c64>, String> {
    use faer::linalg::solvers::Solve;
    let m = n / 2;
    type M = faer::Mat<c64>;
    let b = |i: usize, j: usize| M::from_fn(m, m, |r, c| board[2 * r + i][2 * c + j]);
    let p = |i: usize, j: usize| M::from_fn(m, m, |r, c| part[(2 * r + i) * n + 2 * c + j]);
    let (bi, pi) = (b(0, 0), p(0, 0));
    // What goes up into the part's tails, for a wave into each trace and
    // for one into each contact.
    let one = M::from_fn(m, m, |r, c| c64::new(f64::from(u8::from(r == c)), 0.0));
    let lu = (one - &bi * &pi).partial_piv_lu();
    let up_trace = lu.solve(b(0, 1));
    let up_contact = lu.solve(&bi * p(0, 1));
    let tt = b(1, 1) + b(1, 0) * &pi * &up_trace;
    let ct = p(1, 0) * &up_trace;
    let cc = p(1, 1) + p(1, 0) * &up_contact;
    let tc = b(1, 0) * (p(0, 1) + &pi * &up_contact);
    let s: Vec<c64> = (0..n * n)
        .map(|k| {
            let (r, c) = (k / n, k % n);
            let m = match (r % 2, c % 2) {
                (0, 0) => &tt,
                (0, _) => &tc,
                (_, 0) => &ct,
                _ => &cc,
            };
            m[(r / 2, c / 2)]
        })
        .collect();
    if s.iter().any(|v| !v.re.is_finite() || !v.im.is_finite()) {
        return Err("the board and the connector cannot be joined".into());
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db(v: f64) -> f64 {
        10.0 * v.log10()
    }

    /// A joint of two lines is the longer line; and a mismatch shows.
    #[test]
    fn a_joint_is_a_joint() {
        let line = |a: f64, r: f64| -> S {
            let e = c64::from_polar(1.0, -a);
            let d = c64::new(1.0, 0.0) - e * e * r * r;
            let (s11, s21) = ((c64::new(1.0, 0.0) - e * e) * r / d, e * (1.0 - r * r) / d);
            vec![vec![s11, s21], vec![s21, s11]]
        };
        let flat = |s: S| -> Vec<c64> { s.into_iter().flatten().collect() };
        for r in [0.0, 0.3] {
            let is = joined(&line(0.4, r), &flat(line(0.9, r)), 2).unwrap();
            for (a, b) in is.iter().zip(flat(line(1.3, r))) {
                assert!((a - b).norm() < 1e-12, "{r}: {a} {b}");
            }
        }
    }

    /// No more comes out than goes in, both ways the same; a long stub
    /// takes its quarter wave out, a drilled one does not.
    #[test]
    fn holes_of_a_column() {
        let of = Backplane::default();
        let mut u = Under::default();
        let f = [2.0, 8.0, 14.0, 20.0];
        let through = |s: &S| {
            // Pair CD: signals 1 and 2 of the column.
            let at = |i: usize, j: usize| s[i][j];
            let d = (at(3, 2) - at(3, 4) - at(5, 2) + at(5, 4)) * 0.5;
            db(d.norm_sqr())
        };
        let full = u.alone(&of, &f).unwrap();
        for s in &full {
            assert_eq!(s.len(), 18);
            for k in 0..18 {
                let p: f64 = s.iter().map(|r| r[k].norm_sqr()).sum();
                assert!(p < 1.0 + 1e-6, "{p}");
                assert!((s[3][k] - s[k][3]).norm() < 1e-9);
            }
        }
        u.stub = 0.2;
        assert!(u.hangs() < 0.45);
        let cut = u.alone(&of, &f).unwrap();
        assert!(through(&cut[3]) > through(&full[3]) + 1.0);
        assert!(through(&cut[0]) > -0.2);
        // A long stub wants its antipad wide: less of a capacitor.
        let mut part = vec![c64::new(0.0, 0.0); 18 * 18];
        for k in 0..9 {
            part[2 * k * 18 + 2 * k + 1] = c64::new(1.0, 0.0);
            part[(2 * k + 1) * 18 + 2 * k] = c64::new(1.0, 0.0);
        }
        let names = of.ports().iter().map(|p| p.name()).collect();
        let sol = Solution::from_s(names, f.to_vec(), vec![part; 4]);
        // (Joined to nothing it is itself.)
        let same = u.join(&of, &sol).unwrap();
        assert_eq!(same.ports[0], "A1 trace");
        for (a, b) in same.s[2].iter().step_by(19).zip([1, 0, 3, 2]) {
            assert!((a - cut[2][b][b]).norm() < 1e-9);
        }
        let full = Under::default();
        let (best, tried) = full.best(&of, &sol, 8.0, 0.7).unwrap();
        assert!(best.antipad > 1.1 && tried.len() == 11, "{tried:?}");
        u.on = 3.0;
        assert!(u.alone(&of, &f).is_err());
    }

    /// One pair between two grounds, entered at the top by lumped ports from
    /// pad to plane, against the 3D solver: LAYERS= ON= ANTI= STUB= GHZ=.
    #[test]
    #[ignore]
    fn against_3d() {
        use crate::fem3d::{
            self, Fill, Lumped, Mode, Model, Port, Setup, Shape, Sheet, Solid, Wall,
        };
        let g = |k: &str, d: f64| std::env::var(k).map_or(d, |v| v.parse().unwrap());
        let u = Under {
            layers: g("LAYERS", 8.0),
            thick: g("THICK", 1.6),
            on: g("ON", 4.0),
            stub: g("STUB", -1.0),
            antipad: g("ANTI", 0.95),
            oval: false,
            ..Under::default()
        };
        // Rows G S S G, by themselves.
        let mil = |v: f64| v / MIL;
        let mut set = ViaSetup::new(0, u.on as u8 - 1);
        (set.drill, set.pad) = (mil(DRILL), mil(PAD));
        (set.antipad, set.returns, set.rough_um) = (mil(u.antipad), 0, 0.5);
        (set.pair, set.w_from) = (Some(mil(1.2)), Some(8.0));
        let last = u.ends().0;
        let y = [0.6, -0.6];
        let sig = y.map(|y| ([0.0, mil(y)], false));
        let gnd = [1.8, -1.8].map(|y| [0.0, mil(y)]);
        let field = Field::connector(
            &u.stackup(),
            &set,
            &u.grounds(),
            last,
            &sig,
            &gnd,
            mil(DRILL_G) / 2.0,
        )
        .unwrap();
        let w = crate::fdtd::model(&u.stackup(), &set).unwrap().w[1] * MIL * 1e-3;
        let (rd, rp, ra) = (DRILL / 2e3, PAD / 2e3, u.antipad / 2e3);
        let z = |l: usize| -(l as f64) * (u.gap() + CU) * 1e-3;
        let nl = u.layers as usize;
        let on = u.on as usize - 1;
        let (lo, hi) = ([-2e-3, -3e-3, z(nl - 1) - 1e-3], [2.2e-3, 3e-3, 1e-3]);
        let mut solids = vec![Solid {
            shape: Shape::Box {
                lo: [lo[0], lo[1], z(nl - 1)],
                hi: [hi[0], hi[1], 0.0],
            },
            fill: Fill::Dielectric {
                er: u.er,
                tand: u.tand,
            },
        }];
        let cyl = |y: f64, r: f64, lo: f64, net: u32| Solid {
            shape: Shape::Cyl {
                axis: 2,
                c: [0.0, y * 1e-3],
                r,
                lo,
                hi: 0.0,
            },
            fill: Fill::Pec { net },
        };
        let mut sheets = Vec::new();
        let mut lumped = Vec::new();
        let whole = vec![
            [lo[0], lo[1]],
            [hi[0], lo[1]],
            [hi[0], hi[1]],
            [lo[0], hi[1]],
        ];
        for l in (0..nl).filter(|l| u.grounds()[*l]) {
            sheets.push(Sheet {
                axis: 2,
                at: z(l),
                poly: whole.clone(),
                holes: y.map(|y| ([0.0, y * 1e-3], [0.0, y * 1e-3], ra)).to_vec(),
                disc: None,
                net: 0,
            });
        }
        for g in [1.8, -1.8] {
            solids.push(cyl(g, DRILL_G / 2e3, z(nl - 1), 0));
        }
        for (k, y) in y.iter().enumerate() {
            let net = k as u32 + 1;
            let c = [0.0, y * 1e-3];
            solids.push(cyl(*y, rd, z(last), net));
            let mut pads = vec![0, on];
            if last + 1 == nl {
                pads.push(last);
            }
            for l in pads {
                sheets.push(Sheet {
                    axis: 2,
                    at: z(l),
                    poly: Vec::new(),
                    holes: Vec::new(),
                    disc: Some((c, rp)),
                    net,
                });
            }
            let (a, b) = (c[1] - w / 2.0, c[1] + w / 2.0);
            sheets.push(Sheet {
                axis: 2,
                at: z(on),
                poly: vec![[0.0, a], [hi[0], a], [hi[0], b], [0.0, b]],
                holes: Vec::new(),
                disc: None,
                net,
            });
            // The port's ends are straight, the pad is round: a tab on it
            // (as wide as the trace: their sides are one line of the mesh).
            let h = w / 2.0;
            let (p, q) = (-rp, -ra);
            sheets.push(Sheet {
                axis: 2,
                at: 0.0,
                poly: vec![
                    [p, c[1] - h],
                    [-0.8 * rp, c[1] - h],
                    [-0.8 * rp, c[1] + h],
                    [p, c[1] + h],
                ],
                holes: Vec::new(),
                disc: None,
                net,
            });
            lumped.push(Lumped {
                name: format!("T{net}"),
                axis: 2,
                z: 0.0,
                lo: [q, c[1] - h],
                hi: [p, c[1] + h],
                dir: 0,
                r: 50.0,
                film: false,
            });
        }
        let r = Wall::Radiation;
        let model = Model {
            spec_ghz: None,
            lo,
            hi,
            walls: [r, Wall::Pec, r, r, r, r],
            er: 1.0,
            solids,
            sheets,
            ports: vec![Port {
                name: "P".into(),
                axis: 0,
                high: true,
                lo: [lo[1], z(on + 1)],
                hi: [hi[1], z(on - 1)],
                mode: Mode::Diff { plus: 1, minus: 2 },
                deembed: hi[0],
                passive: false,
            }],
            copper: None,
            lumped,
        };
        let top = g("GHZ", 20.0);
        let set = Setup {
            start: Some(crate::viafield::mesh(&model, top)),
            f_adapt: top / 2.0,
            sweep: (1..=5).map(|i| top * i as f64 / 5.0).collect(),
            interp_tol: 0.0,
            max_passes: g("PASSES", 1.0) as usize,
            max_unknowns: 400_000,
            order: 2,
            z_ref: Some(50.0),
            ..Setup::default()
        };
        let sol = fem3d::solve(&model, &set, |l| {
            if l.contains("pass") {
                println!("{l}");
            }
            true
        })
        .unwrap();
        println!("{:?}, trace {:.3} mm", sol.ports, w * 1e3);
        for (f, s) in sol.f.iter().zip(&sol.s) {
            // The wave port, then the two lumped ones.
            let h = 0.5f64.sqrt();
            let on3 = (s[3] - s[6]) * h;
            let back3 = (s[4] - s[5] - s[7] + s[8]) * 0.5;
            // The pair's port from 50 ohm to 100, as the two at the top are.
            let (r, one) = (1.0 / 3.0, c64::new(1.0, 0.0));
            let d = one - s[0] * r;
            let back3 = back3 + on3 * on3 * r / d;
            let on3 = on3 * (1.0f64 - r * r).sqrt() / d;
            let trace3 = (s[0] - r) / d;
            let q = field.single(*f);
            let d =
                |i: usize, j: usize| (q[i][j] - q[i][j + 2] - q[i + 2][j] + q[i + 2][j + 2]) * 0.5;
            println!(
                "{f:5.1} GHz  through {:7.2} 3D {:7.2} dB   back at the top {:7.2} 3D {:7.2}   at the trace {:7.2} 3D {:7.2}",
                db(d(1, 0).norm_sqr()),
                db(on3.norm_sqr()),
                db(d(0, 0).norm_sqr()),
                db(back3.norm_sqr()),
                db(d(1, 1).norm_sqr()),
                db(trace3.norm_sqr()),
            );
            // What is there beside a line of 100 ohm: in series (nH) and
            // across (pF), of the pi between the two ends' halves.
            for (n, a, b, t) in [
                ("fast", d(0, 0), d(1, 1), d(1, 0)),
                ("3D", back3, trace3, on3),
            ] {
                let w = 2.0 * std::f64::consts::PI * f * 1e9;
                let q = (one + a) * (one + b) - t * t;
                let (zb, y1, y2) = (
                    q / (t * 2.0) * 100.0,
                    ((one - a) * (one + b) + t * t - t * 2.0) / q / 100.0,
                    ((one + a) * (one - b) + t * t - t * 2.0) / q / 100.0,
                );
                println!(
                    "      {n:4}: {:.3} nH, {:.3} pF at the top, {:.3} pF at the trace",
                    zb.im / w * 1e9,
                    y1.im / w * 1e12,
                    y2.im / w * 1e12
                );
            }
        }
    }
}
