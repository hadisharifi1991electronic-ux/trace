//! A surface-mount SMA standing on a board's top, its pin joined by a plated
//! hole to a line buried in the board (`trace fem sma_via key=value`), for
//! the 3D FEM: the feed of an antenna whose boards all end flush.
//!
//! The hole goes through the whole board (the ground is cleared round it)
//! unless `blind` ends it at the line. A ring of ground vias, open where
//! the line leaves, is the hole's outer conductor. The connector is
//! Amphenol's 132134-10 as KiCad's 3D model has it: a 6.35 mm square body on
//! four corner feet, a 1.27 mm pin in a 4.2 mm bore.
//!
//! Port 1 is the connector's coax, port 2 the line under its cover board.
//! Axes: the connector at x = y = 0, the line towards y > 0, the ground at
//! z = 0. Dimensions are mm; copper is a perfect, zero-thickness sheet.

use crate::fem3d::{Fill, Mode, Model, Port, Shape, Sheet, Solid, Wall};

#[derive(Clone, Debug, PartialEq)]
pub struct ViaSma {
    /// Board under the line, and over it.
    pub h1: f64,
    pub h2: f64,
    pub er: f64,
    pub tand: f64,
    /// The line's width, and its end's from the hole to `l1`.
    pub w: f64,
    pub w1: f64,
    pub l1: f64,
    pub len: f64,
    /// The plated hole's radius; its pads' on top, on the line's layer and
    /// (a through hole) on the ground's.
    pub via_r: f64,
    pub pad: f64,
    pub pad_in: f64,
    /// Radius of the opening in the top ground, and in the ground plane.
    pub open: f64,
    pub clear: f64,
    /// Ends the hole at the line (1) or takes it through (0).
    pub blind: f64,
    /// Ground vias round it: circle's radius, how many, their radius.
    pub ring: f64,
    pub n: f64,
    pub ring_r: f64,
    /// Half the side of the top ground's square.
    pub gnd: f64,
}

impl Default for ViaSma {
    fn default() -> Self {
        ViaSma {
            h1: 1.524,
            h2: 3.25,
            er: 3.66,
            tand: 0.0037,
            w: 3.1,
            w1: 2.3,
            l1: 4.5,
            len: 14.0,
            via_r: 0.6,
            pad: 0.85,
            pad_in: 0.9,
            open: 2.05,
            clear: 1.2,
            blind: 0.0,
            ring: 2.9,
            n: 10.0,
            ring_r: 0.2,
            gnd: 4.0,
        }
    }
}

/// The connector: half its body, feet from here out, their height, pin and
/// bore radius, thread radius, body's top, PTFE.
const HALF: f64 = 3.175;
const FOOT: f64 = 1.58;
const FOOT_H: f64 = 1.02;
const PIN: f64 = 0.635;
const BORE: f64 = 2.1;
const BODY: f64 = 2.29;
const PTFE: f64 = 2.05;

impl ViaSma {
    pub const KEYS: [&'static str; 18] = [
        "h1", "h2", "er", "tand", "w", "w1", "l1", "len", "via_r", "pad", "pad_in", "open",
        "clear", "blind", "ring", "n", "ring_r", "gnd",
    ];

    /// Set a dimension by name (mm); false if unknown.
    pub fn set(&mut self, k: &str, v: f64) -> bool {
        *match k {
            "h1" => &mut self.h1,
            "h2" => &mut self.h2,
            "er" => &mut self.er,
            "tand" => &mut self.tand,
            "w" => &mut self.w,
            "w1" => &mut self.w1,
            "l1" => &mut self.l1,
            "len" => &mut self.len,
            "via_r" => &mut self.via_r,
            "pad" => &mut self.pad,
            "pad_in" => &mut self.pad_in,
            "open" => &mut self.open,
            "clear" => &mut self.clear,
            "blind" => &mut self.blind,
            "ring" => &mut self.ring,
            "n" => &mut self.n,
            "ring_r" => &mut self.ring_r,
            "gnd" => &mut self.gnd,
            _ => return false,
        } = v;
        true
    }

    /// The ground vias: evenly round the hole but for the line's way out.
    pub fn vias(&self) -> Vec<[f64; 2]> {
        let n = self.n.round().max(0.0) as usize;
        let half = self.w.max(self.w1) / 2.0 + self.ring_r + 0.25;
        // The angle off the line at which a via clears it.
        let a0 = (half / self.ring).min(1.0).asin();
        let span = std::f64::consts::TAU - 2.0 * a0;
        (0..n)
            .map(|i| {
                let t = a0
                    + span
                        * if n > 1 {
                            i as f64 / (n - 1) as f64
                        } else {
                            0.5
                        };
                [self.ring * t.sin(), self.ring * t.cos()]
            })
            .collect()
    }

    pub fn check(&self) -> Result<(), String> {
        let s = self;
        let bad = |t: &str| Err(format!("sma_via: {t}"));
        if [s.h1, s.h2, s.w, s.w1, s.via_r, s.ring_r]
            .iter()
            .any(|v| *v <= 0.0)
        {
            return bad("sizes must be above 0");
        }
        if s.pad < s.via_r || s.pad_in < s.via_r {
            return bad("the pads are smaller than the hole");
        }
        if s.pad > s.open - 0.1 {
            return bad("the pin's pad touches the top ground (pad, open)");
        }
        let through = s.blind < 0.5;
        if through && s.pad_in > s.clear - 0.1 {
            return bad("the hole's pad touches the ground plane (pad_in, clear)");
        }
        if s.ring - s.ring_r < s.open.max(if through { s.clear } else { 0.0 }) + 0.1 {
            return bad("the ground vias stand in the openings (ring, open, clear)");
        }
        if s.w.max(s.w1) / 2.0 + s.ring_r + 0.25 > s.ring {
            return bad("no way out for the line between the ground vias (ring, w)");
        }
        if s.gnd < s.ring + s.ring_r || s.gnd < HALF || s.len < s.gnd.max(s.l1) + 2.0 {
            return bad("the top ground must hold the vias and the body, and the line pass it by 2 mm (gnd, len)");
        }
        Ok(())
    }

    pub fn model(&self) -> Result<Model, String> {
        self.check()?;
        let s = self;
        let m = |v: f64| v * 1e-3;
        let through = s.blind < 0.5;
        let top = s.h1 + s.h2;
        let (half, back) = (s.gnd + 4.0, -(s.gnd + 1.5));
        let (zlo, zhi) = (if through { -4.0 } else { 0.0 }, top + 6.0);
        let bx = |lo: [f64; 3], hi: [f64; 3], fill: Fill| Solid {
            shape: Shape::Box {
                lo: lo.map(m),
                hi: hi.map(m),
            },
            fill,
        };
        let cyl = |x: f64, y: f64, r: f64, a: f64, b: f64, fill: Fill| Solid {
            shape: Shape::Cyl {
                axis: 2,
                c: [m(x), m(y)],
                r: m(r),
                lo: m(a),
                hi: m(b),
            },
            fill,
        };
        // The coax of square metal with the round one's capacitance: it lies
        // on the mesh's own lines, where a round one reads 67 ohm.
        let bar = |side: f64, a: f64, b: f64, fill: Fill| {
            let q = side / 2.0;
            bx([-q, -q, a], [q, q, b], fill)
        };
        let pec = |net| Fill::Pec { net };
        let diel = |er, tand| Fill::Dielectric { er, tand };
        let mut solids = vec![
            bx([-half, back, 0.0], [half, s.len, s.h1], diel(s.er, s.tand)),
            bx([-half, back, s.h1], [half, s.len, top], diel(s.er, s.tand)),
            bx(
                [-HALF, -HALF, top + FOOT_H],
                [HALF, HALF, top + BODY],
                pec(0),
            ),
            cyl(0.0, 0.0, HALF, top + BODY, zhi, pec(0)),
            bar(BORE / 0.5393, top + FOOT_H, zhi, diel(PTFE, 0.0002)),
            bar(1.695 * PIN, top, zhi, diel(PTFE, 0.0002)),
        ];
        for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            let (x, y): (f64, f64) = (sx * HALF, sy * HALF);
            let (u, v): (f64, f64) = (sx * FOOT, sy * FOOT);
            solids.push(bx(
                [x.min(u), y.min(v), top],
                [x.max(u), y.max(v), top + BODY],
                pec(0),
            ));
        }
        for v in s.vias() {
            solids.push(cyl(v[0], v[1], s.ring_r, 0.0, top, pec(0)));
        }
        let foot = if through { 0.0 } else { s.h1 };
        solids.push(cyl(0.0, 0.0, s.via_r, foot, top, pec(1)));
        solids.push(bar(1.695 * PIN, top, zhi, pec(1)));

        let rect = |z: f64, lo: [f64; 2], hi: [f64; 2], net| Sheet {
            axis: 2,
            at: m(z),
            poly: vec![
                [m(lo[0]), m(lo[1])],
                [m(hi[0]), m(lo[1])],
                [m(hi[0]), m(hi[1])],
                [m(lo[0]), m(hi[1])],
            ],
            holes: Vec::new(),
            disc: None,
            net,
        };
        let disc = |z: f64, r: f64| Sheet {
            axis: 2,
            at: m(z),
            poly: Vec::new(),
            holes: Vec::new(),
            disc: Some(([0.0, 0.0], m(r))),
            net: 1,
        };
        let hole = |r: f64| vec![([0.0, 0.0], [0.0, 0.0], m(r))];
        let mut plane = rect(0.0, [-half, back], [half, s.len], 0);
        let mut pour = rect(top, [-s.gnd, -s.gnd], [s.gnd, s.gnd], 0);
        pour.holes = hole(s.open);
        let mut sheets = vec![
            disc(top, s.pad),
            disc(s.h1, s.pad_in),
            rect(s.h1, [-s.w1 / 2.0, 0.0], [s.w1 / 2.0, s.l1], 1),
            rect(s.h1, [-s.w / 2.0, s.l1], [s.w / 2.0, s.len], 1),
        ];
        if through {
            plane.holes = hole(s.clear);
            sheets.push(disc(0.0, s.pad_in));
        }
        sheets.extend([plane, pour]);
        let port = |name: &str, axis, lo: [f64; 2], hi: [f64; 2]| Port {
            name: name.into(),
            axis,
            high: true,
            lo: lo.map(m),
            hi: hi.map(m),
            mode: Mode::Tem { signal: 1 },
            deembed: 0.0,
            passive: false,
        };
        let c = BORE * 1.05;
        let mut walls = [Wall::Radiation; 6];
        (walls[3], walls[5]) = (Wall::Pec, Wall::Pec);
        if !through {
            walls[4] = Wall::Pec;
        }
        Ok(Model {
            spec_ghz: None,
            lo: [m(-half), m(back), m(zlo)],
            hi: [m(half), m(s.len), m(zhi)],
            walls,
            er: 1.0,
            solids,
            sheets,
            ports: vec![
                port("SMA", 2, [-c, -c], [c, c]),
                port("Line", 1, [-half, 0.0], [half, zhi]),
            ],
            copper: None,
            lumped: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hole_down_to_a_buried_line() {
        let c = ViaSma::default();
        let m = c.model().unwrap();
        assert_eq!((m.ports.len(), m.sheets.len()), (2, 7));
        // The ring clears the line on its way out, and the openings.
        for v in c.vias() {
            assert!(v[1] < 0.0 || v[0].abs() - c.ring_r > c.w / 2.0 + 0.2);
            assert!(v[0].hypot(v[1]) - c.ring_r > c.open);
        }
        let mut b = c.clone();
        assert!(b.set("blind", 1.0) && !b.set("nope", 1.0));
        assert_eq!(b.model().unwrap().sheets.len(), 6);
        for k in ViaSma::KEYS {
            assert!(b.set(k, 1.0), "{k}");
        }
        let mut t = c.clone();
        t.set("clear", 0.7);
        assert!(t.model().unwrap_err().contains("ground plane"));
        let mut t = c;
        t.set("ring", 2.0);
        assert!(t.model().unwrap_err().contains("openings"));
    }
}
