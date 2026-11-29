//! Parametric antennas for the 3D FEM: dimensions by name (mm), a model
//! built from them, starting values from the textbook formulas.
//!
//! `StackedPatch`: a probe-fed patch with a parasitic patch over it (two
//! coupled resonances, about twice a single patch's bandwidth). From the
//! bottom: an SMA's coax under the ground plane, its pin up through a
//! clearance hole and the laminate to the driven patch; an air gap (nylon
//! standoffs); the parasitic patch printed on the underside of a thin
//! cover board.

use crate::fem3d::{self, Fill, Model, Shape, Sheet, Solid, Wall};

const MM: f64 = 1e-3;
const C0: f64 = 299_792_458.0;

/// A stacked (parasitic) patch, mm. The patches resonate along y (`l1`,
/// `l2`); the feed sits `feed` below the centre along y.
#[derive(Clone, Copy, Debug)]
pub struct StackedPatch {
    /// Driven board: εr, tan δ, thickness.
    pub er1: f64,
    pub tand1: f64,
    pub h1: f64,
    /// Driven patch: length (y, resonant) and width (x).
    pub l1: f64,
    pub w1: f64,
    /// Air gap from the driven board's top to the cover board.
    pub gap: f64,
    /// Cover board (the parasitic printed on its underside).
    pub er2: f64,
    pub tand2: f64,
    pub h2: f64,
    /// Parasitic patch: length (y) and width (x).
    pub l2: f64,
    pub w2: f64,
    /// Square ground plane (and both boards) side.
    pub gnd: f64,
    /// Feed offset from the centre along -y.
    pub feed: f64,
    /// SMA: pin radius, PTFE radius (the clearance hole), PTFE εr, the
    /// coax's length under the ground (the flange to the port).
    pub pin_r: f64,
    pub ptfe_r: f64,
    pub er_ptfe: f64,
    pub coax: f64,
    /// A 4-hole panel-mount SMA jack (12.7 mm square flange 1.6 mm thick,
    /// 6.35 mm threaded body, holes 2.6 mm on 8.6 mm), not a bare coax.
    pub sma: bool,
    /// Air round it all (λ/4 at the band's bottom).
    pub air: f64,
}

impl Default for StackedPatch {
    fn default() -> Self {
        StackedPatch::for_band(3.8, 4.2)
    }
}

impl StackedPatch {
    /// Starting dimensions for a band (GHz), on RO4350B (1.524 mm driven,
    /// 0.508 mm cover), from the transmission-line model: the driven patch
    /// near the band's middle (loaded down by the parasitic), the
    /// parasitic over a gap of about 0.065 λ0 a little above it.
    pub fn for_band(f_lo: f64, f_hi: f64) -> StackedPatch {
        let f0 = (f_lo * f_hi).sqrt() * 1e9;
        let lam = C0 / f0 * 1e3;
        let (er1, h1): (f64, f64) = (3.66, 1.524);
        // Driven patch: width for efficient radiation, length from εeff and
        // the fringe extension (Hammerstad).
        let w1 = 0.5 * lam * (2.0 / (er1 + 1.0)).sqrt() * 0.9;
        let eeff = (er1 + 1.0) / 2.0 + (er1 - 1.0) / 2.0 / (1.0 + 12.0 * h1 / w1).sqrt();
        let dl = 0.412 * h1 * (eeff + 0.3) * (w1 / h1 + 0.264) / ((eeff - 0.258) * (w1 / h1 + 0.8));
        let l1 = 0.5 * lam / eeff.sqrt() - 2.0 * dl;
        // Parasitic: mostly air under it.
        let gap = (0.065 * lam).round();
        let h_eff = gap + h1;
        let e2: f64 = 1.1;
        let dl2 = 0.412 * h_eff * (e2 + 0.3) * (1.0 + 0.264) / ((e2 - 0.258) * (1.0 + 0.8));
        let l2 = 0.5 * lam / e2.sqrt() - 2.0 * dl2;
        StackedPatch {
            er1,
            tand1: 0.0037,
            h1,
            l1: (l1 * 0.97 * 10.0).round() / 10.0,
            w1: (w1 * 10.0).round() / 10.0,
            gap,
            er2: 3.66,
            tand2: 0.0037,
            h2: 0.508,
            l2: (l2 * 10.0).round() / 10.0,
            w2: (l2 * 10.0).round() / 10.0,
            gnd: (l2 + 0.18 * lam).round(),
            feed: (l1 / 4.0 * 10.0).round() / 10.0,
            pin_r: 0.635,
            ptfe_r: 2.05,
            er_ptfe: 2.1,
            // Flange and body of a panel-mount SMA jack.
            coax: 9.6,
            sma: true,
            air: (0.25 * C0 / (f_lo * 1e9) * 1e3).round(),
        }
    }

    pub const KEYS: &'static [&'static str] = &[
        "er1", "tand1", "h1", "l1", "w1", "gap", "er2", "tand2", "h2", "l2", "w2", "gnd", "feed",
        "pin_r", "ptfe_r", "er_ptfe", "coax", "air", "sma",
    ];

    /// Sets a dimension by name; false for an unknown name.
    pub fn set(&mut self, key: &str, v: f64) -> bool {
        let f = match key {
            "er1" => &mut self.er1,
            "tand1" => &mut self.tand1,
            "h1" => &mut self.h1,
            "l1" => &mut self.l1,
            "w1" => &mut self.w1,
            "gap" => &mut self.gap,
            "er2" => &mut self.er2,
            "tand2" => &mut self.tand2,
            "h2" => &mut self.h2,
            "l2" => &mut self.l2,
            "w2" => &mut self.w2,
            "gnd" => &mut self.gnd,
            "feed" => &mut self.feed,
            "pin_r" => &mut self.pin_r,
            "ptfe_r" => &mut self.ptfe_r,
            "er_ptfe" => &mut self.er_ptfe,
            "coax" => &mut self.coax,
            "air" => &mut self.air,
            "sma" => {
                self.sma = v != 0.0;
                return true;
            }
            _ => return false,
        };
        *f = v;
        true
    }

    /// The dimensions as key=value text.
    pub fn describe(&self) -> String {
        format!(
            "l1={} w1={} gap={} l2={} w2={} gnd={} feed={} h1={} h2={} er1={} er2={}",
            self.l1,
            self.w1,
            self.gap,
            self.l2,
            self.w2,
            self.gnd,
            self.feed,
            self.h1,
            self.h2,
            self.er1,
            self.er2
        )
    }

    pub fn model(&self) -> Result<Model, String> {
        let c = *self;
        if c.l1 <= 0.0 || c.w1 <= 0.0 || c.l2 <= 0.0 || c.w2 <= 0.0 || c.gap <= 0.0 {
            return Err("stacked_patch: sizes must be positive".into());
        }
        if c.w2.max(c.l2).max(c.w1).max(c.l1) > c.gnd {
            return Err("stacked_patch: a patch is larger than the ground (gnd)".into());
        }
        if c.feed + c.ptfe_r >= c.l1 / 2.0 {
            return Err("stacked_patch: the feed is off the driven patch".into());
        }
        let m = |v: f64| v * MM;
        let g = c.gnd / 2.0;
        let fy = -c.feed;
        let z_par = c.h1 + c.gap;
        let top = z_par + c.h2;
        let dbox = |lo: [f64; 3], hi: [f64; 3], er: f64, tand: f64| Solid {
            shape: Shape::Box {
                lo: lo.map(m),
                hi: hi.map(m),
            },
            fill: Fill::Dielectric { er, tand },
        };
        let cyl = |r: f64, z0: f64, z1: f64, fill: Fill| Solid {
            shape: Shape::Cyl {
                axis: 2,
                c: [0.0, m(fy)],
                r: m(r),
                lo: m(z0),
                hi: m(z1),
            },
            fill,
        };
        let rect = |z: f64,
                    x0: f64,
                    y0: f64,
                    x1: f64,
                    y1: f64,
                    net: u32,
                    holes: Vec<([f64; 2], [f64; 2], f64)>| Sheet {
            axis: 2,
            at: m(z),
            poly: vec![
                [m(x0), m(y0)],
                [m(x1), m(y0)],
                [m(x1), m(y1)],
                [m(x0), m(y1)],
            ],
            holes,
            disc: None,
            net,
        };
        let wall = 0.3;
        let mut solids = vec![
            dbox([-g, -g, 0.0], [g, g, c.h1], c.er1, c.tand1),
            dbox([-g, -g, z_par], [g, g, top], c.er2, c.tand2),
        ];
        // The connector's outside: a bare coax's shell, or the SMA's flange
        // (its four mounting holes cut by air after it) and threaded body.
        let (flange, half, body_r, hole_r, hole_at) = (1.6, 6.35, 3.175, 1.3, 4.3);
        if c.sma {
            solids.push(Solid {
                shape: Shape::Box {
                    lo: [m(-half), m(fy - half), m(-flange)],
                    hi: [m(half), m(fy + half), 0.0],
                },
                fill: Fill::Pec { net: 0 },
            });
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                solids.push(Solid {
                    shape: Shape::Cyl {
                        axis: 2,
                        c: [m(sx * hole_at), m(fy + sy * hole_at)],
                        r: m(hole_r),
                        lo: m(-flange),
                        hi: 0.0,
                    },
                    fill: Fill::Dielectric { er: 1.0, tand: 0.0 },
                });
            }
            solids.push(cyl(body_r, -c.coax, -flange, Fill::Pec { net: 0 }));
        } else {
            solids.push(cyl(c.ptfe_r + wall, -c.coax, 0.0, Fill::Pec { net: 0 }));
        }
        solids.extend([
            // PTFE and the pin (up through the laminate).
            cyl(
                c.ptfe_r,
                -c.coax,
                0.0,
                Fill::Dielectric {
                    er: c.er_ptfe,
                    tand: 0.0002,
                },
            ),
            cyl(c.pin_r, -c.coax, c.h1, Fill::Pec { net: 1 }),
        ]);
        let hole = vec![([0.0, m(fy)], [0.0, m(fy)], m(c.ptfe_r))];
        let sheets = vec![
            rect(0.0, -g, -g, g, g, 0, hole),
            rect(
                c.h1,
                -c.w1 / 2.0,
                -c.l1 / 2.0,
                c.w1 / 2.0,
                c.l1 / 2.0,
                1,
                Vec::new(),
            ),
            rect(
                z_par,
                -c.w2 / 2.0,
                -c.l2 / 2.0,
                c.w2 / 2.0,
                c.l2 / 2.0,
                2,
                Vec::new(),
            ),
        ];
        let a = c.air;
        Ok(Model {
            lo: [m(-g - a), m(-g - a), m(-c.coax - a)],
            hi: [m(g + a), m(g + a), m(top + a)],
            walls: [Wall::Radiation; 6],
            er: 1.0,
            solids,
            sheets,
            ports: Vec::new(),
            copper: None,
            lumped: vec![fem3d::Lumped {
                name: "SMA".into(),
                axis: 2,
                z: m(-c.coax),
                // Across the coax's mouth, the pin's centre into the
                // shell's wall, current along x (as the RHCP benchmark).
                lo: [0.0, m(fy - 0.25)],
                hi: [m(c.ptfe_r + wall / 2.0), m(fy + 0.25)],
                dir: 0,
                r: 50.0,
            }],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_dimensions_are_sane() {
        let s = StackedPatch::for_band(3.8, 4.2);
        // Driven patch near 19 mm on RO4350B at 4 GHz, parasitic larger.
        assert!(s.l1 > 16.0 && s.l1 < 21.0, "{s:?}");
        assert!(s.l2 > s.l1 && s.l2 < 37.0, "{s:?}");
        assert!(s.gnd >= s.l2, "{s:?}");
        let m = s.model().unwrap();
        assert_eq!(m.sheets.len(), 3);
        assert_eq!(m.lumped.len(), 1);
        // The SMA's PTFE makes a 48-50 ohm coax.
        let z = 60.0 / s.er_ptfe.sqrt() * (s.ptfe_r / s.pin_r).ln();
        assert!((z - 49.0).abs() < 2.0, "{z}");
    }
}
