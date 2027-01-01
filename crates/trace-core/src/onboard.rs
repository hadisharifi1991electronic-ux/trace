//! A connector's pair on the two real boards it joins (`trace fem pin_field
//! from=FILE.sNp seam=BOARD:PART:P,N seaf=...`): each board's own vias, back-
//! drills, clearances and planes from the contacts' pads to the layer the
//! traces leave on, joined to the connector's own S-parameters.
//!
//! What the vias do comes from `viafield`. A via beside its pad has the pad
//! over its plane and the short trace between them on the way, the two of a
//! pair uncoupled there. The traces themselves are not in it: S is on the
//! via's pad on their layer. The connector is best solved over air
//! (`er_b=1`): the boards' pads are counted here.

use crate::fdtd::{point_in, ViaSetup};
use crate::fem3d::{c64, Solution};
use crate::pinfield::PinField;
use crate::viafield::Field;
use crate::{Board, LayerKind, LayerRef, Point, Stackup};

const MIL: f64 = 0.0254e-3;
type P = [f64; 2];
type S = Vec<Vec<c64>>;
/// Copper: its outline, the holes in it, its net.
type Area = (Vec<P>, Vec<Vec<P>>, Option<u32>);

/// A pair's way from its pads into a board, seen from the connector: layers
/// count from its side, lengths in mil.
#[derive(Clone, Debug)]
pub struct Breakout {
    pub nets: [String; 2],
    pub stack: Stackup,
    pub planes: Vec<bool>,
    /// The two vias and the ground vias round them, from the pair's middle.
    pub signal: [P; 2],
    pub ground: Vec<P>,
    /// The layer the traces leave on, and the last the barrel still meets.
    pub on: usize,
    pub last: usize,
    pub drill: f64,
    pub pad: f64,
    pub drill_g: f64,
    /// The clearance in the planes passed: across, and one for both vias.
    pub antipad: f64,
    pub oval: bool,
    /// From pad to via, the trace's width there, the contact's pad.
    pub aside: f64,
    /// The way there from the first via.
    pub off: P,
    pub neck: f64,
    pub land: f64,
    /// S of `model` by a 3D solver, GHz and row by row, to take in place of
    /// the calculation.
    pub solved: Option<(Vec<f64>, Vec<S>)>,
}

fn at(p: Point) -> P {
    [p.x.mil(), p.y.mil()]
}

fn apart(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl Breakout {
    /// `pins` of the part `name` on `b`.
    pub fn read(b: &Board, name: &str, pins: [&str; 2]) -> Result<Breakout, String> {
        let g = &b.geometry;
        let part = (b.components.iter())
            .position(|c| c.designator.eq_ignore_ascii_case(name))
            .ok_or(format!("there is no part {name}"))? as u32;
        let layers: Vec<_> = (b.stackup.layers.iter())
            .filter(|l| l.kind == LayerKind::Copper)
            .collect();
        let n = layers.len();
        let mut found = Vec::new();
        for pin in pins {
            let pad = (g.pads.iter())
                .find(|p| p.component == Some(part) && p.name.eq_ignore_ascii_case(pin))
                .ok_or(format!("{name} has no pin {pin}"))?;
            let net = pad.net.ok_or(format!("{name}.{pin} has no net"))?;
            let LayerRef::Copper(side) = pad.layer else {
                return Err(format!("{name}.{pin} is not a surface pad"));
            };
            let far = |v: &&crate::Via| apart(at(v.at), at(pad.at));
            let via = (g.vias.iter())
                .filter(|v| v.net == Some(net) && far(v) < 80.0)
                .min_by(|a, b| far(a).total_cmp(&far(b)))
                .ok_or(format!("{name}.{pin}: no via near its pad"))?;
            found.push((pad, net, side as usize, via));
        }
        let (pad, net, side, via) = found[0];
        let up = side > 0;
        // A layer as counted from the connector.
        let from = |l: u8| if up { n - 1 - l as usize } else { l as usize };
        if via.from_layer.min(via.to_layer) != 0 || via.from_layer.max(via.to_layer) + 1 != n as u8
        {
            return Err(format!(
                "{name}.{}: its via goes through part of the board only, which is not built yet",
                pins[0]
            ));
        }
        let meets = |t: &crate::Track| {
            [t.start, t.end]
                .iter()
                .any(|p| apart(at(*p), at(via.at)) < 1.0)
        };
        let on = (g.tracks.iter())
            .filter(|t| t.net == Some(net) && meets(t))
            .filter_map(|t| match t.layer {
                LayerRef::Copper(l) if l as usize != side => Some(from(l)),
                _ => None,
            })
            .max()
            .ok_or(format!("{name}.{}: no trace leaves its via", pins[0]))?;
        let last = (0..n as u8)
            .filter(|l| via.drilled(*l).is_none())
            .map(from)
            .max()
            .unwrap_or(n - 1)
            .max(on);
        let v = [at(via.at), at(found[1].3.at)];
        let mid = [(v[0][0] + v[1][0]) / 2.0, (v[0][1] + v[1][1]) / 2.0];
        // Seen from the connector, and turned so that the second via is to
        // the right of the first.
        let hand = if up { -1.0 } else { 1.0 };
        let long = apart(v[0], v[1]);
        let (co, si) = (
            hand * (v[1][0] - v[0][0]) / long,
            (v[1][1] - v[0][1]) / long,
        );
        let seen = |p: P| {
            let d = [hand * (p[0] - mid[0]), p[1] - mid[1]];
            [d[0] * co + d[1] * si, d[1] * co - d[0] * si]
        };
        let back = |p: P| {
            let d = [p[0] * co - p[1] * si, p[0] * si + p[1] * co];
            [mid[0] + hand * d[0], mid[1] + d[1]]
        };
        let signal = [seen(v[0]), seen(v[1])];
        // Copper on a layer at a place.
        let areas: Vec<Vec<Area>> = (0..n)
            .map(|k| {
                let l = if up { n - 1 - k } else { k } as u8;
                let ring = |r: &[Point]| r.iter().map(|p| at(*p)).collect::<Vec<P>>();
                let round = |p: &&crate::Polygon| {
                    let q = ring(&p.outline);
                    let reach =
                        |k: usize, s: f64| q.iter().map(|p| s * p[k]).fold(f64::MIN, f64::max);
                    (0..2)
                        .all(|k| reach(k, 1.0) > mid[k] - 120.0 && reach(k, -1.0) > -mid[k] - 120.0)
                };
                (g.polygons.iter())
                    .filter(|p| p.layer == LayerRef::Copper(l))
                    .filter(round)
                    .map(|p| {
                        let holes = p.holes.iter().map(|h| ring(h)).collect();
                        (ring(&p.outline), holes, p.net)
                    })
                    .collect()
            })
            .collect();
        let copper = |k: usize, p: P| {
            let q = back(p);
            (areas[k].iter())
                .find(|(o, h, _)| point_in(o, q) && !h.iter().any(|h| point_in(h, q)))
                .map(|a| a.2)
        };
        // A plane: copper on most of a ring round the pair.
        let gap = apart(signal[0], signal[1]);
        let ring = |r: f64| {
            (0..32)
                .map(move |i| f64::from(i) * 0.196)
                .map(move |a| [r * a.cos(), r * a.sin()])
        };
        let planes: Vec<bool> = (0..n)
            .map(|k| {
                let n = ring(gap * 1.1).filter(|p| copper(k, *p).is_some()).count();
                k > 0 && k != on && n >= 16
            })
            .collect();
        let first = (planes.iter().position(|p| *p)).ok_or("no plane under the connector")?;
        // Across the pair from the first via to the planes passed.
        let along = [
            (signal[1][0] - signal[0][0]) / gap,
            (signal[1][1] - signal[0][1]) / gap,
        ];
        let passed: Vec<usize> = (0..=last).filter(|k| planes[*k]).collect();
        let edge = |k: usize, s: f64| {
            let to = |r: f64| {
                [
                    signal[0][0] - s * along[1] * r,
                    signal[0][1] + s * along[0] * r,
                ]
            };
            (0..200)
                .map(|i| f64::from(i) * 0.5)
                .find(|r| copper(k, to(*r)).is_some())
        };
        let mut clear: Vec<f64> = (passed.iter())
            .flat_map(|k| [edge(*k, 1.0), edge(*k, -1.0)])
            .flatten()
            .collect();
        clear.sort_by(f64::total_cmp);
        let antipad = 2.0
            * clear
                .get(clear.len() / 2)
                .ok_or("no clearance found round the vias")?;
        let open = passed
            .iter()
            .filter(|k| copper(**k, [0.0; 2]).is_none())
            .count();
        let gnd =
            (passed.iter()).find_map(|k| ring(gap * 1.1).find_map(|p| copper(*k, p).flatten()));
        let _ = first;
        let near = |v: &&crate::Via| {
            v.net.is_some()
                && v.net == gnd
                && apart(at(v.at), mid) < 3.0 * gap
                && v.from_layer.abs_diff(v.to_layer) as usize + 1 == n
        };
        let rods: Vec<&crate::Via> = g.vias.iter().filter(near).collect();
        let mut stack = b.stackup.clone();
        if up {
            stack.layers.reverse();
        }
        stack
            .layers
            .retain(|l| l.kind == LayerKind::Copper || l.kind == LayerKind::Dielectric);
        let aside = apart(at(pad.at), at(via.at));
        let neck = (g.tracks.iter())
            .find(|t| t.net == Some(net) && t.layer == pad.layer && meets(t))
            .map_or(0.0, |t| t.width.mil());
        Ok(Breakout {
            nets: [0, 1].map(|k: usize| b.nets[found[k].1 as usize].name.clone()),
            stack,
            planes,
            signal,
            ground: rods.iter().map(|v| seen(at(v.at))).collect(),
            on,
            last,
            drill: via.hole.mil(),
            pad: via.diameter.mil(),
            drill_g: rods.first().map_or(via.hole.mil(), |v| v.hole.mil()),
            antipad,
            oval: 2 * open > passed.len(),
            aside,
            off: [0, 1].map(|k| seen(at(pad.at))[k] - signal[0][k]),
            neck,
            land: pad.size_x.mil(),
            solved: None,
        })
    }

    /// What is on the way, in words.
    pub fn told(&self) -> String {
        let name = |k: usize| {
            (self
                .stack
                .layers
                .iter()
                .filter(|l| l.kind == LayerKind::Copper))
            .nth(k)
            .map_or(String::new(), |l| l.name.clone())
        };
        let mut t = format!(
            "{} / {}: drill {:.1} mil, pad {:.1}, clearance {:.1}{}; trace on {} ({} layers in), barrel ends at {}; {} ground vias near",
            self.nets[0],
            self.nets[1],
            self.drill,
            self.pad,
            self.antipad,
            if self.oval { " round both" } else { " each" },
            name(self.on),
            self.on,
            name(self.last),
            self.ground.len(),
        );
        if self.aside > 1.0 {
            t += &format!(
                "; via {:.1} mil beside its pad, {:.1} wide trace",
                self.aside, self.neck
            );
        }
        t
    }

    fn field(&self) -> Result<Field, String> {
        let mut set = ViaSetup::new(0, self.on as u8);
        set.drill = self.drill;
        set.pad = self.pad;
        set.antipad = self.antipad;
        set.antipad_oval = self.oval;
        set.pair = Some(apart(self.signal[0], self.signal[1]));
        set.returns = 0;
        set.w_from = Some(self.neck.max(4.0));
        set.rough_um = 0.5;
        let signal = self.signal.map(|p| (p, false));
        Field::connector(
            &self.stack,
            &set,
            &self.planes,
            self.last,
            &signal,
            &self.ground,
            self.drill_g / 2.0,
        )
    }

    /// The same pair with its traces on layer `on` and no board past the
    /// next one: little enough for a quick look in 3D.
    pub fn upto(&self, on: usize) -> Result<Breakout, String> {
        let n = self.planes.len();
        if on < 2 || on + 1 >= n {
            return Err(format!("upto: a layer of 2 to {}", n - 2));
        }
        let mut b = self.clone();
        let (mut seen, mut cut) = (0, b.stack.layers.len());
        for (i, l) in b.stack.layers.iter().enumerate() {
            seen += usize::from(l.kind == LayerKind::Copper);
            if seen == on + 2 {
                cut = i + 1;
                break;
            }
        }
        b.stack.layers.truncate(cut);
        b.planes.truncate(on + 2);
        b.planes[on] = false;
        (b.planes[on - 1], b.planes[on + 1]) = (true, true);
        (b.on, b.last) = (on, on + self.last.saturating_sub(self.on).min(1));
        Ok(b)
    }

    /// How far a trace goes from its via to its port in `model`, and its
    /// width on top and on its layer, mil.
    fn leads(&self) -> Result<(f64, [f64; 2]), String> {
        let g = crate::impedance::layer_geometry(&self.stack);
        let w = (g.iter().find(|g| g.copper as usize == self.on))
            .and_then(|g| g.width_for_field(50.0))
            .ok_or("no 50 ohm trace on the traces' layer")?;
        let far = (self.antipad / 2.0).max(self.land.max(self.pad) / 2.0) + 4.0;
        Ok((far, [if self.neck > 0.0 { self.neck } else { w }, w]))
    }

    /// The vias in 3D: a straight trace from each on top one way and on
    /// their layer the other, a 50 ohm port standing at its end. The pair
    /// lies along y, x is as the board has y.
    pub fn model(&self) -> Result<crate::fem3d::Model, String> {
        use crate::fem3d::{Fill, Lumped, Model, Shape, Sheet, Solid, Wall};
        let st = crate::fdtd::stack(&self.stack);
        let z = |l: usize| -st.sheet[l] * MIL;
        let end = self.planes.len() - 1;
        let first = (self.planes.iter().position(|p| *p)).ok_or("no plane")?;
        let turned = |p: P| [p[1] * MIL, -p[0] * MIL];
        let room = 90.0 * MIL;
        let reach = self.signal.iter().chain(&self.ground).map(|p| turned(*p));
        let far = |a: usize| {
            reach
                .clone()
                .map(|p| p[a].abs())
                .fold(0.0, f64::max)
                .min(60.0 * MIL)
        };
        let (x, y) = (far(0) + room, far(1) + room);
        let (lo, hi) = ([-x, -y, z(end) - room / 3.0], [x, y, room / 3.0]);
        let mut solids: Vec<Solid> = (st.slabs.iter())
            .filter(|s| s.0 < st.sheet[end] - 1e-6)
            .map(|s| Solid {
                shape: Shape::Box {
                    lo: [lo[0], lo[1], -s.1.min(st.sheet[end]) * MIL],
                    hi: [hi[0], hi[1], -s.0 * MIL],
                },
                fill: Fill::Dielectric { er: s.2, tand: s.3 },
            })
            .collect();
        let rod = |c: P, d: f64, top: usize, l: usize, net: u32| Solid {
            shape: Shape::Cyl {
                axis: 2,
                c,
                r: d / 2.0 * MIL,
                lo: z(l),
                hi: z(top),
            },
            fill: Fill::Pec { net },
        };
        let inside = |p: &P| p[0].abs() < x - 15.0 * MIL && p[1].abs() < y - 15.0 * MIL;
        for g in self.ground.iter().map(|p| turned(*p)).filter(inside) {
            solids.push(rod(g, self.drill_g, first, end, 0));
        }
        let plate = |l: usize, poly: Vec<P>, net: u32| Sheet {
            axis: 2,
            at: z(l),
            poly,
            holes: Vec::new(),
            disc: None,
            net,
        };
        let whole = vec![
            [lo[0], lo[1]],
            [hi[0], lo[1]],
            [hi[0], hi[1]],
            [lo[0], hi[1]],
        ];
        let two = self.signal.map(turned);
        let mut sheets = Vec::new();
        for l in (0..=end).filter(|l| self.planes[*l]) {
            let r = self.antipad / 2.0 * MIL;
            let mut s = plate(l, whole.clone(), 0);
            if l <= self.last {
                s.holes = if self.oval {
                    vec![(two[0], two[1], r)]
                } else {
                    two.iter().map(|c| (*c, *c, r)).collect()
                };
            }
            sheets.push(s);
        }
        let (run, w) = self.leads()?;
        let mut lumped = Vec::new();
        for (k, c) in two.iter().enumerate() {
            let net = k as u32 + 1;
            solids.push(rod(*c, self.drill, 0, self.last, net));
            let top = if self.aside > 1.0 {
                self.pad
            } else {
                self.land
            };
            for (l, d) in [(0, top), (self.on, self.pad)] {
                sheets.push(Sheet {
                    disc: Some((*c, d / 2.0 * MIL)),
                    ..plate(l, Vec::new(), net)
                });
            }
            for (i, l, way) in [(0, 0, -1.0), (1, self.on, 1.0)] {
                let h = w[i] / 2.0 * MIL;
                let at = c[0] + way * run * MIL;
                let (a, b) = (c[0].min(at), c[0].max(at));
                let (d, e) = (c[1] - h, c[1] + h);
                sheets.push(plate(l, vec![[a, d], [b, d], [b, e], [a, e]], net));
                lumped.push(Lumped {
                    name: format!("{}_{}", ["pad", "trace"][i], self.nets[k]),
                    axis: 0,
                    z: at,
                    lo: [d, z(l + 1)],
                    hi: [e, z(l)],
                    dir: 1,
                    r: 50.0,
                    film: false,
                });
            }
        }
        Ok(Model {
            spec_ghz: None,
            lo,
            hi,
            walls: [Wall::Radiation; 6],
            er: 1.0,
            solids,
            sheets,
            ports: Vec::new(),
            copper: None,
            lumped,
        })
    }

    /// What `model` should say by calculation.
    pub fn told_3d(&self, f: &[f64]) -> Result<Vec<S>, String> {
        let field = self.field()?;
        let (run, w) = self.leads()?;
        let g = crate::impedance::layer_geometry(&self.stack);
        let line = |l: usize, w: f64, long: f64| {
            let g = g.iter().find(|g| g.copper as usize == l);
            let (z, er) = g.map_or((50.0, 3.5), |g| (g.z0_field(w), g.er));
            let h = g.and_then(|g| g.below).unwrap_or(4.0);
            let e = if l == 0 {
                crate::impedance::microstrip_eeff(w, h, er)
            } else {
                er
            };
            (0.0, z, long.max(0.0) * MIL * e.sqrt() / 299_792_458.0)
        };
        let top = line(0, w[0], run - self.pad / 2.0);
        let on = line(self.on, w[1], run);
        (f.iter())
            .map(|f| {
                let flat = |s: S| -> Vec<c64> { s.into_iter().flatten().collect() };
                let rows = |s: Vec<c64>| -> S { s.chunks(4).map(|r| r.to_vec()).collect() };
                let s = flat(field.single(*f));
                let a = turned(&diagonal(&section(*f, top), 2));
                let s = rows(crate::underboard::joined(&a, &s, 4)?);
                let b = turned(&diagonal(&section(*f, on), 2));
                let s = crate::underboard::joined(&b, &flat(turned(&s)), 4)?;
                Ok(turned(&rows(s)))
            })
            .collect()
    }

    /// The pad beside a via and the trace to it: capacitance (F), ohms, and
    /// the seconds along it.
    fn aside(&self) -> Option<(f64, f64, f64)> {
        let g = crate::impedance::layer_geometry(&self.stack);
        let g = g.first().filter(|_| self.aside > 1.0)?;
        let h = g.below.unwrap_or(4.0);
        let r = self.land / 2.0 * MIL;
        let (e, h) = (8.854e-12 * g.er, h * MIL);
        // (A round plate with its fringe: Kirchhoff.)
        let c = std::f64::consts::PI * e * r * r / h
            * (1.0
                + 2.0 * h / (std::f64::consts::PI * g.er * r)
                    * ((std::f64::consts::PI * r / (2.0 * h)).ln() + 1.7726));
        let w = self.neck.max(4.0);
        let eff = crate::impedance::microstrip_eeff(w, h / MIL, g.er);
        let long = (self.aside - self.land / 2.0 - self.pad / 2.0).max(0.0) * MIL;
        Some((c, g.z0_field(w), long * eff.sqrt() / 299_792_458.0))
    }

    /// Takes the 4-port a 3D solver made of `model`: pad and trace of the
    /// first, then of the second.
    pub fn take(&mut self, f: Vec<f64>, s: Vec<S>) -> Result<(), String> {
        if f.is_empty() || f.len() != s.len() || s.iter().any(|s| s.len() != 4) {
            return Err("a 3D solution of the vias has four ports: pad, trace, pad, trace".into());
        }
        self.solved = Some((f, s));
        Ok(())
    }

    /// The vias at one frequency: solved, or calculated.
    fn vias(&self, field: &Field, f: f64) -> Result<S, String> {
        let Some((at, s)) = &self.solved else {
            return Ok(field.single(f));
        };
        if let Some(k) = at.iter().position(|a| (a - f).abs() < 1e-6) {
            return Ok(s[k].clone());
        }
        // Between two points close enough for a straight line.
        let k = at.partition_point(|a| *a < f);
        let near = k > 0 && k < at.len() && at[k] - at[k - 1] < 0.11;
        if !near {
            return Err(format!("the vias' 3D solution has no {f} GHz"));
        }
        let t = (f - at[k - 1]) / (at[k] - at[k - 1]);
        let mix = |(a, b): (&Vec<c64>, &Vec<c64>)| {
            (a.iter().zip(b))
                .map(|(a, b)| a * (1.0 - t) + b * t)
                .collect()
        };
        Ok(s[k - 1].iter().zip(&s[k]).map(mix).collect())
    }

    /// S of this board at `f` GHz: pad, trace of the first, then of the
    /// second; 50 ohm.
    pub fn alone(&self, f: &[f64]) -> Result<Vec<S>, String> {
        let field = self.field()?;
        // (In 3D a trace about as long is on the vias already.)
        let pad = (self.aside()).map(|p| (p.0, p.1, if self.solved.is_some() { 0.0 } else { p.2 }));
        f.iter()
            .map(|f| {
                let s = self.vias(&field, *f)?;
                let Some(a) = pad else { return Ok(s) };
                // Before each via: its pad and line, from the connector.
                let two = section(*f, a);
                let first = diagonal(&two, 2);
                let flat: Vec<c64> = s.into_iter().flatten().collect();
                let r = crate::underboard::joined(&turned(&first), &flat, 4)?;
                Ok(r.chunks(4).map(|r| r.to_vec()).collect())
            })
            .collect()
    }
}

/// S of a capacitor to ground and then a line, in 50 ohm.
fn section(f: f64, (c, z, t): (f64, f64, f64)) -> [[c64; 2]; 2] {
    let w = std::f64::consts::TAU * f * 1e9;
    let (re, im) = (|v: f64| c64::new(v, 0.0), |v: f64| c64::new(0.0, v));
    let (co, si) = ((w * t).cos(), (w * t).sin());
    let y = im(w * c);
    let (a, b) = (re(co), im(z * si));
    let (c, d) = (y * a + im(si / z), y * b + re(co));
    let (b, c) = (b / re(50.0), c * re(50.0));
    let sum = a + b + c + d;
    [
        [(a + b - c - d) / sum, re(2.0) / sum],
        [re(2.0) / sum, (d + b - a - c) / sum],
    ]
}

/// `n` of the same two-port side by side.
fn diagonal(two: &[[c64; 2]; 2], n: usize) -> S {
    let zero = c64::new(0.0, 0.0);
    (0..2 * n)
        .map(|i| {
            (0..2 * n)
                .map(|j| {
                    if i / 2 == j / 2 {
                        two[i % 2][j % 2]
                    } else {
                        zero
                    }
                })
                .collect()
        })
        .collect()
}

/// Every two-port with its ends the other way round.
fn turned(s: &S) -> S {
    let n = s.len();
    (0..n)
        .map(|i| (0..n).map(|j| s[i ^ 1][j ^ 1]).collect())
        .collect()
}

/// `of`'s solution with its terminal's (SEAM) and its socket's (SEAF) board
/// joined on: the pair's ports are then on the boards' traces, the other
/// contacts' where they were.
pub fn join(
    of: &PinField,
    sol: &Solution,
    seam: Option<&Breakout>,
    seaf: Option<&Breakout>,
) -> Result<Solution, String> {
    let ports = of.ports();
    let n = ports.len();
    let pair = of.map.iter().flatten().any(|c| *c == 'P');
    if sol.n() != n || !pair || of.half > 0.5 {
        return Err("the boards go on a solution of a whole map with a P and an N".into());
    }
    // (A socket's port counts its volts the other way round.)
    let sign = |i: usize, j: usize| {
        if ports[i].socket == ports[j].socket {
            1.0
        } else {
            -1.0
        }
    };
    let flip = |s: &[c64]| -> Vec<c64> { (0..n * n).map(|k| s[k] * sign(k / n, k % n)).collect() };
    let one = c64::new(1.0, 0.0);
    let zero = c64::new(0.0, 0.0);
    let mut out: Vec<Vec<c64>> = sol.s.iter().map(|s| flip(s)).collect();
    for (far, b) in [(false, seam), (true, seaf)] {
        let Some(b) = b else { continue };
        for (s, own) in out.iter_mut().zip(b.alone(&sol.f)?) {
            let mut board = diagonal(&[[zero, one], [one, zero]], n / 2);
            for (i, r) in own.iter().enumerate() {
                board[i][..4].copy_from_slice(r);
            }
            let whole: S = s.chunks(n).map(|r| r.to_vec()).collect();
            let whole = if far { turned(&whole) } else { whole };
            let flat: Vec<c64> = whole.into_iter().flatten().collect();
            let r = crate::underboard::joined(&board, &flat, n)?;
            let r: S = r.chunks(n).map(|r| r.to_vec()).collect();
            let r = if far { turned(&r) } else { r };
            *s = r.into_iter().flatten().collect();
        }
    }
    Ok(Solution {
        s: out.iter().map(|s| flip(s)).collect(),
        ..sol.clone()
    })
}

/// The connector with both boards' vias in their places, to look at.
pub fn picture(
    of: &PinField,
    seam: Option<&Breakout>,
    seaf: Option<&Breakout>,
) -> Result<crate::fem3d::Model, String> {
    use crate::fem3d::{Fill, Shape, Sheet, Solid};
    let mut all = of.model()?;
    all.solids.retain(|s| match (&s.shape, &s.fill) {
        // (Its own stand-ins for the boards.)
        (Shape::Box { lo, hi }, _) => hi[2] > 1e-9 && lo[2] < of.stack * 1e-3 - 1e-9,
        _ => true,
    });
    all.lumped.clear();
    let ports = of.ports();
    // (`middle` is a pair of rows', its contacts half a pitch aside.)
    let contact = |k: usize| {
        let (row, col) = (ports[2 * k].row, ports[2 * k].col);
        let aside = if row % 2 == 0 { -0.5 } else { 0.5 } * of.pitch;
        let c = of.middle(row, col);
        [c[0] * 1e-3, (c[1] + aside) * 1e-3]
    };
    let (p, n) = (contact(0), contact(1));
    for (far, b) in [(false, seam), (true, seaf)] {
        let Some(b) = b else { continue };
        let m = b.model()?;
        // Seen from the connector, the upper board is the other way round;
        // and its first pad goes to the first contact.
        let hand = if far { -1.0 } else { 1.0 };
        let way = hand * (b.signal[1][0] - b.signal[0][0]) * (n[0] - p[0]);
        let t = if way < 0.0 { -1.0 } else { 1.0 };
        let flat = |q: P| [t * hand * q[0], t * q[1]];
        let pad = flat([0, 1].map(|k| (b.signal[0][k] + b.off[k]) * MIL));
        let put = |q: P| {
            // (Out of `model`'s axes.)
            let q = flat([-q[1], q[0]]);
            [0, 1].map(|k| p[k] + q[k] - pad[k])
        };
        let up = |z: f64| if far { of.stack * 1e-3 - z } else { z };
        let order = |a: f64, b: f64| (a.min(b), a.max(b));
        let net = |n: u32| {
            if n == 0 {
                0
            } else {
                100_000 + 10 * u32::from(far) + n
            }
        };
        for s in &m.solids {
            let shape = match &s.shape {
                Shape::Cyl { axis, c, r, lo, hi } => {
                    let (lo, hi) = order(up(*lo), up(*hi));
                    Shape::Cyl {
                        axis: *axis,
                        c: put(*c),
                        r: *r,
                        lo,
                        hi,
                    }
                }
                Shape::Box { lo, hi } => {
                    let (a, c) = (put([lo[0], lo[1]]), put([hi[0], hi[1]]));
                    let ((x0, x1), (y0, y1)) = (order(a[0], c[0]), order(a[1], c[1]));
                    let (z0, z1) = order(up(lo[2]), up(hi[2]));
                    Shape::Box {
                        lo: [x0, y0, z0],
                        hi: [x1, y1, z1],
                    }
                }
                _ => continue,
            };
            let fill = match &s.fill {
                Fill::Pec { net: n } => Fill::Pec { net: net(*n) },
                f => *f,
            };
            all.solids.push(Solid { shape, fill });
        }
        for s in &m.sheets {
            all.sheets.push(Sheet {
                axis: 2,
                at: up(s.at),
                poly: s.poly.iter().map(|q| put(*q)).collect(),
                holes: s.holes.iter().map(|h| (put(h.0), put(h.1), h.2)).collect(),
                disc: s.disc.map(|d| (put(d.0), d.1)),
                net: net(s.net),
            });
        }
        // The pads, and the traces from them to the vias.
        for (k, c) in b.signal.iter().enumerate().filter(|_| b.aside > 1.0) {
            let via = put([c[1] * MIL, -c[0] * MIL]);
            let d = flat(b.off.map(|v| v * MIL));
            let to = [via[0] + d[0], via[1] + d[1]];
            let w = b.neck.max(4.0) / 2.0 * MIL / d[0].hypot(d[1]);
            let side = [-d[1] * w, d[0] * w];
            let at = |q: P, s: f64| [q[0] + s * side[0], q[1] + s * side[1]];
            let sheet = |poly: Vec<P>, disc| Sheet {
                axis: 2,
                at: up(0.0),
                poly,
                holes: Vec::new(),
                disc,
                net: net(k as u32 + 1),
            };
            all.sheets.push(sheet(
                vec![at(via, 1.0), at(to, 1.0), at(to, -1.0), at(via, -1.0)],
                None,
            ));
            all.sheets
                .push(sheet(Vec::new(), Some((to, b.land / 2.0 * MIL))));
        }
        for k in 0..2 {
            let (a, c) = (put([m.lo[0], m.lo[1]]), put([m.hi[0], m.hi[1]]));
            all.lo[k] = all.lo[k].min(a[k]).min(c[k]);
            all.hi[k] = all.hi[k].max(a[k]).max(c[k]);
        }
        let (a, c) = order(up(m.lo[2]), up(m.hi[2]));
        (all.lo[2], all.hi[2]) = (all.lo[2].min(a), all.hi[2].max(c));
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line that is no line and no pad changes nothing, and one of 50 ohm
    /// only turns.
    #[test]
    fn a_section() {
        let s = section(10.0, (0.0, 50.0, 1e-11));
        assert!(s[0][0].norm() < 1e-12);
        assert!((s[1][0].arg() + std::f64::consts::TAU * 0.1).abs() < 1e-9);
        let s = section(10.0, (3e-13, 70.0, 5e-12));
        let p = s[0][0].norm_sqr() + s[1][0].norm_sqr();
        assert!((p - 1.0).abs() < 1e-12 && s[0][0].norm() > 0.1);
        let d = diagonal(&s, 2);
        assert_eq!((turned(&d)[0][0], turned(&d)[2][3]), (s[1][1], s[1][0]));
    }

    /// A 6-layer board with a pair's through vias, drilled from below to
    /// layer 3, and its grounds: read, and joined to a connector that is a
    /// plain wire.
    #[test]
    fn a_pair_read_off_a_board() {
        let mut b = crate::newdoc::board(&crate::newdoc::NewBoard {
            copper: 6,
            ..Default::default()
        });
        // (The pair runs up the board.)
        let at = |x: f64, y: f64| Point {
            x: crate::Length::from_mil(1000.0 - y),
            y: crate::Length::from_mil(1000.0 + x),
        };
        let mil = crate::Length::from_mil;
        for n in ["P", "N", "GND"] {
            b.nets.push(crate::Net {
                name: n.into(),
                ..Default::default()
            });
        }
        let net = |b: &Board, n: &str| b.nets.iter().position(|m| m.name == n).map(|n| n as u32);
        let (p, n, gnd) = (net(&b, "P"), net(&b, "N"), net(&b, "GND"));
        b.components.push(crate::Component {
            designator: "J1".into(),
            footprint: String::new(),
            library_ref: None,
            x: mil(1000.0),
            y: mil(1000.0),
            rotation_deg: 0.0,
            side: crate::Side::Top,
            sheet: None,
            params: Default::default(),
            locked: false,
        });
        let round = |c: [f64; 2], r: f64| -> Vec<Point> {
            (0..24)
                .map(|i| f64::from(i) * 15f64.to_radians())
                .map(|a| at(c[0] + r * a.cos(), c[1] + r * a.sin()))
                .collect()
        };
        for (name, x, net) in [("A1", -25.0, p), ("A2", 25.0, n)] {
            b.geometry.pads.push(crate::Pad {
                layer: LayerRef::Copper(0),
                net,
                component: Some(0),
                name: name.into(),
                at: at(x, 0.0),
                size_x: mil(25.0),
                size_y: mil(25.0),
                hole: mil(0.0),
                shape: crate::PadShape::Round,
                rotation_deg: 0.0,
                outline: Vec::new(),
                stack: Vec::new(),
                fab: Default::default(),
            });
            b.geometry.tracks.push(crate::Track {
                layer: LayerRef::Copper(2),
                net,
                start: at(x, 0.0),
                end: at(x, 300.0),
                width: mil(5.0),
                component: None,
                text: false,
            });
        }
        for (x, net) in [(-25.0, p), (25.0, n), (-75.0, gnd), (75.0, gnd)] {
            b.geometry.vias.push(crate::Via {
                net,
                from_layer: 0,
                to_layer: 5,
                at: at(x, 0.0),
                diameter: mil(18.0),
                hole: mil(8.0),
                rings: Vec::new(),
                fab: Default::default(),
            });
        }
        for l in [1u8, 3, 4] {
            b.geometry.polygons.push(crate::Polygon {
                layer: LayerRef::Copper(l),
                net: gnd,
                outline: vec![
                    at(-400.0, -400.0),
                    at(400.0, -400.0),
                    at(400.0, 400.0),
                    at(-400.0, 400.0),
                ],
                holes: vec![round([-25.0, 0.0], 15.0), round([25.0, 0.0], 15.0)],
                pour: None,
                component: None,
                teardrop: false,
            });
        }
        let r = Breakout::read(&b, "j1", ["A1", "A2"]).unwrap();
        assert_eq!((r.on, r.last, r.ground.len()), (2, 5, 2));
        assert_eq!(r.planes, [false, true, false, true, true, false]);
        assert!((r.antipad - 30.0).abs() < 1.5 && !r.oval, "{}", r.antipad);
        assert!(r.aside < 1e-6);
        let is = [[-25.0, 0.0], [25.0, 0.0]];
        assert!((0..2).all(|k| apart(r.signal[k], is[k]) < 1e-6));
        assert!(r.ground.iter().all(|g| (g[0].abs() - 75.0).abs() < 1e-6));
        assert!(Breakout::read(&b, "J1", ["A1", "B7"]).is_err());
        // Through in 3D's model: both ports of each on its own copper.
        let m = r.model().unwrap();
        assert_eq!(m.lumped.len(), 4);
        assert!(r.upto(4).is_ok() && r.upto(5).is_err());

        let mut of = PinField::searay(PinField::default().map);
        of.read_map("GPNG/SGGS").unwrap();
        let n = of.ports().len();
        let wire = (0..n * n)
            .map(|k| c64::new(if k / n == (k % n) ^ 1 { -1.0 } else { 0.0 }, 0.0))
            .collect();
        let f = vec![5.0];
        let names = of.ports().iter().map(|p| of.name(p)).collect();
        let sol = Solution::from_s(names, f.clone(), vec![wire]);
        let own = r.alone(&f).unwrap();
        let odd = |at: &dyn Fn(usize, usize) -> c64, i: usize, j: usize| {
            (at(i, j) - at(i, j + 2) - at(i + 2, j) + at(i + 2, j + 2)) * 0.5
        };
        let (back, on) = (
            odd(&|i, j| own[0][i][j], 1, 1),
            odd(&|i, j| own[0][i][j], 1, 0),
        );
        let (top, one) = (odd(&|i, j| own[0][i][j], 0, 0), c64::new(1.0, 0.0));
        // On one end, and on both: the board twice, back to back.
        let v = of.seen(&join(&of, &sol, Some(&r), None).unwrap()).unwrap();
        assert!((v.back[0] - back).norm() < 1e-9 && (v.on[0].norm() - on.norm()).abs() < 1e-9);
        let v = of
            .seen(&join(&of, &sol, Some(&r), Some(&r)).unwrap())
            .unwrap();
        let twice = on * on / (one - top * top);
        assert!((v.on[0].norm() - twice.norm()).abs() < 1e-9);
        assert!((v.back[0] - v.back2[0]).norm() < 1e-9);
    }
}
