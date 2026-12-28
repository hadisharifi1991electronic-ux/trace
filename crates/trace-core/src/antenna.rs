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
    /// The parasitic and its cover board (false: a plain probe-fed patch).
    pub parasitic: bool,
    /// Four nylon M3 screws with spacers at the corners holding the cover
    /// board (spacer radius, screw radius, nylon εr, centre in from the
    /// board's edge).
    pub standoffs: bool,
    pub standoff_r: f64,
    pub screw_r: f64,
    pub er_nylon: f64,
    pub standoff_in: f64,
    /// Fed from the board's edge (an end-launch connector: a lumped port
    /// at the edge) by a 50 ohm line `wf` wide into a notch `inset` deep,
    /// `notch` clear each side, instead of the SMA's pin from below.
    pub edge: bool,
    pub inset: f64,
    pub notch: f64,
    pub wf: f64,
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
            parasitic: true,
            standoffs: true,
            standoff_r: 2.75,
            screw_r: 1.5,
            er_nylon: 3.2,
            standoff_in: 3.5,
            edge: false,
            inset: r1(inset_for(l1, edge_resistance(w1, h1, lam), 50.0)),
            notch: 1.0,
            wf: (microstrip_width(50.0, er1, h1) * 100.0).round() / 100.0,
        }
    }

    /// A plain probe-fed patch for `f_ghz` on RO4350B 1.524 mm: the
    /// stacked patch's driven half, its length for the frequency itself
    /// and the probe where the cavity model gives 50 ohm.
    pub fn probe_patch(f_ghz: f64) -> StackedPatch {
        let lam = C0 / (f_ghz * 1e9) * 1e3;
        let (er, h) = (3.66, 1.524);
        let (l, w) = patch_size(f_ghz, er, h);
        // The formula's length rings low with a probe: by 3.3 and 5.9% at
        // 2.45 and 5.8 GHz in openEMS, by 6.0 and 4.8% here.
        // Less on an electrically thick board: at 8 GHz (h 0.041 of a
        // wavelength) all of it rang 6% high, none of it 3.8% low.
        let l = l * (0.95 + 3.0 * (h / lam - 0.031).clamp(0.0, 0.01));
        StackedPatch {
            l1: r1(l),
            w1: r1(w),
            feed: r1(l / 2.0 - inset_for(l, edge_resistance(w, h, lam), 50.0)),
            gnd: (w.max(l) + 0.2 * lam).round(),
            air: (0.25 * lam).round(),
            parasitic: false,
            ..StackedPatch::for_band(f_ghz, f_ghz)
        }
    }

    pub const KEYS: &'static [&'static str] = &[
        "er1",
        "tand1",
        "h1",
        "l1",
        "w1",
        "gap",
        "er2",
        "tand2",
        "h2",
        "l2",
        "w2",
        "gnd",
        "feed",
        "pin_r",
        "ptfe_r",
        "er_ptfe",
        "coax",
        "air",
        "sma",
        "parasitic",
        "standoffs",
        "standoff_r",
        "screw_r",
        "er_nylon",
        "standoff_in",
        "edge",
        "inset",
        "notch",
        "wf",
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
            "parasitic" => {
                self.parasitic = v != 0.0;
                return true;
            }
            "standoffs" => {
                self.standoffs = v != 0.0;
                return true;
            }
            "standoff_r" => &mut self.standoff_r,
            "screw_r" => &mut self.screw_r,
            "er_nylon" => &mut self.er_nylon,
            "standoff_in" => &mut self.standoff_in,
            "edge" => {
                self.edge = v != 0.0;
                return true;
            }
            "inset" => &mut self.inset,
            "notch" => &mut self.notch,
            "wf" => &mut self.wf,
            _ => return false,
        };
        *f = v;
        true
    }

    /// The dimensions as key=value text.
    pub fn describe(&self) -> String {
        if self.edge {
            return format!(
                "edge-fed: l1={} w1={} gap={} l2={} w2={} gnd={} inset={} notch={} wf={} h1={} h2={} er1={} er2={}",
                self.l1,
                self.w1,
                self.gap,
                self.l2,
                self.w2,
                self.gnd,
                self.inset,
                self.notch,
                self.wf,
                self.h1,
                self.h2,
                self.er1,
                self.er2
            );
        }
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
        let (pw, pl) = if c.parasitic {
            (c.w2, c.l2)
        } else {
            (0.0, 0.0)
        };
        if pw.max(pl).max(c.w1).max(c.l1) > c.gnd {
            return Err("stacked_patch: a patch is larger than the ground (gnd)".into());
        }
        if c.parasitic && c.standoffs {
            let at = c.gnd / 2.0 - c.standoff_in;
            let clear = |w: f64, l: f64| {
                let (dx, dy) = ((at - w / 2.0).max(0.0), (at - l / 2.0).max(0.0));
                (dx * dx + dy * dy).sqrt() > c.standoff_r
            };
            if !clear(c.w1, c.l1) || !clear(c.w2, c.l2) || c.standoff_in < c.standoff_r {
                return Err(
                    "stacked_patch: the corner standoffs hit a patch or the board edge (gnd, standoff_in)"
                        .into(),
                );
            }
        }
        if c.edge {
            if c.inset <= 0.0
                || c.inset >= c.l1
                || c.wf <= 0.0
                || c.wf / 2.0 + c.notch >= c.w1 / 2.0
            {
                return Err(
                    "stacked_patch: the feed's notch is larger than the driven patch".into(),
                );
            }
        } else if c.feed + c.ptfe_r >= c.l1 / 2.0 {
            return Err("stacked_patch: the feed is off the driven patch".into());
        }
        let m = |v: f64| v * MM;
        let g = c.gnd / 2.0;
        let fy = -c.feed;
        let z_par = c.h1 + c.gap;
        let top = if c.parasitic { z_par + c.h2 } else { c.h1 };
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
        let mut solids = vec![dbox([-g, -g, 0.0], [g, g, c.h1], c.er1, c.tand1)];
        if c.parasitic {
            solids.push(dbox([-g, -g, z_par], [g, g, top], c.er2, c.tand2));
        }
        // The connector's outside: a bare coax's shell, or the SMA's flange
        // (its four mounting holes cut by air after it) and threaded body.
        let (flange, half, body_r, hole_r, hole_at) = (1.6, 6.35, 3.175, 1.3, 4.3);
        if c.edge {
            // No connector under the board: the edge port stands for it.
        } else if c.sma {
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
        let probe = [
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
        ];
        let mut hole = Vec::new();
        if !c.edge {
            solids.extend(probe);
            hole.push(([0.0, m(fy)], [0.0, m(fy)], m(c.ptfe_r)));
        }
        // The cover board held by four nylon M3 screws through spacers at
        // the corners: screw head under the ground, spacer in the gap, nut
        // on the cover; the ground has a clearance hole for each screw.
        if c.parasitic && c.standoffs {
            let at = g - c.standoff_in;
            let nylon = Fill::Dielectric {
                er: c.er_nylon,
                tand: 0.015,
            };
            let post = |x: f64, y: f64, r: f64, z0: f64, z1: f64| Solid {
                shape: Shape::Cyl {
                    axis: 2,
                    c: [m(x), m(y)],
                    r: m(r),
                    lo: m(z0),
                    hi: m(z1),
                },
                fill: nylon,
            };
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let (x, y) = (sx * at, sy * at);
                // Head (as thick as the SMA's flange), spacer, nut, screw.
                solids.push(post(x, y, c.standoff_r, -1.6, 0.0));
                solids.push(post(x, y, c.standoff_r, c.h1, z_par));
                solids.push(post(x, y, c.standoff_r, top, top + 2.4));
                solids.push(post(x, y, c.screw_r, 0.0, top));
                hole.push(([m(x), m(y)], [m(x), m(y)], m(c.screw_r + 0.1)));
            }
        }
        // The driven patch: with the edge feed, notched round the line.
        let (x0, x1, py, py1) = (-c.w1 / 2.0, c.w1 / 2.0, -c.l1 / 2.0, c.l1 / 2.0);
        let driven = if c.edge {
            let (n, ins) = (c.wf / 2.0 + c.notch, py + c.inset);
            Sheet {
                axis: 2,
                at: m(c.h1),
                poly: [
                    [x0, py],
                    [-n, py],
                    [-n, ins],
                    [n, ins],
                    [n, py],
                    [x1, py],
                    [x1, py1],
                    [x0, py1],
                ]
                .iter()
                .map(|p| [m(p[0]), m(p[1])])
                .collect(),
                holes: Vec::new(),
                disc: None,
                net: 1,
            }
        } else {
            rect(c.h1, x0, py, x1, py1, 1, Vec::new())
        };
        let mut sheets = vec![
            rect(0.0, -g, -g, g, g, 0, hole),
            driven,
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
        if !c.parasitic {
            sheets.pop();
        }
        let a = c.air;
        let lumped = if c.edge {
            // The line from the board's edge into the notch, the port across
            // its end from the ground up to it (an end-launch connector).
            sheets.push(rect(
                c.h1,
                -c.wf / 2.0,
                -g,
                c.wf / 2.0,
                py + c.inset,
                1,
                Vec::new(),
            ));
            if c.sma {
                // An end-launch SMA jack on the board's edge: a 9.5 mm square
                // flange 1.6 mm thick against the edge (the ground plane
                // meets it), the coax (shell, PTFE) `coax` long out along
                // -y, and its pin lying on the line for `tab` mm. The pin's
                // axis sits a little under pin_r above the copper, so it
                // cuts into the line rather than only touching it.
                let (fl, half, tab) = (1.6, 4.75, 2.0);
                let zc = c.h1 + 0.8 * c.pin_r;
                let ycyl = |r: f64, y0: f64, y1: f64, fill: Fill| Solid {
                    shape: Shape::Cyl {
                        axis: 1,
                        c: [0.0, m(zc)],
                        r: m(r),
                        lo: m(y0),
                        hi: m(y1),
                    },
                    fill,
                };
                let y_end = -g - fl - c.coax;
                solids.push(Solid {
                    shape: Shape::Box {
                        lo: [m(-half), m(-g - fl), m(zc - half)],
                        hi: [m(half), m(-g), m(zc + half)],
                    },
                    fill: Fill::Pec { net: 0 },
                });
                solids.push(ycyl(c.ptfe_r + wall, y_end, -g - fl, Fill::Pec { net: 0 }));
                solids.push(ycyl(
                    c.ptfe_r,
                    y_end,
                    -g,
                    Fill::Dielectric {
                        er: c.er_ptfe,
                        tand: 0.0002,
                    },
                ));
                solids.push(ycyl(c.pin_r, y_end, -g + tab, Fill::Pec { net: 1 }));
                // The solder under the pin's tab, down onto the line: the pin
                // alone dips only 0.2 pin_r under the copper, and the round
                // metal's snapping could lift it clear (S11 0 dB: an open
                // feed, at some meshes only).
                solids.push(Solid {
                    shape: Shape::Box {
                        lo: [m(-0.8 * c.pin_r), m(-g), m(c.h1 - 0.1)],
                        hi: [m(0.8 * c.pin_r), m(-g + tab), m(zc)],
                    },
                    fill: Fill::Pec { net: 1 },
                });
                fem3d::Lumped {
                    film: false,
                    name: "SMA".into(),
                    axis: 1,
                    z: m(y_end),
                    // (x, z): across the coax's mouth, the pin's centre into
                    // the shell's wall, current along x.
                    lo: [0.0, m(zc - 0.25)],
                    hi: [m(c.ptfe_r + wall / 2.0), m(zc + 0.25)],
                    dir: 0,
                    r: 50.0,
                }
            } else {
                fem3d::Lumped {
                    film: false,
                    name: "Edge".into(),
                    axis: 1,
                    z: m(-g),
                    lo: [m(-c.wf / 2.0), 0.0],
                    hi: [m(c.wf / 2.0), m(c.h1)],
                    dir: 1,
                    r: 50.0,
                }
            }
        } else {
            fem3d::Lumped {
                film: false,
                name: "SMA".into(),
                axis: 2,
                z: m(-c.coax),
                // Across the coax's mouth, the pin's centre into the
                // shell's wall, current along x (as the RHCP benchmark).
                lo: [0.0, m(fy - 0.25)],
                hi: [m(c.ptfe_r + wall / 2.0), m(fy + 0.25)],
                dir: 0,
                r: 50.0,
            }
        };
        // Below the ground: the connector, or only the screws' heads.
        // (An end-launch flange reaches 4.75 mm under the pin's axis.)
        let bottom = match (c.edge, c.parasitic && c.standoffs) {
            (false, _) => c.coax,
            (true, heads) => {
                let heads: f64 = if heads { 1.6 } else { 0.0 };
                let flange = if c.sma {
                    4.75 - c.h1 - 0.8 * c.pin_r
                } else {
                    0.0
                };
                heads.max(flange)
            }
        };
        // The end-launch connector sticks out past the board's -y edge.
        let front = if c.edge && c.sma { 1.6 + c.coax } else { 0.0 };
        Ok(Model {
            spec_ghz: None,
            lo: [m(-g - a), m(-g - front - a), m(-bottom - a)],
            hi: [m(g + a), m(g + a), m(top + a)],
            walls: [Wall::Radiation; 6],
            er: 1.0,
            solids,
            sheets,
            ports: Vec::new(),
            copper: None,
            lumped: vec![lumped],
        })
    }
}

/// Rounds to 0.1 mm.
fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// A rectangular patch's length (resonant) and width, mm, for `f_ghz` on
/// εr, h mm (transmission-line model: Hammerstad's fringe extension).
pub fn patch_size(f_ghz: f64, er: f64, h: f64) -> (f64, f64) {
    let lam = C0 / (f_ghz * 1e9) * 1e3;
    let w = 0.5 * lam * (2.0 / (er + 1.0)).sqrt();
    let eeff = (er + 1.0) / 2.0 + (er - 1.0) / 2.0 / (1.0 + 12.0 * h / w).sqrt();
    let dl = 0.412 * h * (eeff + 0.3) * (w / h + 0.264) / ((eeff - 0.258) * (w / h + 0.8));
    (0.5 * lam / eeff.sqrt() - 2.0 * dl, w)
}

/// A patch's input resistance at its radiating edge (ohm): one slot's
/// conductance G1 (Balanis), the far slot's mutual part taken as 0.3 G1.
pub fn edge_resistance(w: f64, h: f64, lam: f64) -> f64 {
    let k0h = 2.0 * std::f64::consts::PI * h / lam;
    let g1 = w / (120.0 * lam) * (1.0 - k0h * k0h / 24.0);
    1.0 / (2.0 * g1 * 1.3)
}

/// How far in from the edge (mm) a patch of length `l` reads `r` ohm,
/// given `r_edge` at the edge (cos² law).
pub fn inset_for(l: f64, r_edge: f64, r: f64) -> f64 {
    l / std::f64::consts::PI * (r / r_edge).clamp(0.0, 1.0).sqrt().acos()
}

/// A microstrip's width (mm) for `z0` ohm on εr, h mm (Hammerstad).
pub fn microstrip_width(z0: f64, er: f64, h: f64) -> f64 {
    let a = z0 / 60.0 * ((er + 1.0) / 2.0).sqrt() + (er - 1.0) / (er + 1.0) * (0.23 + 0.11 / er);
    let wh = 8.0 * a.exp() / ((2.0 * a).exp() - 2.0);
    let wh = if wh < 2.0 {
        wh
    } else {
        let b = 377.0 * std::f64::consts::PI / (2.0 * z0 * er.sqrt());
        2.0 / std::f64::consts::PI
            * (b - 1.0 - (2.0 * b - 1.0).ln()
                + (er - 1.0) / (2.0 * er) * ((b - 1.0).ln() + 0.39 - 0.61 / er))
    };
    wh * h
}

pub(crate) fn dbox(lo: [f64; 3], hi: [f64; 3], er: f64, tand: f64) -> Solid {
    Solid {
        shape: Shape::Box {
            lo: lo.map(|v| v * MM),
            hi: hi.map(|v| v * MM),
        },
        fill: Fill::Dielectric { er, tand },
    }
}

pub(crate) fn rod(r: f64, z0: f64, z1: f64, net: u32) -> Solid {
    Solid {
        shape: Shape::Cyl {
            axis: 2,
            c: [0.0, 0.0],
            r: r * MM,
            lo: z0 * MM,
            hi: z1 * MM,
        },
        fill: Fill::Pec { net },
    }
}

pub(crate) fn sheet(z: f64, poly: &[[f64; 2]], net: u32) -> Sheet {
    Sheet {
        axis: 2,
        at: z * MM,
        poly: poly.iter().map(|p| [p[0] * MM, p[1] * MM]).collect(),
        holes: Vec::new(),
        disc: None,
        net,
    }
}

/// An inset-fed microstrip patch, mm: the board centred on the patch, a
/// 50 ohm line from the board's edge (-y) into a notch, a lumped port at
/// the edge from the ground to the line.
#[derive(Clone, Copy, Debug)]
pub struct InsetPatch {
    pub er: f64,
    pub tand: f64,
    pub h: f64,
    /// Patch length (y, resonant) and width (x).
    pub l: f64,
    pub w: f64,
    /// Inset depth, the notch's gap each side of the line, the line's
    /// width and its length from the board's edge to the patch.
    pub inset: f64,
    pub gap: f64,
    pub wf: f64,
    pub lf: f64,
    /// Board margin beyond the patch on the other three sides.
    pub margin: f64,
    pub air: f64,
}

impl InsetPatch {
    /// Starting dimensions for `f_ghz` on εr (tan δ), h mm.
    pub fn for_freq(f_ghz: f64, er: f64, tand: f64, h: f64) -> InsetPatch {
        let lam = C0 / (f_ghz * 1e9) * 1e3;
        let (l, w) = patch_size(f_ghz, er, h);
        let wf = microstrip_width(50.0, er, h);
        InsetPatch {
            er,
            tand,
            h,
            l: r1(l),
            w: r1(w),
            inset: r1(inset_for(l, edge_resistance(w, h, lam), 50.0)),
            gap: r1((wf / 2.0).max(0.3)),
            wf: (wf * 100.0).round() / 100.0,
            lf: r1(0.1 * lam),
            margin: r1(0.1 * lam),
            air: (0.25 * lam).round(),
        }
    }

    pub const KEYS: &'static [&'static str] = &[
        "er", "tand", "h", "l", "w", "inset", "gap", "wf", "lf", "margin", "air",
    ];

    pub fn set(&mut self, key: &str, v: f64) -> bool {
        let f = match key {
            "er" => &mut self.er,
            "tand" => &mut self.tand,
            "h" => &mut self.h,
            "l" => &mut self.l,
            "w" => &mut self.w,
            "inset" => &mut self.inset,
            "gap" => &mut self.gap,
            "wf" => &mut self.wf,
            "lf" => &mut self.lf,
            "margin" => &mut self.margin,
            "air" => &mut self.air,
            _ => return false,
        };
        *f = v;
        true
    }

    pub fn describe(&self) -> String {
        format!(
            "l={} w={} inset={} gap={} wf={} lf={} margin={} h={} er={} tand={} air={}",
            self.l,
            self.w,
            self.inset,
            self.gap,
            self.wf,
            self.lf,
            self.margin,
            self.h,
            self.er,
            self.tand,
            self.air
        )
    }

    pub fn model(&self) -> Result<Model, String> {
        let c = *self;
        if c.l <= 0.0 || c.w <= 0.0 || c.wf <= 0.0 || c.h <= 0.0 {
            return Err("patch_inset: sizes must be positive".into());
        }
        if c.inset >= c.l || c.wf / 2.0 + c.gap >= c.w / 2.0 {
            return Err("patch_inset: the notch is larger than the patch".into());
        }
        let (x0, x1, py, top) = (-c.w / 2.0, c.w / 2.0, -c.l / 2.0, c.l / 2.0);
        let (bx, by0, by1) = (c.w / 2.0 + c.margin, py - c.lf, top + c.margin);
        let (n, ins) = (c.wf / 2.0 + c.gap, py + c.inset);
        let patch = sheet(
            c.h,
            &[
                [x0, py],
                [-n, py],
                [-n, ins],
                [n, ins],
                [n, py],
                [x1, py],
                [x1, top],
                [x0, top],
            ],
            1,
        );
        let a = c.air;
        Ok(Model {
            spec_ghz: None,
            lo: [(-bx - a) * MM, (by0 - a) * MM, (-a) * MM],
            hi: [(bx + a) * MM, (by1 + a) * MM, (c.h + a) * MM],
            walls: [Wall::Radiation; 6],
            er: 1.0,
            solids: vec![dbox([-bx, by0, 0.0], [bx, by1, c.h], c.er, c.tand)],
            sheets: vec![
                sheet(0.0, &[[-bx, by0], [bx, by0], [bx, by1], [-bx, by1]], 0),
                patch,
                sheet(
                    c.h,
                    &[
                        [-c.wf / 2.0, by0],
                        [c.wf / 2.0, by0],
                        [c.wf / 2.0, ins],
                        [-c.wf / 2.0, ins],
                    ],
                    1,
                ),
            ],
            ports: Vec::new(),
            copper: None,
            lumped: vec![fem3d::Lumped {
                film: false,
                name: "P1".into(),
                axis: 1,
                z: by0 * MM,
                // (x, z): the line's width, from the ground up to it.
                lo: [-c.wf / 2.0 * MM, 0.0],
                hi: [c.wf / 2.0 * MM, c.h * MM],
                dir: 1,
                r: 50.0,
            }],
        })
    }
}

/// A centre-fed wire dipole along z, mm: two rods, a lumped 50 ohm port
/// across the gap between them.
#[derive(Clone, Copy, Debug)]
pub struct Dipole {
    pub len: f64,
    pub r: f64,
    pub gap: f64,
    pub air: f64,
}

impl Dipole {
    /// 0.455 λ overall (a thin rod's end effect: the public HFSS dipole
    /// tuned to 56.825 mm at 2.4 GHz), 0.5 mm radius.
    pub fn for_freq(f_ghz: f64) -> Dipole {
        let lam = C0 / (f_ghz * 1e9) * 1e3;
        Dipole {
            len: r1(0.455 * lam),
            r: 0.5,
            gap: 1.0,
            air: (0.25 * lam).round(),
        }
    }

    pub const KEYS: &'static [&'static str] = &["len", "r", "gap", "air"];

    pub fn set(&mut self, key: &str, v: f64) -> bool {
        let f = match key {
            "len" => &mut self.len,
            "r" => &mut self.r,
            "gap" => &mut self.gap,
            "air" => &mut self.air,
            _ => return false,
        };
        *f = v;
        true
    }

    pub fn describe(&self) -> String {
        format!(
            "len={} r={} gap={} air={}",
            self.len, self.r, self.gap, self.air
        )
    }

    pub fn model(&self) -> Result<Model, String> {
        let c = *self;
        if c.len <= c.gap || c.r <= 0.0 || c.gap <= 0.0 {
            return Err("dipole: len > gap > 0 and r > 0".into());
        }
        let (half, a) = (c.len / 2.0, c.air);
        Ok(Model {
            spec_ghz: None,
            lo: [(-c.r - a) * MM, (-c.r - a) * MM, (-half - a) * MM],
            hi: [(c.r + a) * MM, (c.r + a) * MM, (half + a) * MM],
            walls: [Wall::Radiation; 6],
            er: 1.0,
            solids: vec![
                rod(c.r, -half, -c.gap / 2.0, 0),
                rod(c.r, c.gap / 2.0, half, 1),
            ],
            sheets: Vec::new(),
            ports: Vec::new(),
            copper: None,
            lumped: vec![fem3d::Lumped {
                film: false,
                name: "P1".into(),
                axis: 0,
                z: 0.0,
                lo: [-c.r * MM, -c.gap / 2.0 * MM],
                hi: [c.r * MM, c.gap / 2.0 * MM],
                dir: 1,
                r: 50.0,
            }],
        })
    }
}

/// A quarter-wave monopole on a square ground plane, mm: a rod up from
/// `gap` over the ground, a lumped 50 ohm port across the gap.
#[derive(Clone, Copy, Debug)]
pub struct Monopole {
    pub len: f64,
    pub r: f64,
    pub gap: f64,
    pub gnd: f64,
    pub air: f64,
}

impl Monopole {
    /// 0.235 λ tall, 0.5 mm radius, a ground half a wavelength square.
    pub fn for_freq(f_ghz: f64) -> Monopole {
        let lam = C0 / (f_ghz * 1e9) * 1e3;
        Monopole {
            len: r1(0.235 * lam),
            r: 0.5,
            gap: 1.0,
            gnd: r1(0.5 * lam),
            air: (0.25 * lam).round(),
        }
    }

    pub const KEYS: &'static [&'static str] = &["len", "r", "gap", "gnd", "air"];

    pub fn set(&mut self, key: &str, v: f64) -> bool {
        let f = match key {
            "len" => &mut self.len,
            "r" => &mut self.r,
            "gap" => &mut self.gap,
            "gnd" => &mut self.gnd,
            "air" => &mut self.air,
            _ => return false,
        };
        *f = v;
        true
    }

    pub fn describe(&self) -> String {
        format!(
            "len={} r={} gap={} gnd={} air={}",
            self.len, self.r, self.gap, self.gnd, self.air
        )
    }

    pub fn model(&self) -> Result<Model, String> {
        let c = *self;
        if c.len <= c.gap || c.r <= 0.0 || c.gap <= 0.0 || c.gnd <= 2.0 * c.r {
            return Err("monopole: len > gap > 0, r > 0, gnd > 2r".into());
        }
        let (g, a) = (c.gnd / 2.0, c.air);
        Ok(Model {
            spec_ghz: None,
            lo: [(-g - a) * MM, (-g - a) * MM, (-a) * MM],
            hi: [(g + a) * MM, (g + a) * MM, (c.len + a) * MM],
            walls: [Wall::Radiation; 6],
            er: 1.0,
            solids: vec![rod(c.r, c.gap, c.len, 1)],
            sheets: vec![sheet(0.0, &[[-g, -g], [g, -g], [g, g], [-g, g]], 0)],
            ports: Vec::new(),
            copper: None,
            lumped: vec![fem3d::Lumped {
                film: false,
                name: "P1".into(),
                axis: 0,
                z: 0.0,
                // (y, z): across the rod, from the ground up to it.
                lo: [-c.r * MM, 0.0],
                hi: [c.r * MM, c.gap * MM],
                dir: 1,
                r: 50.0,
            }],
        })
    }
}

/// KEYS, `set`, `get` and `describe` for an antenna of plain f64 fields.
macro_rules! keyed {
    ($t:ty { $($f:ident),* $(,)? }) => {
        impl $t {
            pub const KEYS: &'static [&'static str] = &[$(stringify!($f)),*];

            pub fn set(&mut self, key: &str, v: f64) -> bool {
                match key {
                    $(stringify!($f) => self.$f = v,)*
                    _ => return false,
                }
                true
            }

            pub fn get(&self, key: &str) -> Option<f64> {
                match key {
                    $(stringify!($f) => Some(self.$f),)*
                    _ => None,
                }
            }

            pub fn describe(&self) -> String {
                let v: Vec<String> = vec![$(format!("{}={}", stringify!($f), self.$f)),*];
                v.join(" ")
            }
        }
    };
}

/// A planar inverted-F antenna, mm: a plate `hp` over a ground plane at
/// one end of the ground, shorted to it by a strip `ws` wide at the
/// plate's corner, fed by a strip `fd` from the short with a lumped 50 ohm
/// port across its bottom `gap`. Air between plate and ground.
#[derive(Clone, Copy, Debug)]
pub struct Pifa {
    /// Plate length (x, along the ground's end) and width (y).
    pub l: f64,
    pub w: f64,
    pub hp: f64,
    /// Shorting strip and feed strip widths, the feed's distance from the
    /// short (centre to centre) and the port's gap over the ground.
    pub ws: f64,
    pub wfd: f64,
    pub fd: f64,
    pub gap: f64,
    /// Ground plane size (x, y).
    pub gx: f64,
    pub gy: f64,
    pub air: f64,
}

keyed!(Pifa {
    l,
    w,
    hp,
    ws,
    wfd,
    fd,
    gap,
    gx,
    gy,
    air
});

impl Pifa {
    /// l + w + hp - ws = 0.293 λ (FEM at 350k unknowns: 0.28 λ read 2.58
    /// GHz for 2.45), the plate 2.5:1, 0.057 λ high (at 0.03 λ a 12 ohm
    /// input and a -4 dB dip wherever the feed sat), on a 0.4 x 0.8 λ
    /// ground (a phone board). The strips and the gap scale too: at a
    /// fixed 2, 1 and 1 mm a 5.8 GHz one read 6.41 GHz.
    pub fn for_freq(f_ghz: f64) -> Pifa {
        let lam = C0 / (f_ghz * 1e9) * 1e3;
        let hp = r1(0.057 * lam);
        let r2 = |v: f64| (v * 100.0).round() / 100.0;
        let ws = r2((0.0163 * lam).max(0.3));
        let thin = r2((0.0082 * lam).max(0.2));
        let lw = 0.293 * lam - hp + ws;
        Pifa {
            l: r1(lw / 1.4),
            w: r1(lw * 0.4 / 1.4),
            hp,
            ws,
            wfd: thin,
            fd: r1(0.04 * lam),
            gap: thin,
            gx: r1(0.4 * lam),
            gy: r1(0.8 * lam),
            air: (0.25 * lam).round(),
        }
    }

    pub fn model(&self) -> Result<Model, String> {
        let c = *self;
        if c.l <= 0.0 || c.w <= 0.0 || c.hp <= c.gap || c.gap <= 0.0 {
            return Err("pifa: sizes must be positive, hp > gap".into());
        }
        if c.ws > c.w || c.wfd > c.w || c.fd <= (c.ws + c.wfd) / 2.0 || c.fd >= c.l {
            return Err("pifa: the feed must sit on the plate, clear of the short".into());
        }
        if c.l > c.gx || c.w > c.gy {
            return Err("pifa: the plate is larger than the ground".into());
        }
        let (gx, gy, a) = (c.gx / 2.0, c.gy / 2.0, c.air);
        // The plate along the ground's +y end, the short at its -x end.
        let (x0, y1) = (-c.l / 2.0, gy);
        let y0 = y1 - c.w;
        let xs = x0 + c.ws / 2.0;
        let xf = xs + c.fd;
        let (fy0, fy1) = (y1 - c.wfd, y1);
        // A vertical strip in the plane x = at, (y, z) corners.
        let wall = |at: f64, ylo: f64, yhi: f64, zlo: f64, zhi: f64| Sheet {
            axis: 0,
            at: at * MM,
            poly: [[ylo, zlo], [yhi, zlo], [yhi, zhi], [ylo, zhi]]
                .iter()
                .map(|p| [p[0] * MM, p[1] * MM])
                .collect(),
            holes: Vec::new(),
            disc: None,
            net: 1,
        };
        Ok(Model {
            spec_ghz: None,
            lo: [(-gx - a) * MM, (-gy - a) * MM, (-a) * MM],
            hi: [(gx + a) * MM, (gy + a) * MM, (c.hp + a) * MM],
            walls: [Wall::Radiation; 6],
            er: 1.0,
            solids: Vec::new(),
            sheets: vec![
                sheet(0.0, &[[-gx, -gy], [gx, -gy], [gx, gy], [-gx, gy]], 0),
                sheet(c.hp, &[[x0, y0], [-x0, y0], [-x0, y1], [x0, y1]], 1),
                wall(xs, y1 - c.ws, y1, 0.0, c.hp),
                wall(xf, fy0, fy1, c.gap, c.hp),
            ],
            ports: Vec::new(),
            copper: None,
            lumped: vec![fem3d::Lumped {
                film: false,
                name: "P1".into(),
                axis: 0,
                z: xf * MM,
                // (y, z): the feed strip's width, from the ground up to it.
                lo: [fy0 * MM, 0.0],
                hi: [fy1 * MM, c.gap * MM],
                dir: 1,
                r: 50.0,
            }],
        })
    }
}

/// The effective permittivity of a line `w` wide on εr, `h` high.
fn microstrip_ee(er: f64, h: f64, w: f64) -> f64 {
    (er + 1.0) / 2.0 + (er - 1.0) / 2.0 / (1.0 + 12.0 * h / w).sqrt()
}

/// A microstrip-fed slot, mm: a slot `ls` x `ws` in the ground (z = 0)
/// along x, the line on top crossing it `off` from the slot's centre and
/// running `stub` past it (an open λg/4 stub), a lumped port at the
/// board's -y edge.
#[derive(Clone, Copy, Debug)]
pub struct Slot {
    pub er: f64,
    pub tand: f64,
    pub h: f64,
    pub ls: f64,
    pub ws: f64,
    pub off: f64,
    pub wf: f64,
    pub stub: f64,
    /// Board size (x, y).
    pub gx: f64,
    pub gy: f64,
    pub air: f64,
}

keyed!(Slot {
    er,
    tand,
    h,
    ls,
    ws,
    off,
    wf,
    stub,
    gx,
    gy,
    air
});

impl Slot {
    /// A half-wave slot fed 0.41 of its length off centre, where it reads
    /// about 50 ohm (670 at the centre, 230 at 0.3), the stub λg/4 with its
    /// open end's 0.44 h. The half wave is in 1 + (εr - 1) / 2 of the
    /// share exp(-h / ws) leaves: a wide slot's field reaches past a
    /// thin board (FEM on FR4 1.6 mm: 45.4 x 1.8 mm 2.317 GHz, 19.2 x 1.0
    /// mm 5.08 GHz, both within 1%).
    pub fn for_freq(f_ghz: f64, er: f64, tand: f64, h: f64) -> Slot {
        let lam = C0 / (f_ghz * 1e9) * 1e3;
        let ws = r1((0.015 * lam).max(1.0));
        let es = 1.0 + (er - 1.0) / 2.0 * (1.0 - (-h / ws).exp());
        let ls = 0.5 * lam / es.sqrt();
        let wf = microstrip_width(50.0, er, h);
        let ee = microstrip_ee(er, h, wf);
        Slot {
            er,
            tand,
            h,
            ls: r1(ls),
            ws,
            off: r1((0.41 * ls).min((ls - wf) / 2.0 - 0.5)),
            wf: (wf * 100.0).round() / 100.0,
            stub: r1(0.25 * lam / ee.sqrt() - 0.44 * h),
            gx: r1(ls + 0.3 * lam),
            gy: r1(0.6 * lam),
            air: (0.25 * lam).round(),
        }
    }

    pub fn model(&self) -> Result<Model, String> {
        let c = *self;
        if c.ls <= c.ws || c.ws <= 0.0 || c.wf <= 0.0 || c.h <= 0.0 || c.stub <= 0.0 {
            return Err("slot: sizes must be positive, ls > ws".into());
        }
        if c.off.abs() + c.wf / 2.0 >= c.ls / 2.0 || c.ls >= c.gx || c.stub + c.ws >= c.gy / 2.0 {
            return Err("slot: the feed must cross the slot, all on the board".into());
        }
        let (gx, gy, a) = (c.gx / 2.0, c.gy / 2.0, c.air);
        let r = c.ws / 2.0;
        let mut gnd = sheet(0.0, &[[-gx, -gy], [gx, -gy], [gx, gy], [-gx, gy]], 0);
        // A capsule: round ends, ls overall.
        gnd.holes = vec![(
            [(-c.ls / 2.0 + r) * MM, 0.0],
            [(c.ls / 2.0 - r) * MM, 0.0],
            r * MM,
        )];
        let (x0, x1) = (c.off - c.wf / 2.0, c.off + c.wf / 2.0);
        Ok(Model {
            spec_ghz: None,
            lo: [(-gx - a) * MM, (-gy - a) * MM, (-a) * MM],
            hi: [(gx + a) * MM, (gy + a) * MM, (c.h + a) * MM],
            walls: [Wall::Radiation; 6],
            er: 1.0,
            solids: vec![dbox([-gx, -gy, 0.0], [gx, gy, c.h], c.er, c.tand)],
            sheets: vec![
                gnd,
                sheet(c.h, &[[x0, -gy], [x1, -gy], [x1, c.stub], [x0, c.stub]], 1),
            ],
            ports: Vec::new(),
            copper: None,
            lumped: vec![fem3d::Lumped {
                film: false,
                name: "P1".into(),
                axis: 1,
                z: -gy * MM,
                lo: [x0 * MM, 0.0],
                hi: [x1 * MM, c.h * MM],
                dir: 1,
                r: 50.0,
            }],
        })
    }
}

/// An exponentially tapered slot (Vivaldi), mm: one metal layer on top of
/// the laminate, the slot opening from `w0` at the throat (y = 0) to
/// `wo` at the board's end (y = `lt`), a slotline back to a round cavity
/// `rc` at y = -`d`, a lumped port of `rp` ohm across the slotline halfway
/// from the cavity to the throat.
/// For a band upwards of f: the mouth about λ/2, the taper about λ. The
/// port is balanced and of 100 ohm, a slotline's own impedance: a
/// differential output drives it as it is, a 50 ohm cable through a balun.
#[derive(Clone, Copy, Debug)]
pub struct Vivaldi {
    pub er: f64,
    pub tand: f64,
    pub h: f64,
    pub lt: f64,
    pub wo: f64,
    pub w0: f64,
    pub d: f64,
    pub rc: f64,
    /// Metal beside the mouth and behind the cavity.
    pub margin: f64,
    /// The port's resistance, ohm.
    pub rp: f64,
    pub air: f64,
}

keyed!(Vivaldi {
    er,
    tand,
    h,
    lt,
    wo,
    w0,
    d,
    rc,
    margin,
    rp,
    air
});

/// Points along each side of the Vivaldi's taper.
const TAPER_STEPS: usize = 12;

impl Vivaldi {
    /// The throat 0.016 λ and the metal beside the mouth 0.15 λ wide. With
    /// 0.05 λ there the two arms rang as strips, S11 peaking every 1.1 GHz
    /// (-7 dB at best into any resistance); at 0.15 λ a 2.45 GHz design on
    /// FR4 1.6 mm reads -11 dB or better at 100 ohm from 2.7 to 5.7 GHz,
    /// -9 dB at 2.4.
    pub fn for_freq(f_ghz: f64, er: f64, tand: f64, h: f64) -> Vivaldi {
        let lam = C0 / (f_ghz * 1e9) * 1e3;
        let rc = r1(0.05 * lam);
        Vivaldi {
            er,
            tand,
            h,
            lt: r1(0.8 * lam),
            wo: r1(0.5 * lam),
            w0: r1((0.0163 * lam).max(0.3)),
            d: r1(rc + (0.04 * lam).max(1.5)),
            rc,
            margin: r1(0.15 * lam),
            rp: 100.0,
            air: (0.25 * lam).round(),
        }
    }

    pub fn model(&self) -> Result<Model, String> {
        let c = *self;
        if c.rp <= 0.0 || c.w0 <= 0.0 || c.wo <= c.w0 || c.lt <= 0.0 || c.rc <= c.w0 || c.h <= 0.0 {
            return Err("vivaldi: sizes must be positive, wo > w0, rc > w0".into());
        }
        if c.d <= c.rc + 1.0 {
            return Err("vivaldi: d must leave a slotline (d > rc + 1 mm)".into());
        }
        let bx = c.wo / 2.0 + c.margin;
        let (yb, yt) = (-c.d - c.rc - c.margin, c.lt);
        let rate = (c.wo / c.w0).ln() / c.lt;
        let half = |y: f64| c.w0 / 2.0 * (rate * y).exp();
        let n = TAPER_STEPS;
        // Points closer together at the throat, where the slot is narrow
        // (each edge sets the mesh beside it).
        let g: f64 = 3.0;
        let at = |i: usize| c.lt * ((g * i as f64 / n as f64).exp() - 1.0) / (g.exp() - 1.0);
        let mut poly = vec![[-bx, yb], [bx, yb], [bx, yt]];
        for i in (0..=n).rev() {
            let y = at(i);
            poly.push([half(y), y]);
        }
        poly.push([c.w0 / 2.0, -c.d]);
        poly.push([-c.w0 / 2.0, -c.d]);
        for i in 0..=n {
            let y = at(i);
            poly.push([-half(y), y]);
        }
        poly.push([-bx, yt]);
        let mut metal = sheet(c.h, &poly, 1);
        metal.holes = vec![([0.0, -c.d * MM], [0.0, -c.d * MM], c.rc * MM)];
        // Halfway along the slotline from the cavity's edge to the throat.
        let yp = -(c.d - c.rc) / 2.0;
        let a = c.air;
        Ok(Model {
            spec_ghz: None,
            lo: [(-bx - a) * MM, (yb - a) * MM, (-a) * MM],
            hi: [(bx + a) * MM, (yt + a) * MM, (c.h + a) * MM],
            walls: [Wall::Radiation; 6],
            er: 1.0,
            solids: vec![dbox([-bx, yb, 0.0], [bx, yt, c.h], c.er, c.tand)],
            sheets: vec![metal],
            ports: Vec::new(),
            copper: None,
            lumped: vec![fem3d::Lumped {
                film: false,
                name: "P1".into(),
                axis: 2,
                z: c.h * MM,
                // (x, y): across the slot, a square of its width.
                lo: [-c.w0 / 2.0 * MM, (yp - c.w0 / 2.0) * MM],
                hi: [c.w0 / 2.0 * MM, (yp + c.w0 / 2.0) * MM],
                dir: 0,
                r: c.rp,
            }],
        })
    }
}

/// A proximity-coupled patch, mm: two boards, the feed line between them
/// ending open under the patch on the top, ground underneath. A short open
/// stub across the line before the patch widens its band (Pozar and
/// Kaufman, 1987: 13% on two 1.6 mm boards of εr 2.2). The line comes from
/// the board's edge at -y, a lumped port there from the ground to it.
#[derive(Clone, Copy, Debug)]
pub struct ProximityPatch {
    /// The feed's board, under the line.
    pub er1: f64,
    pub tand1: f64,
    pub h1: f64,
    /// The patch's board, over the line.
    pub er2: f64,
    pub tand2: f64,
    pub h2: f64,
    /// A board over the patch, which is printed on its underside (h3 0:
    /// none). With er2 1 the patch hangs on spacers over an air gap.
    pub er3: f64,
    pub tand3: f64,
    pub h3: f64,
    /// Patch length (y, resonant) and width (x).
    pub l: f64,
    pub w: f64,
    /// The line's width and how far its end reaches under the patch.
    pub wf: f64,
    pub ov: f64,
    /// The stub: length from the line's centre (0: none), width, and its
    /// middle's distance from the patch's edge.
    pub ls: f64,
    pub ws: f64,
    pub sd: f64,
    /// The line from the board's edge to the patch's edge.
    pub lf: f64,
    /// The feed's board and line stand out this far past the boards over
    /// them, where a connector is soldered (0: flush).
    pub cut: f64,
    /// Board margin beyond the patch on the other three sides.
    pub margin: f64,
    pub air: f64,
}

impl ProximityPatch {
    /// Starting dimensions for `f_ghz` on RT/duroid 5880 (εr 2.2), the
    /// feed's board near 0.021 λ thick and the patch's near 0.042 λ, both
    /// standard: scaled from a 4 GHz design (1.575 and 3.175 mm) whose S11
    /// is under -10 dB over 13%, in Trace and in openEMS alike.
    pub fn for_freq(f_ghz: f64) -> ProximityPatch {
        let lam = C0 / (f_ghz * 1e9) * 1e3;
        let er = 2.2;
        let near = |t: f64| {
            [0.127, 0.254, 0.381, 0.508, 0.787, 1.575, 3.175]
                .into_iter()
                .min_by(|a: &f64, b: &f64| (a / t).ln().abs().total_cmp(&(b / t).ln().abs()))
                .unwrap_or(t)
        };
        let (h1, h2) = (near(0.021 * lam), near(0.042 * lam));
        let (l, w) = patch_size(f_ghz, er, h1 + h2);
        let l = 0.931 * l;
        let wf = microstrip_width(50.0, er, h1);
        ProximityPatch {
            er1: er,
            tand1: 0.0009,
            h1,
            er2: er,
            tand2: 0.0009,
            h2,
            er3: 3.66,
            tand3: 0.0037,
            h3: 0.0,
            l: r1(l),
            w: r1(w),
            wf: r1(wf),
            ov: r1(0.41 * l),
            ls: r1(0.153 * lam),
            ws: r1(wf / 2.0),
            sd: r1(0.08 * lam),
            lf: r1(0.25 * lam),
            cut: 0.0,
            margin: r1(0.2 * lam),
            air: (0.25 * lam).round(),
        }
    }

    pub const KEYS: &'static [&'static str] = &[
        "er1", "tand1", "h1", "er2", "tand2", "h2", "er3", "tand3", "h3", "l", "w", "wf", "ov",
        "ls", "ws", "sd", "lf", "cut", "margin", "air",
    ];

    pub fn get(&self, key: &str) -> Option<f64> {
        Some(match key {
            "er1" => self.er1,
            "tand1" => self.tand1,
            "h1" => self.h1,
            "er2" => self.er2,
            "tand2" => self.tand2,
            "h2" => self.h2,
            "er3" => self.er3,
            "tand3" => self.tand3,
            "h3" => self.h3,
            "l" => self.l,
            "w" => self.w,
            "wf" => self.wf,
            "ov" => self.ov,
            "ls" => self.ls,
            "ws" => self.ws,
            "sd" => self.sd,
            "lf" => self.lf,
            "cut" => self.cut,
            "margin" => self.margin,
            "air" => self.air,
            _ => return None,
        })
    }

    pub fn set(&mut self, key: &str, v: f64) -> bool {
        let f = match key {
            "er1" => &mut self.er1,
            "tand1" => &mut self.tand1,
            "h1" => &mut self.h1,
            "er2" => &mut self.er2,
            "tand2" => &mut self.tand2,
            "h2" => &mut self.h2,
            "er3" => &mut self.er3,
            "tand3" => &mut self.tand3,
            "h3" => &mut self.h3,
            "l" => &mut self.l,
            "w" => &mut self.w,
            "wf" => &mut self.wf,
            "ov" => &mut self.ov,
            "ls" => &mut self.ls,
            "ws" => &mut self.ws,
            "sd" => &mut self.sd,
            "lf" => &mut self.lf,
            "cut" => &mut self.cut,
            "margin" => &mut self.margin,
            "air" => &mut self.air,
            _ => return false,
        };
        *f = v;
        true
    }

    pub fn describe(&self) -> String {
        let all: Vec<String> = (Self::KEYS.iter())
            .filter_map(|k| Some(format!("{k}={}", self.get(k)?)))
            .collect();
        all.join(" ")
    }

    pub fn model(&self) -> Result<Model, String> {
        let c = *self;
        if [c.l, c.w, c.wf, c.h1, c.h2, c.lf].iter().any(|v| *v <= 0.0) {
            return Err("patch_proximity: sizes must be positive".into());
        }
        if c.ov <= -c.lf || c.ov >= c.l {
            return Err(
                "patch_proximity: the line must end under the patch or before it (ov)".into(),
            );
        }
        let stub = c.ls > c.wf / 2.0 && c.ws > 0.0;
        if stub && (c.sd + c.ws / 2.0 >= c.lf || c.sd - c.ws / 2.0 <= -c.ov) {
            return Err("patch_proximity: the stub is off the line (sd, lf)".into());
        }
        let (py, top) = (-c.l / 2.0, c.l / 2.0);
        let (bx, by0, by1) = (
            c.w / 2.0 + c.margin,
            py - c.lf - c.cut.max(0.0),
            top + c.margin,
        );
        // Where the boards over the line begin.
        let over = py - c.lf;
        if stub && c.ls >= bx {
            return Err("patch_proximity: the stub runs off the board (ls, margin)".into());
        }
        let rect = |x0: f64, y0: f64, x1: f64, y1: f64| [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        let (hw, z2, a) = (c.wf / 2.0, c.h1 + c.h2, c.air);
        let mut sheets = vec![
            sheet(0.0, &rect(-bx, by0, bx, by1), 0),
            sheet(z2, &rect(-c.w / 2.0, py, c.w / 2.0, top), 2),
        ];
        // The line and its stub, one outline.
        let end = py + c.ov;
        sheets.push(if stub {
            let (s0, s1) = (py - c.sd - c.ws / 2.0, py - c.sd + c.ws / 2.0);
            sheet(
                c.h1,
                &[
                    [-hw, by0],
                    [hw, by0],
                    [hw, s0],
                    [c.ls, s0],
                    [c.ls, s1],
                    [hw, s1],
                    [hw, end],
                    [-hw, end],
                ],
                1,
            )
        } else {
            sheet(c.h1, &rect(-hw, by0, hw, end), 1)
        });
        let mut solids = vec![dbox([-bx, by0, 0.0], [bx, by1, c.h1], c.er1, c.tand1)];
        if c.er2 > 1.0 {
            solids.push(dbox([-bx, over, c.h1], [bx, by1, z2], c.er2, c.tand2));
        }
        if c.h3 > 0.0 {
            solids.push(dbox([-bx, over, z2], [bx, by1, z2 + c.h3], c.er3, c.tand3));
        }
        Ok(Model {
            spec_ghz: None,
            lo: [(-bx - a) * MM, (by0 - a) * MM, (-a) * MM],
            hi: [(bx + a) * MM, (by1 + a) * MM, (z2 + c.h3.max(0.0) + a) * MM],
            walls: [Wall::Radiation; 6],
            er: 1.0,
            solids,
            sheets,
            ports: Vec::new(),
            copper: None,
            lumped: vec![fem3d::Lumped {
                film: false,
                name: "P1".into(),
                axis: 1,
                z: by0 * MM,
                lo: [-hw * MM, 0.0],
                hi: [hw * MM, c.h1 * MM],
                dir: 1,
                r: 50.0,
            }],
        })
    }
}

/// Any of the parametric antennas, by kind name.
#[derive(Clone, Copy, Debug)]
pub enum Antenna {
    /// Probe-fed patch, with a parasitic over it or without.
    Stacked(StackedPatch),
    Inset(InsetPatch),
    Proximity(ProximityPatch),
    /// Four of them in a square with their combiner.
    ProxArray(crate::proxarray::ProxArray),
    Dipole(Dipole),
    Monopole(Monopole),
    Pifa(Pifa),
    Slot(Slot),
    Vivaldi(Vivaldi),
}

/// How well an antenna covers a band: from one S11 sweep.
#[derive(Clone, Debug)]
pub struct BandScore {
    /// Worst and mean return loss (dB, positive) over the band.
    pub worst: f64,
    pub mean: f64,
    /// Return-loss peaks over 8 dB (GHz, dB) in the sweep.
    pub resonances: Vec<(f64, f64)>,
    /// worst + mean / 5, with ±3 for two resonances spread over the band
    /// (or only one) when two are wanted.
    pub value: f64,
}

/// An optimiser goal, as in ADS: S11 at or below `db` from `lo` to `hi`
/// GHz, with a weight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct S11Goal {
    pub lo: f64,
    pub hi: f64,
    pub db: f64,
    pub weight: f64,
}

/// How a sweep meets its goals.
#[derive(Clone, Debug)]
pub struct GoalFit {
    /// ADS's least-squares error: per goal, its weight times the mean
    /// square of how far S11 is above the goal (dB) over the goal's band;
    /// summed. 0 when every goal is met.
    pub error: f64,
    /// Per goal: the worst (highest) S11 in its band, dB (NaN: no point).
    pub worst: Vec<f64>,
    /// The largest miss over the goals, dB (worst - goal); <= 0: all met.
    pub miss: f64,
}

impl GoalFit {
    /// For maximising: minus the error, plus a small reward for margin
    /// once every goal is met (so the search keeps going past the goal).
    pub fn value(&self) -> f64 {
        if self.error > 0.0 {
            -self.error
        } else {
            0.05 * (-self.miss).min(10.0)
        }
    }
}

/// Scores an S11 curve (GHz, dB) against goals.
pub fn goal_fit(curve: &[(f64, f64)], goals: &[S11Goal]) -> Option<GoalFit> {
    let mut error = 0.0;
    let mut worst = Vec::with_capacity(goals.len());
    let mut miss = f64::NEG_INFINITY;
    for g in goals {
        let inb: Vec<f64> = curve
            .iter()
            .filter(|q| q.0 >= g.lo - 1e-9 && q.0 <= g.hi + 1e-9)
            .map(|q| q.1)
            .collect();
        if inb.is_empty() {
            worst.push(f64::NAN);
            continue;
        }
        let ms = inb.iter().map(|s| (s - g.db).max(0.0).powi(2)).sum::<f64>() / inb.len() as f64;
        error += g.weight * ms;
        let w = inb.iter().cloned().fold(f64::MIN, f64::max);
        miss = miss.max(w - g.db);
        worst.push(w);
    }
    if !miss.is_finite() {
        return None;
    }
    Some(GoalFit { error, worst, miss })
}

#[cfg(test)]
mod goal_tests {
    use super::*;

    #[test]
    fn every_key_can_be_read_back() {
        for kind in Antenna::KINDS {
            let a = Antenna::new(kind, 4.0, 3.66, 0.0037, 1.524).expect("kind");
            for k in a.keys() {
                assert!(a.get(k).is_some(), "{kind}: get(\"{k}\") is None");
            }
        }
    }

    #[test]
    fn goal_error_is_ads_least_squares() {
        let c = [
            (3.7, -2.0),
            (3.8, -6.0),
            (4.0, -12.0),
            (4.2, -8.0),
            (4.3, -3.0),
        ];
        let g = S11Goal {
            lo: 3.8,
            hi: 4.2,
            db: -10.0,
            weight: 2.0,
        };
        let f = goal_fit(&c, &[g]).expect("points in band");
        // Misses 4, 0, 2 dB: mean square 20/3, times the weight.
        assert!((f.error - 2.0 * 20.0 / 3.0).abs() < 1e-9);
        assert_eq!(f.worst, vec![-6.0]);
        assert!((f.miss - 4.0).abs() < 1e-9);
        assert!(f.value() < 0.0);
        let met = goal_fit(&c, &[S11Goal { db: -5.0, ..g }]).expect("fit");
        assert_eq!(met.error, 0.0);
        assert!(met.value() > 0.0);
    }
}

/// The sweep for scoring a band: 8% beyond it each side, 25 MHz steps.
pub fn band_sweep(lo: f64, hi: f64) -> Vec<f64> {
    let m = 0.08 * (lo + hi) / 2.0;
    let n = (((hi - lo + 2.0 * m) / 0.025).round() as usize).max(8) + 1;
    (0..n)
        .map(|i| lo - m + (hi - lo + 2.0 * m) * i as f64 / (n - 1) as f64)
        .collect()
}

/// Scores a solved sweep against the band `lo`..`hi` GHz.
pub fn band_score(sol: &fem3d::Solution, lo: f64, hi: f64, two: bool) -> Option<BandScore> {
    let rl: Vec<(f64, f64)> = sol
        .f
        .iter()
        .zip(&sol.s)
        .map(|(f, s)| (*f, -20.0 * s[0].norm().max(1e-9).log10()))
        .collect();
    let inb: Vec<f64> = rl
        .iter()
        .filter(|q| q.0 >= lo - 1e-9 && q.0 <= hi + 1e-9)
        .map(|q| q.1)
        .collect();
    if inb.is_empty() {
        return None;
    }
    let worst = inb.iter().cloned().fold(f64::MAX, f64::min);
    let mean = inb.iter().sum::<f64>() / inb.len() as f64;
    let resonances: Vec<(f64, f64)> = (1..rl.len().saturating_sub(1))
        .filter(|&i| rl[i].1 >= 8.0 && rl[i].1 >= rl[i - 1].1 && rl[i].1 >= rl[i + 1].1)
        .map(|i| rl[i])
        .collect();
    let mut value = worst + 0.2 * mean;
    if two {
        let m = 0.08 * (lo + hi) / 2.0;
        let near: Vec<f64> = resonances
            .iter()
            .map(|q| q.0)
            .filter(|&f| f >= lo - m && f <= hi + m)
            .collect();
        let spread = near.iter().cloned().fold(f64::MIN, f64::max)
            - near.iter().cloned().fold(f64::MAX, f64::min);
        if near.len() >= 2 && spread >= 0.35 * (hi - lo) {
            value += 3.0;
        } else if near.len() <= 1 {
            value -= 3.0;
        }
    }
    Some(BandScore {
        worst,
        mean,
        resonances,
        value,
    })
}

/// The lowest frequency (GHz) of a sweep from which S11 is under -10 dB.
fn band_edge(f: &[f64], s: &[faer::c64]) -> Option<f64> {
    let v: Vec<f64> = s.iter().map(|s| s.norm()).collect();
    let most = 10f64.powf(-0.5);
    let i = v.iter().position(|&v| v <= most)?;
    if i == 0 {
        return Some(f[0]);
    }
    let t = (v[i - 1] - most) / (v[i - 1] - v[i]);
    Some(f[i - 1] + t * (f[i] - f[i - 1]))
}

impl Antenna {
    /// Scales the resonant size(s) by `k` (a patch's length, its inset
    /// or probe with it; a parasitic's length too; a rod's length).
    pub fn scale_resonant(&mut self, k: f64) {
        match self {
            Antenna::Stacked(a) => {
                a.l1 = r1(a.l1 * k);
                a.feed = r1(a.feed * k);
                if a.parasitic {
                    a.l2 = r1(a.l2 * k);
                }
            }
            Antenna::Inset(a) => {
                a.l = r1(a.l * k);
                a.inset = r1(a.inset * k);
            }
            Antenna::Proximity(a) => {
                a.l = r1(a.l * k);
                a.ov = r1(a.ov * k);
            }
            Antenna::ProxArray(a) => {
                a.l = r1(a.l * k);
                a.ov = r1(a.ov * k);
            }
            Antenna::Dipole(a) => a.len = r1(a.len * k),
            Antenna::Monopole(a) => a.len = r1(a.len * k),
            Antenna::Pifa(a) => {
                a.l = r1(a.l * k);
                a.w = r1(a.w * k);
            }
            Antenna::Slot(a) => {
                a.ls = r1(a.ls * k);
                a.off = r1(a.off * k);
            }
            // Its lowest frequency moves with the mouth and the taper.
            Antenna::Vivaldi(a) => {
                a.wo = r1(a.wo * k);
                a.lt = r1(a.lt * k);
            }
        }
    }

    /// Moves the feed so the input resistance at resonance, `r` ohm now,
    /// reads 50: a probe or inset on a patch (R = R_edge cos² of π times
    /// the distance in from the edge over the length), a slot's feed
    /// offset (R = R_centre cos²(π off / ls)), a PIFA's feed from its short
    /// (higher further out). False for kinds without
    /// such a knob.
    pub fn match_feed(&mut self, r: f64) -> bool {
        use std::f64::consts::PI;
        if !(r.is_finite() && r > 0.5) {
            return false;
        }
        // From the edge: x in, length l, x' with R(x') = 50.
        let from_edge = |x: f64, l: f64| -> Option<f64> {
            let c = (PI * x / l).cos();
            if c.abs() < 0.05 {
                return None;
            }
            let r_edge = r / (c * c);
            Some(l / PI * (50.0 / r_edge).min(1.0).sqrt().acos())
        };
        match self {
            Antenna::Stacked(a) if a.edge => {
                let Some(x) = from_edge(a.inset, a.l1) else {
                    return false;
                };
                a.inset = r1(x.clamp(0.5, 0.45 * a.l1));
            }
            Antenna::Stacked(a) => {
                let Some(x) = from_edge(a.l1 / 2.0 - a.feed, a.l1) else {
                    return false;
                };
                let lim = a.l1 / 2.0 - a.ptfe_r - 0.3;
                a.feed = r1((a.l1 / 2.0 - x).clamp(0.5, lim.max(0.5)));
            }
            Antenna::Inset(a) => {
                let Some(x) = from_edge(a.inset, a.l) else {
                    return false;
                };
                a.inset = r1(x.clamp(0.5, 0.45 * a.l));
            }
            Antenna::Slot(a) => {
                // Highest at the centre: the same law from there.
                let Some(x) = from_edge(a.off.abs(), a.ls) else {
                    return false;
                };
                let off = x.clamp(0.0, a.ls / 2.0 - a.wf / 2.0 - 0.5);
                a.off = r1(off);
            }
            Antenna::Pifa(a) => {
                // A quarter-wave resonator shorted at one end: the same
                // law over twice its current path, from the open end.
                let path = a.l + a.w + a.hp - a.ws;
                let Some(x) = from_edge(path - a.fd, 2.0 * path) else {
                    return false;
                };
                let lo = (a.ws + a.wfd) / 2.0 + 0.3;
                a.fd = r1((path - x).clamp(lo, (a.l - a.wfd).max(lo)));
            }
            _ => return false,
        }
        true
    }

    /// The antenna's own input impedance from the port's `s` at `f` GHz:
    /// the 50 ohm line between them taken off (a slot's stub too). On the
    /// port 0.6 of a wavelength of line away, 230 ohm can read 22 and the
    /// feed moves the wrong way.
    fn z_feed(&self, f_ghz: f64, s: faer::c64) -> faer::c64 {
        let one = faer::c64::new(1.0, 0.0);
        let line = |er: f64, h: f64, wf: f64| {
            2.0 * std::f64::consts::PI * f_ghz * 1e6 / C0 * microstrip_ee(er, h, wf).sqrt()
        };
        let (len, beta) = match self {
            Antenna::Slot(a) => (a.gy / 2.0, line(a.er, a.h, a.wf)),
            Antenna::Inset(a) => (a.lf + a.inset, line(a.er, a.h, a.wf)),
            _ => (0.0, 0.0),
        };
        let s = s * faer::c64::from_polar(1.0, 2.0 * beta * len);
        let z = (one + s) / (one - s) * 50.0;
        match self {
            Antenna::Slot(a) => {
                z + faer::c64::new(0.0, 50.0 / (beta * (a.stub + 0.44 * a.h)).tan())
            }
            _ => z,
        }
    }

    /// Where the antenna resonates (GHz) and its resistance there. The dip
    /// in S11 for all but a slot: fed near its centre, far over 50 ohm, a
    /// slot dips where it happens to match (2.77 GHz) and not where
    /// it resonates (2.32 GHz: its susceptance crosses zero, rising).
    fn resonance(&self, f: &[f64], s: &[faer::c64], dip: f64) -> Option<(f64, f64)> {
        if let Antenna::Slot(_) = self {
            let y: Vec<faer::c64> = (f.iter().zip(s))
                .map(|(f, s)| faer::c64::new(1.0, 0.0) / self.z_feed(*f, *s))
                .collect();
            let found = (1..y.len())
                .filter(|&i| y[i - 1].im < 0.0 && y[i].im >= 0.0)
                .map(|i| {
                    let t = y[i - 1].im / (y[i - 1].im - y[i].im);
                    let g = y[i - 1].re + t * (y[i].re - y[i - 1].re);
                    (f[i - 1] + t * (f[i] - f[i - 1]), 1.0 / g)
                })
                .max_by(|a, b| a.1.total_cmp(&b.1));
            if found.is_some() {
                return found;
            }
        }
        let i = (0..f.len()).min_by(|&a, &b| (f[a] - dip).abs().total_cmp(&(f[b] - dip).abs()))?;
        Some((dip, self.z_feed(f[i], s[i]).re))
    }

    /// Sizes a slot so it reads 50 ohm at `f0` from one sweep. Over 50 ohm
    /// at resonance (the feed line cannot sit nearer the slot's end: 146
    /// ohm at 5.8 GHz on FR4 1.6 mm), it is run a little under its
    /// resonance, where its resistance is 50, and the stub, shorter than
    /// λg/4, takes off the inductance it has there. Under 50, the feed
    /// moves in. False for other kinds, or with no resonance in the sweep.
    fn tune_slot(&mut self, f0: f64, f: &[f64], s: &[faer::c64]) -> bool {
        let old = *self;
        let Some((fr, res)) = self.resonance(f, s, f0) else {
            return false;
        };
        if !matches!(self, Antenna::Slot(_)) {
            return false;
        }
        if res < 45.0 {
            self.scale_resonant(fr / f0);
            return self.match_feed(res);
        }
        // Down from the resonance to where Re Z passes 50.
        let z: Vec<faer::c64> = f.iter().zip(s).map(|(f, s)| old.z_feed(*f, *s)).collect();
        let (mut at, mut x) = (fr, 0.0);
        for i in (1..f.len()).rev().filter(|&i| f[i] <= fr) {
            let (a, b) = (z[i - 1], z[i]);
            (at, x) = (f[i - 1], a.im);
            if a.re <= 50.0 && b.re > 50.0 {
                let t = (50.0 - a.re) / (b.re - a.re);
                at = f[i - 1] + t * (f[i] - f[i - 1]);
                x = a.im + t * (b.im - a.im);
                break;
            }
            if b.re <= 50.0 {
                (at, x) = (fr, 0.0);
                break;
            }
        }
        self.scale_resonant(at / f0);
        if let Antenna::Slot(a) = self {
            a.off = a.off.min(r1((a.ls - a.wf) / 2.0 - 0.5)).max(0.0);
            let beta =
                2.0 * std::f64::consts::PI * f0 * 1e6 / C0 * microstrip_ee(a.er, a.h, a.wf).sqrt();
            // cot(β l) = x / 50, l up to the open end's reach.
            let l = 50f64.atan2(x) / beta - 0.44 * a.h;
            a.stub = r1(l.max(a.ws / 2.0 + 0.3));
        }
        true
    }

    /// FEM tuning: solves S11 over f ± 15%, finds the dip and scales the
    /// resonant size by f_dip / f; once the dip is on f, moves the feed
    /// (`match_feed`, a limited step) for 50 ohm when it is shallower than
    /// -20 dB (not after the last solve), up to `iters` times or until the dip is within 0.5% and that deep (or the kind
    /// has no feed to move). Gives each solve's (dimensions, dip GHz, dip
    /// dB).
    pub fn tune(
        &mut self,
        f_ghz: f64,
        base: &fem3d::Setup,
        iters: usize,
        mut progress: impl FnMut(&str) -> bool,
    ) -> Result<Vec<(String, f64, f64)>, String> {
        let setup = fem3d::Setup {
            f_adapt: f_ghz,
            z_ref: Some(self.z_port()),
            sweep: (0..31).map(|i| f_ghz * (0.85 + 0.01 * i as f64)).collect(),
            fields: None,
            ..base.clone()
        };
        let mut out = Vec::new();
        for it in 0..iters {
            let last = it + 1 == iters;
            let r = fem3d::solve(&self.model()?, &setup, &mut progress)?;
            // The dip between the samples.
            let (fd, db) = r.dip(0).ok_or("tune: no sweep points")?;
            out.push((self.describe(), fd, db));
            let s11: Vec<faer::c64> = r.s.iter().map(|s| s[0]).collect();
            // A Vivaldi has no resonance to move: its band's lower edge.
            if let Antenna::Vivaldi(_) = self {
                let Some(edge) = band_edge(&r.f, &s11) else {
                    return Err("tune: S11 stays over -10 dB in this band; \
                                a wider margin or another rp may help"
                        .into());
                };
                if (edge / f_ghz - 1.0).abs() < 0.02 {
                    break;
                }
                self.scale_resonant(edge / f_ghz);
                continue;
            }
            let (fr, res) = (self.resonance(&r.f, &s11, fd)).ok_or("tune: no sweep points")?;
            let mut probe = *self;
            let can_match = probe.match_feed(res);
            if (fd / f_ghz - 1.0).abs() < 0.005 && (db < -20.0 || !can_match) {
                break;
            }
            if self.tune_slot(f_ghz, &r.f, &s11) {
                continue;
            }
            let on_f = (fr / f_ghz - 1.0).abs() < 0.005;
            // One change a solve: the resonance first, then the feed (a
            // feed move shifts the resonance too: a PIFA's 9.3 to 18.2 mm
            // took it from 2.43 to 2.82 GHz). Never after the last solve,
            // where nothing would check it; at most a quarter of the feed
            // distance (and 1 mm) a step.
            if !on_f {
                self.scale_resonant(fr / f_ghz);
            } else if db >= -20.0 && can_match && !last {
                if let Some(k) = self.feed_key() {
                    let (Some(a), Some(b)) = (self.get(k), probe.get(k)) else {
                        continue;
                    };
                    let step = (0.25 * a.abs()).max(1.0);
                    self.set(k, r1(a + (b - a).clamp(-step, step)));
                }
            }
        }
        Ok(out)
    }

    /// What its S11 is against, ohm: the port's own resistance (set as the
    /// setup's `z_ref`, which is 50 by default).
    pub fn z_port(&self) -> f64 {
        match self {
            Antenna::Vivaldi(a) => a.rp,
            // Half of it: half the current, 100 ohm for 50.
            Antenna::ProxArray(a) if a.half > 0.5 && a.feed == 1.0 => 100.0,
            _ => 50.0,
        }
    }

    /// The dimension `match_feed` moves.
    pub fn feed_key(&self) -> Option<&'static str> {
        Some(match self {
            Antenna::Stacked(a) if a.edge => "inset",
            Antenna::Stacked(_) => "feed",
            Antenna::Inset(_) => "inset",
            Antenna::Slot(_) => "off",
            Antenna::Pifa(_) => "fd",
            _ => return None,
        })
    }

    pub const KINDS: &'static [&'static str] = &[
        "patch_inset",
        "patch_probe",
        "patch_proximity",
        "patch_proximity_2x2",
        "stacked_patch",
        "dipole",
        "monopole",
        "pifa",
        "slot",
        "vivaldi",
    ];

    /// Starting dimensions of `kind` for `f_ghz` (the inset patch on
    /// εr, tan δ, h mm; the probe-fed ones on RO4350B).
    pub fn new(kind: &str, f_ghz: f64, er: f64, tand: f64, h: f64) -> Option<Antenna> {
        Some(match kind {
            "patch_inset" => Antenna::Inset(InsetPatch::for_freq(f_ghz, er, tand, h)),
            "patch_probe" => Antenna::Stacked(StackedPatch::probe_patch(f_ghz)),
            "patch_proximity" => Antenna::Proximity(ProximityPatch::for_freq(f_ghz)),
            "patch_proximity_2x2" => {
                Antenna::ProxArray(crate::proxarray::ProxArray::for_freq(f_ghz))
            }
            "stacked_patch" => Antenna::Stacked(StackedPatch::for_band(f_ghz * 0.95, f_ghz * 1.05)),
            "dipole" => Antenna::Dipole(Dipole::for_freq(f_ghz)),
            "monopole" => Antenna::Monopole(Monopole::for_freq(f_ghz)),
            "pifa" => Antenna::Pifa(Pifa::for_freq(f_ghz)),
            "slot" => Antenna::Slot(Slot::for_freq(f_ghz, er, tand, h)),
            "vivaldi" => Antenna::Vivaldi(Vivaldi::for_freq(f_ghz, er, tand, h)),
            _ => return None,
        })
    }

    pub fn keys(&self) -> &'static [&'static str] {
        match self {
            Antenna::Stacked(_) => StackedPatch::KEYS,
            Antenna::Inset(_) => InsetPatch::KEYS,
            Antenna::Proximity(_) => ProximityPatch::KEYS,
            Antenna::ProxArray(_) => crate::proxarray::ProxArray::KEYS,
            Antenna::Dipole(_) => Dipole::KEYS,
            Antenna::Monopole(_) => Monopole::KEYS,
            Antenna::Pifa(_) => Pifa::KEYS,
            Antenna::Slot(_) => Slot::KEYS,
            Antenna::Vivaldi(_) => Vivaldi::KEYS,
        }
    }

    /// A dimension by name (booleans as 0 or 1).
    pub fn get(&self, key: &str) -> Option<f64> {
        Some(match (self, key) {
            (Antenna::Stacked(a), k) => match k {
                "er1" => a.er1,
                "tand1" => a.tand1,
                "h1" => a.h1,
                "l1" => a.l1,
                "w1" => a.w1,
                "gap" => a.gap,
                "er2" => a.er2,
                "tand2" => a.tand2,
                "h2" => a.h2,
                "l2" => a.l2,
                "w2" => a.w2,
                "gnd" => a.gnd,
                "feed" => a.feed,
                "pin_r" => a.pin_r,
                "ptfe_r" => a.ptfe_r,
                "er_ptfe" => a.er_ptfe,
                "coax" => a.coax,
                "air" => a.air,
                "sma" => a.sma as u8 as f64,
                "parasitic" => a.parasitic as u8 as f64,
                "standoffs" => a.standoffs as u8 as f64,
                "standoff_r" => a.standoff_r,
                "screw_r" => a.screw_r,
                "er_nylon" => a.er_nylon,
                "standoff_in" => a.standoff_in,
                "edge" => a.edge as u8 as f64,
                "inset" => a.inset,
                "notch" => a.notch,
                "wf" => a.wf,
                _ => return None,
            },
            (Antenna::Inset(a), k) => match k {
                "er" => a.er,
                "tand" => a.tand,
                "h" => a.h,
                "l" => a.l,
                "w" => a.w,
                "inset" => a.inset,
                "gap" => a.gap,
                "wf" => a.wf,
                "lf" => a.lf,
                "margin" => a.margin,
                "air" => a.air,
                _ => return None,
            },
            (Antenna::Dipole(a), k) => match k {
                "len" => a.len,
                "r" => a.r,
                "gap" => a.gap,
                "air" => a.air,
                _ => return None,
            },
            (Antenna::Monopole(a), k) => match k {
                "len" => a.len,
                "r" => a.r,
                "gap" => a.gap,
                "gnd" => a.gnd,
                "air" => a.air,
                _ => return None,
            },
            (Antenna::Proximity(a), k) => return a.get(k),
            (Antenna::ProxArray(a), k) => return a.get(k),
            (Antenna::Pifa(a), k) => return a.get(k),
            (Antenna::Slot(a), k) => return a.get(k),
            (Antenna::Vivaldi(a), k) => return a.get(k),
        })
    }

    pub fn set(&mut self, key: &str, v: f64) -> bool {
        match self {
            Antenna::Stacked(a) => a.set(key, v),
            Antenna::Inset(a) => a.set(key, v),
            Antenna::Proximity(a) => a.set(key, v),
            Antenna::ProxArray(a) => a.set(key, v),
            Antenna::Dipole(a) => a.set(key, v),
            Antenna::Monopole(a) => a.set(key, v),
            Antenna::Pifa(a) => a.set(key, v),
            Antenna::Slot(a) => a.set(key, v),
            Antenna::Vivaldi(a) => a.set(key, v),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Antenna::Stacked(a) => a.describe(),
            Antenna::Inset(a) => a.describe(),
            Antenna::Proximity(a) => a.describe(),
            Antenna::ProxArray(a) => a.describe(),
            Antenna::Dipole(a) => a.describe(),
            Antenna::Monopole(a) => a.describe(),
            Antenna::Pifa(a) => a.describe(),
            Antenna::Slot(a) => a.describe(),
            Antenna::Vivaldi(a) => a.describe(),
        }
    }

    /// The model with PML walls (see `model_with`).
    pub fn model(&self) -> Result<Model, String> {
        self.model_with(true)
    }

    /// The model; with `pml`, the air round it thinned to about 0.12 λ
    /// (its `air` is λ/4) and a 0.1 λ PML outside. (patch245: 35 mm of air
    /// to a radiation wall read -20.5 dB at the dip, 15 mm and a 12 mm PML
    /// -23.4 dB, HFSS -27.5, in fewer unknowns.)
    pub fn model_with(&self, pml: bool) -> Result<Model, String> {
        let (mut m, air) = match self {
            Antenna::Stacked(a) => (a.model()?, a.air),
            Antenna::Inset(a) => (a.model()?, a.air),
            Antenna::Proximity(a) => (a.model()?, a.air),
            Antenna::ProxArray(a) => (a.model()?, a.air),
            Antenna::Dipole(a) => (a.model()?, a.air),
            Antenna::Monopole(a) => (a.model()?, a.air),
            Antenna::Pifa(a) => (a.model()?, a.air),
            Antenna::Slot(a) => (a.model()?, a.air),
            Antenna::Vivaldi(a) => (a.model()?, a.air),
        };
        if pml && air > 0.0 {
            m.absorb(0.52 * air * MM, 0.4 * air * MM);
        }
        Ok(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The band's lower edge, between the samples.
    #[test]
    fn a_band_starts_where_s11_passes_10_db() {
        let s: Vec<faer::c64> = [0.8, 0.416_227_8, 0.216_227_8, 0.1]
            .map(|v| faer::c64::new(0.0, v))
            .to_vec();
        let e = band_edge(&[2.0, 2.2, 2.4, 2.6], &s).unwrap();
        assert!((e - 2.3).abs() < 1e-6, "{e}");
        assert!(band_edge(&[2.0], &s[..1]).is_none());
        let v = Antenna::new("vivaldi", 24.0, 3.5, 0.002, 0.25).unwrap();
        assert!(v.model().is_ok());
    }

    /// A slot of 230 ohm resonating at 2.4 GHz behind its line and stub:
    /// the resonance is found, not the dip its mismatch makes elsewhere.
    #[test]
    fn a_slots_resonance_is_not_its_dip() {
        use faer::c64;
        let a = Antenna::new("slot", 2.45, 4.4, 0.02, 1.6).unwrap();
        let f: Vec<f64> = (0..61).map(|i| 2.0 + 0.02 * i as f64).collect();
        let s: Vec<c64> = (f.iter())
            .map(|&f| {
                let y = c64::new(1.0 / 230.0, 8.0 / 230.0 * (f / 2.4 - 2.4 / f));
                let one = c64::new(1.0, 0.0);
                let Antenna::Slot(p) = a else { unreachable!() };
                let b = 2.0 * std::f64::consts::PI * f / 299.792458
                    * microstrip_ee(p.er, p.h, p.wf).sqrt();
                let z = one / y - c64::new(0.0, 50.0 / (b * (p.stub + 0.44 * p.h)).tan());
                (z - 50.0) / (z + 50.0) * c64::from_polar(1.0, -b * p.gy)
            })
            .collect();
        // Tuned from that sweep it is shorter, its stub too.
        let mut t = a;
        assert!(t.tune_slot(2.45, &f, &s));
        let get = |a: &Antenna, k| a.get(k).unwrap();
        assert!(get(&t, "ls") < get(&a, "ls") * 0.98 && get(&t, "stub") < get(&a, "stub"));
        assert!(get(&t, "stub") > 1.0);
        let (fr, r) = a.resonance(&f, &s, 2.9).unwrap();
        assert!(
            (fr - 2.4).abs() < 0.005 && (r - 230.0).abs() < 3.0,
            "{fr} {r}"
        );
    }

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

    /// The 4 GHz design that was solved, and the same board at 8 GHz.
    #[test]
    fn a_proximity_patch_starts_from_the_solved_design() {
        let p = ProximityPatch::for_freq(4.0);
        assert_eq!((p.h1, p.h2, p.l, p.w), (1.575, 3.175, 20.5, 29.6), "{p:?}");
        assert_eq!((p.ov, p.ls, p.sd, p.ws), (8.4, 11.5, 6.0, 2.4), "{p:?}");
        let m = p.model().unwrap();
        assert_eq!((m.sheets.len(), m.solids.len(), m.lumped.len()), (3, 2, 1));
        let half = ProximityPatch::for_freq(8.0);
        assert_eq!((half.h1, half.h2), (0.787, 1.575));
        assert!((half.l / p.l - 0.5).abs() < 0.01 && half.model().is_ok());
        // A stub that runs off the board, or off the line, is refused.
        assert!(ProximityPatch { ls: 40.0, ..p }.model().is_err());
        assert!(ProximityPatch { sd: 30.0, ..p }.model().is_err());
        // The patch on spacers under its own board: no solid in the gap.
        let hung = ProximityPatch {
            er2: 1.0,
            h3: 0.508,
            ..p
        }
        .model()
        .unwrap();
        assert_eq!(hung.solids.len(), 2);
        assert!((hung.hi[2] - m.hi[2] - 0.508e-3).abs() < 1e-9);
        // The feed's board stands out for a connector; the rest stays.
        let out = ProximityPatch { cut: 9.0, ..p }.model().unwrap();
        assert!((m.lo[1] - out.lo[1] - 9e-3).abs() < 1e-9 && out.hi == m.hi);
        assert_ne!(out.solids[0], m.solids[0]);
        assert_eq!(out.solids[1], m.solids[1]);
        let none = ProximityPatch { ls: 0.0, ..p }.model().unwrap();
        assert!(none.sheets.iter().all(|s| s.poly.len() == 4));
    }

    #[test]
    fn textbook_starting_values() {
        // 2.45 GHz on FR4 1.57 mm: about 29 x 37 mm, a 3 mm 50 ohm line,
        // an inset near 9-10 mm (the public HFSS design: 27.8 x 37.3).
        let p = InsetPatch::for_freq(2.45, 4.4, 0.02, 1.57);
        assert!(
            (p.l - 28.8).abs() < 1.0 && (p.w - 37.3).abs() < 1.0,
            "{p:?}"
        );
        assert!((p.wf - 3.0).abs() < 0.2, "{p:?}");
        assert!(p.inset > 7.0 && p.inset < 11.0, "{p:?}");
        let w = microstrip_width(50.0, 3.66, 0.508);
        assert!((w - 1.1).abs() < 0.1, "{w}");
        for k in Antenna::KINDS {
            let a = Antenna::new(k, 2.45, 4.4, 0.02, 1.57).unwrap();
            let m = a.model().unwrap();
            assert_eq!(m.lumped.len(), 1, "{k}");
        }
        // Every key reads back what was set.
        for k in Antenna::KINDS {
            let mut a = Antenna::new(k, 2.45, 4.4, 0.02, 1.57).unwrap();
            if let Some(f) = a.feed_key() {
                assert!(a.keys().contains(&f), "{k} {f}");
            }
            for key in a.keys() {
                assert!(a.set(key, 1.0), "{k} {key}");
                assert_eq!(a.get(key), Some(1.0), "{k} {key}");
            }
        }
        let d = Dipole::for_freq(2.4);
        assert!((d.len - 56.8).abs() < 0.3, "{d:?}");
        // Feed matching: too low a resistance moves the probe out to the
        // edge, too high moves the inset deeper; 50 leaves them.
        let p = Antenna::Stacked(StackedPatch::probe_patch(2.45));
        let (mut lo, mut hi, mut ok) = (p, p, p);
        assert!(lo.match_feed(25.0) && hi.match_feed(100.0) && ok.match_feed(50.0));
        let f = |a: &Antenna| a.get("feed").unwrap();
        assert!(f(&lo) > f(&p) && f(&hi) < f(&p) && (f(&ok) - f(&p)).abs() <= 0.1);
        let mut i = Antenna::new("patch_inset", 2.45, 4.4, 0.02, 1.57).unwrap();
        let before = i.get("inset").unwrap();
        assert!(i.match_feed(100.0) && i.get("inset").unwrap() > before);
        let mut s = Antenna::new("slot", 2.45, 4.4, 0.02, 1.57).unwrap();
        let before = s.get("off").unwrap();
        assert!(s.match_feed(100.0) && s.get("off").unwrap() > before);
        let mut pf = Antenna::new("pifa", 2.45, 4.4, 0.02, 1.57).unwrap();
        let before = pf.get("fd").unwrap();
        assert!(pf.match_feed(20.0) && pf.get("fd").unwrap() > before);
        assert!(!Antenna::new("dipole", 2.45, 4.4, 0.02, 1.57)
            .unwrap()
            .match_feed(80.0));
        // An array of copies: a port each, the box round them all.
        let m = Antenna::new("patch_inset", 2.45, 4.4, 0.02, 1.57)
            .unwrap()
            .model()
            .unwrap();
        let t = m.tiled(&[(-0.03, 0.0), (0.03, 0.0)]).unwrap();
        assert_eq!(t.lumped.len(), 2);
        assert_eq!(t.lumped[1].name, "P2");
        assert_eq!(t.sheets.len(), 2 * m.sheets.len());
        assert!((t.hi[0] - m.hi[0] - 0.03).abs() < 1e-12);
        assert!((t.lo[0] - m.lo[0] + 0.03).abs() < 1e-12);
        assert!((t.lumped[1].lo[0] - m.lumped[0].lo[0] - 0.03).abs() < 1e-12);
        // Active reflection: S11 plus the coupled wave from the other port.
        use faer::c64;
        let re = |x: f64| c64::new(x, 0.0);
        let s = [re(0.1), re(0.2), re(0.2), re(0.1)];
        let a = crate::farfield::active_reflection(&s, &[re(1.0), re(-1.0)]);
        assert!((a[0] - re(-0.1)).norm() < 1e-12 && (a[1] - re(-0.1)).norm() < 1e-12);
        let s = StackedPatch::probe_patch(4.0);
        assert!(!s.parasitic && s.feed > 2.0 && s.feed < s.l1 / 2.0, "{s:?}");
        assert_eq!(s.model().unwrap().sheets.len(), 2);
    }
}
