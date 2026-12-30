//! Tuning islands: loose rectangles of copper in rows beside a line of a
//! matching network, to be joined to it on the bench with solder or foil.
//! Left alone they load the line a little; joined, each is a short open
//! stub, a small capacitor where the network needs one.
//!
//! `chain` is a circuit: the line, at each column's middle what stands
//! there. Loose copper carries no current along the line, so it adds
//! capacitance and no inductance: the line's to the island in series with
//! the island's to ground, out of the field solver's even and odd modes.
//! `model` is the same for the 3D solver.

use crate::fem3d::{self, Model};
use crate::field;
use crate::filter_line::Sub;
use crate::matching::{At, End, Kind, Made};
use crate::reflectless::wave;
use faer::c64;
use std::f64::consts::PI;

const C0: f64 = 299.792_458;

#[derive(Clone, Debug, PartialEq)]
pub struct Islands {
    pub cols: usize,
    /// Rows on each side of the line, or on one.
    pub rows: usize,
    pub both: bool,
    /// An island's size along the line and across it, and the gap all
    /// round it, mm.
    pub long: f64,
    pub wide: f64,
    pub gap: f64,
    /// Of each column how many rows are joined, from the line outwards.
    pub joined: Vec<usize>,
}

impl Default for Islands {
    fn default() -> Self {
        Islands {
            cols: 4,
            rows: 2,
            both: true,
            long: 1.0,
            wide: 0.8,
            gap: 0.2,
            joined: vec![0; 4],
        }
    }
}

/// What the circuit needs of a line `w` mm wide with these beside it.
#[derive(Clone, Debug)]
struct Known {
    z: f64,
    /// Root of the effective permittivity.
    n: f64,
    /// Capacitance a column adds when it is left alone, pF, all sides.
    loose: f64,
    /// A joined island as a stub: its impedance, root of its permittivity
    /// and what its open end adds, mm; with none, one and two joined beside
    /// it, which take a share of its field.
    stub: [[f64; 3]; 3],
    /// How much of the line's inductance is left beside so many joined rows:
    /// its current spreads out into them.
    less: Vec<f64>,
}

impl Islands {
    /// Some that suit a line `w` wide and `len` long, mm: over most of it,
    /// no smaller than can be soldered.
    pub fn suiting(w: f64, len: f64) -> Islands {
        let gap = 0.2;
        let long = (len / 6.0 - gap).clamp(0.6, 2.0);
        let cols = ((0.95 * len + gap) / (long + gap)).floor().clamp(1.0, 6.0) as usize;
        Islands {
            cols,
            rows: 2,
            both: true,
            long: (long * 20.0).floor() / 20.0,
            wide: (w * 6.0).round().clamp(10.0, 30.0) / 20.0,
            gap,
            joined: vec![0; cols],
        }
    }

    /// Joined or not they are the same copper.
    pub fn alike(&self, o: &Islands) -> bool {
        let bare = |i: &Islands| Islands {
            joined: Vec::new(),
            ..i.clone()
        };
        bare(self) == bare(o)
    }

    pub fn length(&self) -> f64 {
        self.cols as f64 * (self.long + self.gap) - self.gap
    }

    /// How far out from the line's edge `rows` of them reach, mm.
    pub fn reach(&self, rows: usize) -> f64 {
        rows as f64 * (self.wide + self.gap)
    }

    pub fn check(&self) -> Result<(), String> {
        if !(1..=12).contains(&self.cols) || !(1..=6).contains(&self.rows) {
            return Err("Islands: 1 to 12 along the line, 1 to 6 rows.".into());
        }
        if !(self.long > 0.0 && self.wide > 0.0 && self.gap > 0.0) {
            return Err("Islands: sizes and the gap above 0.".into());
        }
        if self.joined.len() != self.cols || self.joined.iter().any(|j| *j > self.rows) {
            return Err("Islands: joined rows, one number a column.".into());
        }
        Ok(())
    }

    fn sides(&self) -> f64 {
        if self.both {
            2.0
        } else {
            1.0
        }
    }

    fn known(&self, sub: &Sub, w: f64) -> Option<Known> {
        let mil = 39.370_078_74;
        let g = sub.geometry();
        let l = sub.line(w)?;
        // pF a mm.
        let cap = |z: f64, e: f64| e.sqrt() / (z * C0) * 1e3;
        // To ground and to each other of two strips `w` wide.
        let two = |w: f64| {
            let p = field::pair(&g, w * mil, self.gap * mil)?;
            let (e, o) = (cap(p.z_even, p.e_even), cap(p.z_odd, p.e_odd));
            Some([(e + o) / 2.0, (o - e) / 2.0])
        };
        let ([a, m], [b, m2]) = (two(w)?, two(self.wide)?);
        // An inner row has a neighbour on its outside too, as loose.
        let more = b - cap_one(sub, self.wide)?;
        let mut own = b;
        for _ in 1..self.rows {
            own = b + more - m2 * m2 / own;
        }
        let side = a - cap(l.z0, l.eeff) - m * m / own;
        let s = sub.line(self.long)?;
        let p = field::pair(&g, self.long * mil, self.gap * mil)?;
        // Capacitance and inductance a mm, alone and with one alike beside.
        let cl = |z: f64, e: f64| [e.sqrt() / z, e.sqrt() * z];
        let ([c0, l0], [c1, l1]) = (cl(s.z0, s.eeff), cl(p.z_even, p.e_even));
        let stub = [0.0, 1.0, 2.0].map(|k| {
            let (c, l) = (c0 + k * (c1 - c0), l0 + k * (l1 - l0));
            let n = (c * l).sqrt();
            // (An end's own field is shared as its sides' are.)
            let end = sub.open_end(self.long, s.eeff) * (c / c0);
            [(l / c).sqrt(), n, end]
        });
        // (As far as a column is long for its reach: the share is fitted to
        // the 3D solver, `against_3d`.)
        let own = l.z0 * l.eeff.sqrt();
        let less = (0..=self.rows)
            .map(|j| {
                let out = self.reach(j);
                let all = sub.line(w + self.sides() * out)?;
                let share = self.long / (self.long + 0.75 * out);
                Some(1.0 - share * (1.0 - all.z0 * all.eeff.sqrt() / own))
            })
            .collect::<Option<Vec<f64>>>()?;
        Some(Known {
            less,
            z: l.z0,
            n: l.eeff.sqrt(),
            loose: (side * self.sides() * self.long).max(0.0),
            stub,
        })
    }

    /// A, B, C, D at `f` GHz from past the last column to before the first,
    /// which is the one next to the load; `db` is the loss of a wavelength.
    fn chain(&self, k: &Known, f: f64, db: f64) -> [c64; 4] {
        let turn = |mm: f64, n: f64| 2.0 * PI * f * mm * n / C0;
        let mut m = unit();
        for (i, j) in self.joined.iter().enumerate() {
            let less = k.less[*j].sqrt();
            let half = run(k.z * less, turn(self.long / 2.0, k.n * less), db);
            let b = if *j == 0 {
                2.0 * PI * f * k.loose * 1e-3
            } else {
                let beside =
                    |c: Option<usize>| c.and_then(|c| self.joined.get(c)).is_some_and(|j| *j > 0);
                let near = usize::from(beside(i.checked_sub(1))) + usize::from(beside(Some(i + 1)));
                let [z, n, end] = k.stub[near];
                self.sides() * turn(self.reach(*j) + end, n).tan() / z
            };
            m = times(half, m);
            m = times(
                [wave(1.0, 0.0), wave(0.0, 0.0), wave(0.0, b), wave(1.0, 0.0)],
                m,
            );
            m = times(half, m);
            if i + 1 < self.cols {
                m = times(run(k.z, turn(self.gap, k.n), db), m);
            }
        }
        m
    }

    /// The line `w` mm wide, `lead` mm of it before and after, as a model
    /// for the 3D solver: with no islands at all if not `there`. Its S is
    /// that of the islands' length alone.
    pub fn model(&self, sub: &Sub, w: f64, lead: f64, there: bool) -> Result<Model, String> {
        self.check()?;
        if sub.strip {
            return Err("Islands lie on the board: a microstrip is needed.".into());
        }
        let mil = 39.370_078_74;
        let (len, out) = (self.length() + 2.0 * lead, self.reach(self.rows));
        // The box as for a line as wide as all of it.
        let all = w + 2.0 * out;
        let mut m = fem3d::line(
            fem3d::LineKind::Microstrip,
            all * mil,
            sub.h * mil,
            sub.er,
            sub.tand,
            len * mil,
        );
        let mm = |v: f64| v * 1e-3;
        let strip = m.sheets.first().ok_or("no strip")?.clone();
        let mid = (strip.poly[0][0] + strip.poly[1][0]) / 2.0;
        let rect = |a: [f64; 2], b: [f64; 2]| {
            [[a[0], a[1]], [b[0], a[1]], [b[0], b[1]], [a[0], b[1]]]
                .map(|p| [mid + mm(p[0]), mm(p[1])])
                .to_vec()
        };
        m.sheets.clear();
        m.sheets.push(fem3d::Sheet {
            poly: rect([-w / 2.0, 0.0], [w / 2.0, len]),
            ..strip.clone()
        });
        for p in &mut m.ports {
            p.deembed = mm(lead);
        }
        let mut net = strip.net + 1;
        for (i, j) in self.joined.iter().enumerate().filter(|_| there) {
            let y = lead + i as f64 * (self.long + self.gap);
            for s in [1.0, -1.0].into_iter().take(self.sides() as usize) {
                let mut put = |a: f64, b: f64, net: u32| {
                    let (a, b) = (s * (w / 2.0 + a), s * (w / 2.0 + b));
                    m.sheets.push(fem3d::Sheet {
                        poly: rect([a.min(b), y], [a.max(b), y + self.long]),
                        net,
                        ..strip.clone()
                    });
                };
                if *j > 0 {
                    put(0.0, self.reach(*j), strip.net);
                }
                for r in *j..self.rows {
                    put(self.reach(r) + self.gap, self.reach(r + 1), net);
                    net += 1;
                }
            }
        }
        Ok(m)
    }
}

fn cap_one(sub: &Sub, w: f64) -> Option<f64> {
    let l = sub.line(w)?;
    Some(l.eeff.sqrt() / (l.z0 * C0) * 1e3)
}

fn unit() -> [c64; 4] {
    [
        wave(1.0, 0.0),
        wave(0.0, 0.0),
        wave(0.0, 0.0),
        wave(1.0, 0.0),
    ]
}

fn times(a: [c64; 4], b: [c64; 4]) -> [c64; 4] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
    ]
}

/// A line `th` radians long, `db` lost a wavelength.
fn run(z: f64, th: f64, db: f64) -> [c64; 4] {
    let al = db / 8.685_889_638 * th / (2.0 * PI);
    let (s, c) = th.sin_cos();
    let ch = wave(al.cosh() * c, al.sinh() * s);
    let sh = wave(al.sinh() * c, al.cosh() * s);
    [ch, sh * z, sh * (1.0 / z), ch]
}

/// A matching network with islands beside one of its lines.
#[derive(Clone, Debug)]
pub struct Tuned {
    pub made: Made,
    /// The line, of `made.parts`.
    pub part: usize,
    /// From the line's end at the load to the first island, mm.
    pub from: f64,
    pub islands: Islands,
    /// The load as it turned out, if not the one designed for.
    pub load: End,
    /// The line's width and length, mm.
    pub line: [f64; 2],
    known: Known,
}

impl Tuned {
    /// Beside `part`, in its middle.
    pub fn new(made: &Made, part: usize, islands: Islands) -> Result<Tuned, String> {
        islands.check()?;
        let p = (made.parts.get(part)).filter(|p| p.kind == Kind::Line);
        let p = p.ok_or("Islands go beside a line of the network.")?;
        if made.ask.sub.strip {
            return Err("Islands lie on the board: a microstrip is needed.".into());
        }
        let bad = "This laminate gives no such line.";
        let line = made.copper(p).ok_or(bad)?;
        let from = (line[1] - islands.length()) / 2.0;
        if from < -1e-9 {
            return Err(format!(
                "The islands take {:.1} mm, the line is {:.1} mm long: fewer or shorter ones.",
                islands.length(),
                line[1]
            ));
        }
        let known = islands.known(&made.ask.sub, line[0]).ok_or(bad)?;
        Ok(Tuned {
            load: made.ask.load.clone(),
            made: made.clone(),
            part,
            from,
            islands,
            line,
            known,
        })
    }

    /// With the islands, or (`there` false) as if there were none.
    pub fn at(&self, f: f64, there: bool) -> At {
        let m = &self.made;
        let db = m.wave_db * (m.ask.mid() / f).sqrt();
        let mm = |l: f64| run(self.known.z, 2.0 * PI * f * l * self.known.n / C0, db);
        let mut all = unit();
        for (i, p) in m.parts.iter().enumerate() {
            let a = if i == self.part && there {
                let end = self.line[1] - self.from - self.islands.length();
                let k = self.islands.chain(&self.known, f, db);
                // (From the load on.)
                times(times(mm(end), k), mm(self.from))
            } else {
                m.abcd(p, f)
            };
            all = times(a, all);
        }
        m.seen(f, all, self.load.z(f))
    }

    /// That line with its islands for HFSS: port 1 at the load's side.
    pub fn script(&self, name: &str) -> Result<String, String> {
        let (_, hi) = self.made.span();
        let m = (self.islands).model(&self.made.ask.sub, self.line[0], self.lead(), true)?;
        let set = fem3d::Setup {
            f_adapt: hi,
            sweep: (1..=400).map(|k| 2.0 * hi * f64::from(k) / 400.0).collect(),
            max_passes: 15,
            z_ref: Some(50.0),
            ..Default::default()
        };
        let opt = crate::hfss::Options {
            name: name.into(),
            ..Default::default()
        };
        Ok(crate::hfss::script_with(&m, &set, "A line with tuning islands", &opt).script)
    }

    /// Line before and after them in a 3D model, mm: the fields settle.
    fn lead(&self) -> f64 {
        5.0 * self.made.ask.sub.h
    }

    /// The network's longest line: the place for them.
    pub fn place(made: &Made) -> Option<usize> {
        (0..made.parts.len())
            .filter(|i| made.parts[*i].kind == Kind::Line)
            .max_by(|a, b| made.parts[*a].v.total_cmp(&made.parts[*b].v))
    }

    /// The same with none joined.
    pub fn open(&self) -> Tuned {
        let mut t = self.clone();
        t.islands.joined = vec![0; t.islands.cols];
        t
    }

    /// Over the plot's span: f, and what comes back without islands, with
    /// all of them loose, and as they are joined, dB.
    pub fn swept(&self) -> Vec<[f64; 4]> {
        let (lo, hi) = self.made.span();
        let open = self.open();
        (0..=200)
            .map(|i| {
                let f = lo + (hi - lo) * f64::from(i) / 200.0;
                [
                    f,
                    self.at(f, false).back,
                    open.at(f, true).back,
                    self.at(f, true).back,
                ]
            })
            .collect()
    }

    /// The most that comes back in the band, dB.
    pub fn worst(&self, there: bool) -> f64 {
        (self.made.ask.within(21).iter())
            .map(|f| self.at(*f, there).back)
            .fold(-200.0, f64::max)
    }

    /// Which to join for the least of that: every way there is, or, of too
    /// many, column after column until nothing helps. Of ways as good the
    /// one with the least to solder.
    pub fn best(&self) -> Tuned {
        let mut t = self.clone();
        let n = t.islands.rows + 1;
        let cols = t.islands.cols;
        let score =
            |t: &Tuned| t.worst(true) + 0.02 * t.islands.joined.iter().sum::<usize>() as f64;
        let mut top = (f64::MAX, vec![0; cols]);
        if (n as f64).powi(cols as i32) <= 5000.0 {
            for k in 0..n.pow(cols as u32) {
                let mut k = k;
                for j in &mut t.islands.joined {
                    *j = k % n;
                    k /= n;
                }
                let s = score(&t);
                if s < top.0 {
                    top = (s, t.islands.joined.clone());
                }
            }
        } else {
            for start in 0..n {
                t.islands.joined = vec![start; cols];
                let mut s = score(&t);
                loop {
                    let before = s;
                    for c in 0..cols {
                        let mut keep = t.islands.joined[c];
                        for j in 0..n {
                            t.islands.joined[c] = j;
                            let v = score(&t);
                            if v < s {
                                (s, keep) = (v, j);
                            }
                        }
                        t.islands.joined[c] = keep;
                    }
                    if s >= before {
                        break;
                    }
                }
                if s < top.0 {
                    top = (s, t.islands.joined.clone());
                }
            }
        }
        t.islands.joined = top.1;
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The circuit against the 3D solver: J=0,0,0 joined rows, THERE=0 for
    /// none, W= the line's width.
    #[test]
    #[ignore]
    fn against_3d() {
        let g = |k: &str, d: f64| std::env::var(k).map_or(d, |v| v.parse().unwrap());
        let sub = crate::matching::Ask::default().sub;
        let joined: Vec<usize> = std::env::var("J")
            .unwrap_or("0,0,0,0".into())
            .split(',')
            .map(|v| v.parse().unwrap())
            .collect();
        let i = Islands {
            cols: joined.len(),
            rows: g("ROWS", 2.0) as usize,
            joined,
            long: g("LONG", 1.0),
            wide: g("WIDE", 0.8),
            gap: g("GAP", 0.2),
            both: g("BOTH", 1.0) > 0.0,
        };
        let (w, there) = (g("W", 1.1), g("THERE", 1.0) > 0.0);
        let m = i.model(&sub, w, 3.0, there).unwrap();
        let top = g("GHZ", 10.0);
        let set = fem3d::Setup {
            f_adapt: top,
            sweep: (1..=5).map(|k| top * k as f64 / 5.0).collect(),
            interp_tol: 0.0,
            max_passes: g("PASSES", 6.0) as usize,
            max_unknowns: g("UN", 120e3) as usize,
            order: 2,
            z_ref: Some(50.0),
            ..Default::default()
        };
        let s = fem3d::solve(&m, &set, |l| {
            if l.contains("pass") {
                println!("{l}");
            }
            true
        })
        .unwrap();
        let k = i.known(&sub, w).unwrap();
        println!("{k:?}");
        for (f, s) in s.f.iter().zip(&s.s) {
            let c = if there {
                i.chain(&k, *f, 0.0)
            } else {
                run(k.z, 2.0 * PI * f * i.length() * k.n / C0, 0.0)
            };
            let (b, cc) = (c[1] * (1.0 / 50.0), c[2] * 50.0);
            let d = c[0] + b + cc + c[3];
            // (Its port 1 is at the first column: the chain's far end.)
            let (s11, s21) = ((b + c[3] - c[0] - cc) / d, wave(2.0, 0.0) / d);
            let db = |v: c64| 20.0 * v.norm().log10();
            let a = |v: c64| v.im.atan2(v.re).to_degrees();
            println!(
                "{f:5.1} GHz  S11 {:6.2} 3D {:6.2} dB   phase {:7.2} 3D {:7.2}   S21 {:6.3} 3D {:6.3} dB   phase {:7.2} 3D {:7.2}",
                db(s11), db(s[0]), a(s11), a(s[0]), db(s21), db(s[2]), a(s21), a(s[2])
            );
        }
    }

    /// Loose they hardly show; and joined as `best` says they bring back a
    /// match that a load with more reactance than meant has spoilt.
    #[test]
    fn islands_bring_a_match_back() {
        let ask = crate::matching::Ask {
            lo: 2.11,
            hi: 2.17,
            load: End::Fixed([8.0, -4.0]),
            style: crate::matching::Style::Lines,
            z: [15.0, 90.0],
            most: 2,
            ..Default::default()
        };
        let made = crate::matching::design(&ask).unwrap();
        let m = (made.iter()).find(|m| Tuned::place(m).is_some()).unwrap();
        let part = Tuned::place(m).unwrap();
        let line = m.copper(&m.parts[part]).unwrap();
        let mut t = Tuned::new(m, part, Islands::suiting(line[0], line[1])).unwrap();
        // Without islands it is the network itself.
        let f = 2.14;
        assert!((t.at(f, false).z - m.at(f).z).norm() < 1e-9);
        let bare = Tuned {
            known: Known {
                loose: 0.0,
                ..t.known.clone()
            },
            ..t.clone()
        };
        // (The line's length in mm and in degrees: the same one.)
        assert!((bare.at(f, true).z - m.at(f).z).norm() < 0.02 * m.at(f).z.norm());
        assert!(t.worst(true) < -15.0, "{}", t.worst(true));
        t.load = End::Fixed([8.0, -7.0]);
        let (off, b) = (t.worst(true), t.best());
        assert!(b.islands.joined.iter().any(|j| *j > 0));
        assert!(b.worst(true) < off - 3.0, "{off} {}", b.worst(true));
        // The first column is the one next to the load: far capacitance there
        // turns the match the other way than at the source.
        let [mut near, mut far] = [t.open(), t.open()];
        *near.islands.joined.first_mut().unwrap() = 2;
        *far.islands.joined.last_mut().unwrap() = 2;
        let k = &t.known;
        let z = |c: [c64; 4], zl: c64| (c[0] * zl + c[1]) / (c[2] * zl + c[3]);
        let zl = wave(8.0, -7.0);
        let one = Islands {
            cols: 1,
            joined: vec![2],
            ..near.islands.clone()
        };
        let rest = Islands {
            cols: t.islands.cols - 1,
            joined: vec![0; t.islands.cols - 1],
            ..near.islands.clone()
        };
        let gap = run(k.z, 2.0 * PI * f * t.islands.gap * k.n / C0, 0.0);
        let by_hand = z(rest.chain(k, f, 0.0), z(gap, z(one.chain(k, f, 0.0), zl)));
        assert!((z(near.islands.chain(k, f, 0.0), zl) - by_hand).norm() < 1e-9);
        assert!((z(far.islands.chain(k, f, 0.0), zl) - by_hand).norm() > 0.5);
        t.islands.joined = vec![9; t.islands.cols];
        assert!(Tuned::new(m, part, t.islands).is_err());
    }
}
