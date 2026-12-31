//! An SMT RF/DC crossover in the X2AS class (5.08 mm square, 1.19 mm
//! thick, DC-6 GHz, 50 ohm), on a 50 ohm microstrip test board, as a 3D FEM
//! model, and its grade against that class's limits.
//!
//! The construction is Trace's own, from the public outline: the RF path
//! comes up the castellation in the middle of each side, crosses the body
//! as a 50 ohm stripline between an internal ground plane and the top
//! ground, and goes down the far castellation. The internal ground plane
//! (cleared round the RF castellations) shields the stripline from the DC
//! line, which runs on the board's top copper under the part, between its
//! ground corners. The corner castellations tie both of the part's ground
//! planes to the board's ground pads, which have vias to the board's ground
//! (the bottom of the box). Four wave ports: RF1, RF2 (x faces), DC1, DC2
//! (y faces), so RF-to-DC isolation comes with the RF path.

use crate::fem3d::{Copper, Fill, Mode, Model, Port, Shape, Sheet, Solid, Wall};

const MM: f64 = 1e-3;
/// Half the y size of a side-ground pad on the board, mm.
const SIDE_PAD: f64 = 0.35;
/// Via launch: the feed runs at the pad width for this long (mm) before
/// the part's edge, so it enters the bottom ground's notch clear of it.
const NECK: f64 = 0.4;

/// The crossover and its test board, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crossover {
    /// Body: square side and thickness.
    pub body: f64,
    pub thick: f64,
    /// Body dielectric.
    pub er: f64,
    pub tand: f64,
    /// The internal ground plane's height above the body's bottom.
    pub z_gnd: f64,
    /// The stripline's height above the body's bottom.
    pub z_strip: f64,
    /// Stripline width, and over `taper` at each end, the width there
    /// (tunes the castellation's capacitance out).
    pub w_strip: f64,
    pub w_end: f64,
    pub taper: f64,
    /// Castellation radius (RF and ground).
    pub r_cast: f64,
    /// Clearance radius round the RF castellations in the internal ground.
    pub clear: f64,
    /// Test board: laminate height, er, loss tangent; feed width and the
    /// length of feed each side of the part; DC line width.
    pub pcb_h: f64,
    pub pcb_er: f64,
    pub pcb_tand: f64,
    pub w_feed: f64,
    pub feed: f64,
    pub w_dc: f64,
    /// Board past the part (y), air over the part.
    pub margin: f64,
    pub air: f64,
    /// Copper loss (RMS roughness, µm); None: perfect conductor.
    pub rough_um: Option<f64>,
    /// Drive the DC line's ports too (RF-to-DC isolation); otherwise they
    /// are matched terminations.
    pub dc_ports: bool,
    /// Castellations cut flush with the part's sides (half-cylinders,
    /// quarters at the corners, filled with solder, as the X2AS's), rather
    /// than whole cylinders standing half outside the part.
    pub cast_cut: bool,
    /// The box's top radiates (open air over the part, as the X2AS was
    /// measured) rather than a metal lid `air` over the board. The lid
    /// made a parallel-plate guide with the board's ground: at 6 GHz 3.7%
    /// of the RF left the ports in its modes (2.0% open, with `air` 6).
    pub open_top: bool,
    /// Ground castellations beside each RF castellation, this far from it
    /// (y), with board pads and vias: a ground-signal-ground launch whose
    /// return current runs close to the RF path. 0: none (corners only).
    pub side_gnd: f64,
    /// Vias joining the part's internal and top ground planes in two rows
    /// beside the stripline (it becomes a shielded channel, and the
    /// parallel-plate modes between the planes are pushed up in
    /// frequency): the pitch along the line, 0 none; each row `stitch_off`
    /// from the line's centre; via radius `stitch_r`.
    pub stitch: f64,
    pub stitch_off: f64,
    pub stitch_r: f64,
    /// How the RF path gets into the part: castellations at the edges (as
    /// the X2AS outline), or vias inside it (as LTCC crossovers do).
    pub launch: Launch,
    /// Via launch: the RF via this far in from the part's edge, its
    /// radius; the pad and the narrowed feed under the part `w_pad` wide
    /// with `pad_gap` to the bottom ground; a ring of ground vias `ring_r`
    /// round it; the DC channel's gap to the bottom ground each side; the
    /// pitch of the ground via grid tying the bottom pads to the internal
    /// plane and the board's ground.
    pub rf_in: f64,
    pub rf_r: f64,
    pub w_pad: f64,
    pub pad_gap: f64,
    pub ring_r: f64,
    pub ch_gap: f64,
    pub gnd_pitch: f64,
    /// Via launch: fences of ground vias at this pitch along both edges of
    /// the DC channel and both sides of each feed notch, from the board's
    /// ground to the internal plane (they stop the parallel-plate modes
    /// the RF vias launch from reaching the DC line). 0: none.
    pub fence: f64,
}

/// See [`Crossover::launch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    Castellation,
    Via,
}

impl Default for Crossover {
    fn default() -> Self {
        Crossover {
            body: 5.08,
            thick: 1.19,
            er: 3.5,
            tand: 0.0018,
            z_gnd: 0.30,
            z_strip: 0.745,
            w_strip: 0.45,
            w_end: 0.45,
            taper: 0.0,
            r_cast: 0.20,
            clear: 0.45,
            pcb_h: 0.508,
            pcb_er: 3.55,
            pcb_tand: 0.0027,
            w_feed: 1.10,
            feed: 3.0,
            w_dc: 0.30,
            margin: 3.0,
            air: 6.0,
            rough_um: Some(0.5),
            dc_ports: false,
            cast_cut: true,
            open_top: true,
            side_gnd: 0.0,
            stitch: 0.0,
            stitch_off: 0.75,
            stitch_r: 0.10,
            launch: Launch::Castellation,
            rf_in: 0.6,
            rf_r: 0.15,
            w_pad: 0.5,
            pad_gap: 0.25,
            ring_r: 0.85,
            ch_gap: 0.25,
            gnd_pitch: 0.8,
            fence: 0.5,
        }
    }
}

impl Crossover {
    /// Sets a dimension by name (mm, or the plain number for er and tand);
    /// false for an unknown name.
    pub fn set(&mut self, key: &str, v: f64) -> bool {
        let f = match key {
            "body" => &mut self.body,
            "thick" => &mut self.thick,
            "er" => &mut self.er,
            "tand" => &mut self.tand,
            "z_gnd" => &mut self.z_gnd,
            "z_strip" => &mut self.z_strip,
            "w_strip" => &mut self.w_strip,
            "w_end" => &mut self.w_end,
            "taper" => &mut self.taper,
            "r_cast" => &mut self.r_cast,
            "clear" => &mut self.clear,
            "pcb_h" => &mut self.pcb_h,
            "pcb_er" => &mut self.pcb_er,
            "pcb_tand" => &mut self.pcb_tand,
            "w_feed" => &mut self.w_feed,
            "feed" => &mut self.feed,
            "w_dc" => &mut self.w_dc,
            "margin" => &mut self.margin,
            "air" => &mut self.air,
            "rough" => {
                self.rough_um = if v < 0.0 { None } else { Some(v) };
                return true;
            }
            "dc_ports" => {
                self.dc_ports = v != 0.0;
                return true;
            }
            "cast_cut" => {
                self.cast_cut = v != 0.0;
                return true;
            }
            "open_top" => {
                self.open_top = v != 0.0;
                return true;
            }
            "side_gnd" => &mut self.side_gnd,
            "stitch" => &mut self.stitch,
            "stitch_off" => &mut self.stitch_off,
            "stitch_r" => &mut self.stitch_r,
            "launch" => {
                // 0: castellations, 1: vias.
                self.launch = if v != 0.0 {
                    Launch::Via
                } else {
                    Launch::Castellation
                };
                return true;
            }
            "rf_in" => &mut self.rf_in,
            "rf_r" => &mut self.rf_r,
            "w_pad" => &mut self.w_pad,
            "pad_gap" => &mut self.pad_gap,
            "ring_r" => &mut self.ring_r,
            "ch_gap" => &mut self.ch_gap,
            "gnd_pitch" => &mut self.gnd_pitch,
            "fence" => &mut self.fence,
            _ => return false,
        };
        *f = v;
        true
    }

    /// The names `set` takes, for help text.
    pub const KEYS: &'static [&'static str] = &[
        "body",
        "thick",
        "er",
        "tand",
        "z_gnd",
        "z_strip",
        "w_strip",
        "w_end",
        "taper",
        "r_cast",
        "clear",
        "pcb_h",
        "pcb_er",
        "pcb_tand",
        "w_feed",
        "feed",
        "w_dc",
        "margin",
        "air",
        "rough",
        "dc_ports",
        "cast_cut",
        "open_top",
        "side_gnd",
        "stitch",
        "stitch_off",
        "stitch_r",
        "launch",
        "rf_in",
        "rf_r",
        "w_pad",
        "pad_gap",
        "ring_r",
        "ch_gap",
        "gnd_pitch",
        "fence",
    ];

    /// What is wrong with the dimensions, if anything.
    pub fn check(&self) -> Result<(), String> {
        let c = self;
        if !(c.body > 4.0 * c.r_cast && c.thick > 0.0 && c.er >= 1.0 && c.pcb_er >= 1.0) {
            return Err("body, thick, er: out of range".into());
        }
        if !(0.0 < c.z_gnd && c.z_gnd < c.z_strip && c.z_strip < c.thick) {
            return Err("need 0 < z_gnd < z_strip < thick".into());
        }
        if c.clear <= c.r_cast {
            return Err("clear must be larger than r_cast".into());
        }
        if c.w_feed >= c.body - 2.0 * (c.r_cast + 0.45)
            || c.w_dc >= c.body - 2.0 * (c.r_cast + 0.45)
        {
            return Err("the feed or DC line is too wide to pass the ground corners".into());
        }
        if c.stitch > 0.0 {
            let w = c.w_strip.max(c.w_end) / 2.0;
            if c.stitch < 4.0 * c.stitch_r || c.stitch_r <= 0.0 {
                return Err("stitch: pitch at least 4 via radii".into());
            }
            if c.stitch_off < w + c.stitch_r + 0.15
                || c.stitch_off + c.stitch_r > c.body / 2.0 - 0.6
            {
                return Err(format!(
                    "stitch_off: {:.2} to {:.2} mm here",
                    w + c.stitch_r + 0.15,
                    c.body / 2.0 - 0.6 - c.stitch_r
                ));
            }
        }
        if c.side_gnd > 0.0 {
            // Clear of the feed and the internal ground's clearance, short
            // of the corner pads.
            let lo = (c.w_feed / 2.0 + SIDE_PAD + 0.1).max(c.clear + c.r_cast);
            let hi = c.body / 2.0 - 0.45 - SIDE_PAD - 0.1;
            if c.side_gnd < lo || c.side_gnd > hi {
                return Err(format!("side_gnd: {lo:.2} to {hi:.2} mm here (or 0)"));
            }
        }
        if c.taper < 0.0 || 2.0 * c.taper > c.body {
            return Err("taper: 0 to half the body".into());
        }
        if c.w_strip <= 0.0 || c.w_end <= 0.0 || c.pcb_h <= 0.0 || c.feed <= 0.0 {
            return Err("widths, pcb_h and feed must be positive".into());
        }
        Ok(())
    }

    /// The 3D FEM model.
    pub fn model(&self) -> Result<Model, String> {
        self.check()?;
        if self.launch == Launch::Via {
            return self.model_via();
        }
        let c = *self;
        let (bx0, bx1) = (c.feed, c.feed + c.body);
        let (by0, by1) = (c.margin, c.margin + c.body);
        let (xmax, ymax) = (bx1 + c.feed, by1 + c.margin);
        let (xc, yc) = ((bx0 + bx1) / 2.0, (by0 + by1) / 2.0);
        let top = c.thick + c.air;
        let m = |v: f64| v * MM;
        let bx = |lo: [f64; 3], hi: [f64; 3], fill: Fill| Solid {
            shape: Shape::Box {
                lo: [m(lo[0]), m(lo[1]), m(lo[2])],
                hi: [m(hi[0]), m(hi[1]), m(hi[2])],
            },
            fill,
        };
        let cyl = |x: f64, y: f64, r: f64, z0: f64, z1: f64, net: u32| Solid {
            shape: Shape::Cyl {
                axis: 2,
                c: [m(x), m(y)],
                r: m(r),
                lo: m(z0),
                hi: m(z1),
            },
            fill: Fill::Pec { net },
        };
        let mut solids = vec![
            bx(
                [0.0, 0.0, -c.pcb_h],
                [xmax, ymax, 0.0],
                Fill::Dielectric {
                    er: c.pcb_er,
                    tand: c.pcb_tand,
                },
            ),
            bx(
                [bx0, by0, 0.0],
                [bx1, by1, c.thick],
                Fill::Dielectric {
                    er: c.er,
                    tand: c.tand,
                },
            ),
        ];
        // RF castellations: board to stripline, cut flush with the body's
        // sides below (`cast_cut`; else half outside it, as a solder fillet).
        solids.push(cyl(bx0, yc, c.r_cast, 0.0, c.z_strip, 1));
        solids.push(cyl(bx1, yc, c.r_cast, 0.0, c.z_strip, 1));
        // Ground corners: castellations through the body, the board's pads
        // under them, and vias to the board's ground: one at the corner, one
        // out past it.
        let corners = [
            (bx0, by0, -1.0, -1.0),
            (bx1, by0, 1.0, -1.0),
            (bx0, by1, -1.0, 1.0),
            (bx1, by1, 1.0, 1.0),
        ];
        let (pad_out, pad_in, via_r, via_out) = (1.0, 0.45, 0.15, 0.7);
        let mut sheets = Vec::new();
        let rect = |x0: f64, y0: f64, x1: f64, y1: f64| -> Vec<[f64; 2]> {
            let (x0, x1) = (x0.min(x1), x0.max(x1));
            let (y0, y1) = (y0.min(y1), y0.max(y1));
            vec![
                [m(x0), m(y0)],
                [m(x1), m(y0)],
                [m(x1), m(y1)],
                [m(x0), m(y1)],
            ]
        };
        let sheet =
            |z: f64, poly: Vec<[f64; 2]>, holes: Vec<([f64; 2], [f64; 2], f64)>, net: u32| Sheet {
                axis: 2,
                at: m(z),
                poly,
                holes,
                disc: None,
                net,
            };
        for &(x, y, sx, sy) in &corners {
            solids.push(cyl(x, y, c.r_cast, 0.0, c.thick, 0));
            solids.push(cyl(x, y, via_r, -c.pcb_h, 0.0, 0));
            solids.push(cyl(
                x + sx * via_out,
                y + sy * via_out,
                via_r,
                -c.pcb_h,
                0.0,
                0,
            ));
            sheets.push(sheet(
                0.0,
                rect(
                    x + sx * pad_out,
                    y + sy * pad_out,
                    x - sx * pad_in,
                    y - sy * pad_in,
                ),
                Vec::new(),
                0,
            ));
        }
        // Side grounds: castellations through the body beside each RF one,
        // pads on the board (clear of the feed) and vias to its ground.
        if c.side_gnd > 0.0 {
            for (x, sx) in [(bx0, -1.0), (bx1, 1.0)] {
                for sy in [-1.0, 1.0] {
                    let y = yc + sy * c.side_gnd;
                    solids.push(cyl(x, y, c.r_cast, 0.0, c.thick, 0));
                    solids.push(cyl(x, y, via_r, -c.pcb_h, 0.0, 0));
                    solids.push(cyl(x + sx * via_out, y, via_r, -c.pcb_h, 0.0, 0));
                    sheets.push(sheet(
                        0.0,
                        rect(
                            x + sx * pad_out,
                            y - SIDE_PAD,
                            x - sx * pad_in,
                            y + SIDE_PAD,
                        ),
                        Vec::new(),
                        0,
                    ));
                }
            }
        }
        // Board: the feeds run in under the castellations; the DC line runs
        // the board's length under the part.
        sheets.push(sheet(
            0.0,
            rect(
                0.0,
                yc - c.w_feed / 2.0,
                bx0 + c.r_cast,
                yc + c.w_feed / 2.0,
            ),
            Vec::new(),
            1,
        ));
        sheets.push(sheet(
            0.0,
            rect(
                bx1 - c.r_cast,
                yc - c.w_feed / 2.0,
                xmax,
                yc + c.w_feed / 2.0,
            ),
            Vec::new(),
            1,
        ));
        sheets.push(sheet(
            0.0,
            rect(xc - c.w_dc / 2.0, 0.0, xc + c.w_dc / 2.0, ymax),
            Vec::new(),
            2,
        ));
        // Stitching: rows of vias from the internal ground to the top one,
        // either side of the stripline, clear of the RF castellations'
        // clearances, centred on the body.
        if c.stitch > 0.0 {
            let (x0, x1) = (
                bx0 + c.clear + c.stitch_r + 0.1,
                bx1 - c.clear - c.stitch_r - 0.1,
            );
            let n = ((x1 - x0) / c.stitch).floor() as usize + 1;
            let start = xc - (n - 1) as f64 * c.stitch / 2.0;
            for k in 0..n {
                let x = start + k as f64 * c.stitch;
                for sy in [-1.0, 1.0] {
                    solids.push(cyl(
                        x,
                        yc + sy * c.stitch_off,
                        c.stitch_r,
                        c.z_gnd,
                        c.thick,
                        0,
                    ));
                }
            }
        }
        // The part: internal ground (cleared round the RF castellations),
        // the stripline, the top ground.
        let body = rect(bx0, by0, bx1, by1);
        let hole = |x: f64| ([m(x), m(yc)], [m(x), m(yc)], m(c.clear));
        sheets.push(sheet(c.z_gnd, body.clone(), vec![hole(bx0), hole(bx1)], 0));
        // The stripline: its ends `w_end` wide for `taper`, the middle
        // `w_strip`, as one outline.
        let (we, ws) = (c.w_end / 2.0, c.w_strip / 2.0);
        let strip = if c.taper > 0.0 && (c.w_end - c.w_strip).abs() > 1e-9 {
            let (xa, xb) = (bx0 + c.taper, bx1 - c.taper);
            vec![
                [m(bx0), m(yc - we)],
                [m(xa), m(yc - we)],
                [m(xa), m(yc - ws)],
                [m(xb), m(yc - ws)],
                [m(xb), m(yc - we)],
                [m(bx1), m(yc - we)],
                [m(bx1), m(yc + we)],
                [m(xb), m(yc + we)],
                [m(xb), m(yc + ws)],
                [m(xa), m(yc + ws)],
                [m(xa), m(yc + we)],
                [m(bx0), m(yc + we)],
            ]
        } else {
            rect(bx0, yc - ws, bx1, yc + ws)
        };
        sheets.push(sheet(c.z_strip, strip, Vec::new(), 1));
        sheets.push(sheet(c.thick, body, Vec::new(), 0));
        // Castellations cut flush: air over the body's height all round it,
        // after them (later solids win), leaves the half inside each side
        // and the quarter inside each corner.
        if c.cast_cut {
            let air = Fill::Dielectric { er: 1.0, tand: 0.0 };
            solids.push(bx([0.0, 0.0, 0.0], [bx0, ymax, c.thick], air));
            solids.push(bx([bx1, 0.0, 0.0], [xmax, ymax, c.thick], air));
            solids.push(bx([bx0, 0.0, 0.0], [bx1, by0, c.thick], air));
            solids.push(bx([bx0, by1, 0.0], [bx1, ymax, c.thick], air));
        }
        // Reference planes at the part's edges. The DC ports are matched
        // terminations unless asked for (they cost two more solves).
        let port = |name: &str, axis: usize, high: bool, signal: u32| {
            let (span, deembed) = if axis == 0 {
                (ymax, c.feed)
            } else {
                (xmax, c.margin)
            };
            Port {
                name: name.into(),
                axis,
                high,
                lo: [0.0, m(-c.pcb_h)],
                hi: [m(span), m(top)],
                mode: Mode::Tem { signal },
                deembed: m(deembed),
                passive: signal == 2 && !c.dc_ports,
            }
        };
        Ok(Model {
            spec_ghz: None,
            lo: [0.0, 0.0, m(-c.pcb_h)],
            hi: [m(xmax), m(ymax), m(top)],
            walls: {
                let mut w = [Wall::Pec; 6];
                if c.open_top {
                    w[5] = Wall::Radiation;
                }
                w
            },
            er: 1.0,
            solids,
            sheets,
            ports: vec![
                port("RF1", 0, false, 1),
                port("RF2", 0, true, 1),
                port("DC1", 1, false, 2),
                port("DC2", 1, true, 2),
            ],
            copper: c.rough_um.map(|r| Copper {
                rough_um: r,
                sigma: crate::filter_line::COPPER,
                // The bottom of the box is the board's ground plane.
                walls: [false, false, false, false, true, false],
            }),
            lumped: Vec::new(),
        })
    }

    /// The via launch: the part's bottom is ground (two pads with a channel
    /// between them for the DC line), each RF path goes up a via from a pad
    /// inside the part, fed through a notch in the bottom ground and
    /// ringed by ground vias, and a grid of vias ties the bottom ground to
    /// the internal plane and the board's ground. No castellations.
    fn model_via(&self) -> Result<Model, String> {
        let c = *self;
        let notch = c.w_pad / 2.0 + c.pad_gap;
        let ch = c.w_dc / 2.0 + c.ch_gap;
        if c.rf_r <= 0.0 || c.w_pad < 2.0 * c.rf_r || c.pad_gap <= 0.0 || c.ch_gap <= 0.0 {
            return Err(
                "via launch: rf_r, w_pad (>= the via), pad_gap and ch_gap must be positive".into(),
            );
        }
        if c.rf_in < c.w_pad / 2.0 + 0.1 || c.rf_in + notch + 0.3 > c.body / 2.0 - ch {
            return Err(
                "rf_in: the RF pad must sit inside the part, clear of the DC channel".into(),
            );
        }
        // The ring vias at ±120° sit beside the notch: at least 0.1 mm of
        // ground between them and it (via radius 0.12).
        let ring_min = ((notch + 0.22) / 0.866).max(c.rf_r + 0.35);
        if c.ring_r < ring_min {
            return Err(format!("ring_r: at least {ring_min:.2} mm here"));
        }
        if c.feed < NECK + 0.3 {
            return Err(format!("via launch: feed at least {:.1} mm", NECK + 0.3));
        }
        if c.gnd_pitch < 0.4 {
            return Err("gnd_pitch: at least 0.4 mm".into());
        }
        let (bx0, bx1) = (c.feed, c.feed + c.body);
        let (by0, by1) = (c.margin, c.margin + c.body);
        let (xmax, ymax) = (bx1 + c.feed, by1 + c.margin);
        let (xc, yc) = ((bx0 + bx1) / 2.0, (by0 + by1) / 2.0);
        let top = c.thick + c.air;
        let (rf1, rf2) = (bx0 + c.rf_in, bx1 - c.rf_in);
        let m = |v: f64| v * MM;
        let via_r = 0.12;
        let cyl = |x: f64, y: f64, r: f64, z0: f64, z1: f64, net: u32| Solid {
            shape: Shape::Cyl {
                axis: 2,
                c: [m(x), m(y)],
                r: m(r),
                lo: m(z0),
                hi: m(z1),
            },
            fill: Fill::Pec { net },
        };
        let rect = |x0: f64, y0: f64, x1: f64, y1: f64| -> Vec<[f64; 2]> {
            let (x0, x1) = (x0.min(x1), x0.max(x1));
            let (y0, y1) = (y0.min(y1), y0.max(y1));
            vec![
                [m(x0), m(y0)],
                [m(x1), m(y0)],
                [m(x1), m(y1)],
                [m(x0), m(y1)],
            ]
        };
        let sheet =
            |z: f64, poly: Vec<[f64; 2]>, holes: Vec<([f64; 2], [f64; 2], f64)>, net: u32| Sheet {
                axis: 2,
                at: m(z),
                poly,
                holes,
                disc: None,
                net,
            };
        let dbox = |lo: [f64; 3], hi: [f64; 3], er: f64, tand: f64| Solid {
            shape: Shape::Box {
                lo: [m(lo[0]), m(lo[1]), m(lo[2])],
                hi: [m(hi[0]), m(hi[1]), m(hi[2])],
            },
            fill: Fill::Dielectric { er, tand },
        };
        let mut solids = vec![
            dbox(
                [0.0, 0.0, -c.pcb_h],
                [xmax, ymax, 0.0],
                c.pcb_er,
                c.pcb_tand,
            ),
            dbox([bx0, by0, 0.0], [bx1, by1, c.thick], c.er, c.tand),
        ];
        let mut sheets = Vec::new();
        // RF vias, pad to stripline.
        for x in [rf1, rf2] {
            solids.push(cyl(x, yc, c.rf_r, 0.0, c.z_strip, 1));
        }
        // Ground rings: five vias each, none toward the feed. Four run the
        // full height; the one on the stripline's side stops at the internal
        // plane, under the line.
        let mut taken: Vec<(f64, f64)> = Vec::new();
        for (x, out) in [(rf1, -1.0), (rf2, 1.0)] {
            for deg in [0.0f64, 60.0, -60.0, 120.0, -120.0] {
                let a = deg.to_radians();
                let (vx, vy) = (x - out * c.ring_r * a.cos(), yc + c.ring_r * a.sin());
                let z1 = if deg == 0.0 { c.z_gnd } else { c.thick };
                solids.push(cyl(vx, vy, via_r, 0.0, z1, 0));
                taken.push((vx, vy));
            }
        }
        // Fences: rows of ground vias along both edges of the DC channel
        // (the part's length) and both sides of each feed notch, from the
        // board's ground to the internal plane, skipping where a ring via
        // already stands.
        if c.fence > 0.0 {
            let mut fence = |x: f64, y: f64, taken: &mut Vec<(f64, f64)>| {
                if taken
                    .iter()
                    .any(|&(tx, ty)| (x - tx).hypot(y - ty) < 2.0 * via_r + 0.15)
                {
                    return;
                }
                solids.push(cyl(x, y, via_r, -c.pcb_h, c.z_gnd, 0));
                taken.push((x, y));
            };
            let row = |a: f64, b: f64| -> Vec<f64> {
                let n = ((b - a) / c.fence).floor() as usize;
                let s = a + (b - a - n as f64 * c.fence) / 2.0;
                (0..=n).map(|k| s + k as f64 * c.fence).collect()
            };
            let off = ch + via_r + 0.1;
            for y in row(by0 + 0.25, by1 - 0.25) {
                fence(xc - off, y, &mut taken);
                fence(xc + off, y, &mut taken);
            }
            let side = notch + via_r + 0.1;
            let reach = c.w_pad / 2.0 + c.pad_gap;
            for (a, b) in [(bx0 + 0.2, rf1 + reach), (rf2 - reach, bx1 - 0.2)] {
                for x in row(a, b) {
                    fence(x, yc - side, &mut taken);
                    fence(x, yc + side, &mut taken);
                }
            }
        }
        // The ground grid: bottom pads to the internal plane and down
        // through the board, clear of the channel, the notches and rings.
        let n_x = ((c.body - 0.7) / c.gnd_pitch).floor() as usize;
        let n_y = n_x;
        let step = |n: usize, lo: f64, span: f64| -> Vec<f64> {
            let used = n as f64 * c.gnd_pitch;
            let s = lo + (span - used) / 2.0;
            (0..=n).map(|k| s + k as f64 * c.gnd_pitch).collect()
        };
        for &x in &step(n_x, bx0, c.body) {
            for &y in &step(n_y, by0, c.body) {
                let near_edge = x < bx0 + 0.3 || x > bx1 - 0.3 || y < by0 + 0.3 || y > by1 - 0.3;
                let in_channel = (x - xc).abs() < ch + via_r + 0.1;
                // The rectangular notch runs in to the pad's far side.
                let in_notch = (y - yc).abs() < notch + via_r + 0.1
                    && (x < rf1 + notch + via_r + 0.1 || x > rf2 - notch - via_r - 0.1);
                let near_ring = [rf1, rf2]
                    .iter()
                    .any(|&rx| (x - rx).hypot(y - yc) < c.ring_r + via_r + 0.2);
                let near_taken = taken
                    .iter()
                    .any(|&(tx, ty)| (x - tx).hypot(y - ty) < 2.0 * via_r + 0.15);
                if near_edge || in_channel || in_notch || near_ring || near_taken {
                    continue;
                }
                solids.push(cyl(x, y, via_r, -c.pcb_h, c.z_gnd, 0));
            }
        }
        // Bottom ground (soldered to the board's pads: one sheet at z = 0),
        // either side of the DC channel, notched for the feeds.
        // The notch is rectangular, not round: the starting mesh lands on
        // straight polygon edges, so the narrow gap to the feed is meshed
        // on both sides (a curved hole edge across a coarse cell shorted
        // the feed to the ground).
        let (wf, wp) = (c.w_feed / 2.0, c.w_pad / 2.0);
        let ground = |edge: f64, inner: f64, nx: f64| -> Vec<[f64; 2]> {
            // The part's edge at `edge`, the channel side at `inner`, the
            // notch from the edge in to `nx`.
            let pts = [
                [edge, by0],
                [inner, by0],
                [inner, by1],
                [edge, by1],
                [edge, yc + notch],
                [nx, yc + notch],
                [nx, yc - notch],
                [edge, yc - notch],
            ];
            pts.iter().map(|p| [m(p[0]), m(p[1])]).collect()
        };
        sheets.push(sheet(
            0.0,
            ground(bx0, xc - ch, rf1 + wp + c.pad_gap),
            Vec::new(),
            0,
        ));
        sheets.push(sheet(
            0.0,
            ground(bx1, xc + ch, rf2 - wp - c.pad_gap),
            Vec::new(),
            0,
        ));
        // Feeds: 50 ohm microstrip, narrowed to the pad width over its last
        // NECK before the part (the notch is narrower than the microstrip:
        // full width at the edge would touch the bottom ground), then the
        // pad width under the part to the via.
        let (n0, n1) = (bx0 - NECK, bx1 + NECK);
        sheets.push(sheet(0.0, rect(0.0, yc - wf, n0, yc + wf), Vec::new(), 1));
        sheets.push(sheet(
            0.0,
            rect(n0, yc - wp, rf1 + wp, yc + wp),
            Vec::new(),
            1,
        ));
        sheets.push(sheet(
            0.0,
            rect(rf2 - wp, yc - wp, n1, yc + wp),
            Vec::new(),
            1,
        ));
        sheets.push(sheet(0.0, rect(n1, yc - wf, xmax, yc + wf), Vec::new(), 1));
        // The DC line, the board's length, through the channel.
        sheets.push(sheet(
            0.0,
            rect(xc - c.w_dc / 2.0, 0.0, xc + c.w_dc / 2.0, ymax),
            Vec::new(),
            2,
        ));
        // Internal ground (cleared round the RF vias), stripline, top.
        let body = rect(bx0, by0, bx1, by1);
        let hole = |x: f64| ([m(x), m(yc)], [m(x), m(yc)], m(c.clear.max(c.rf_r + 0.25)));
        sheets.push(sheet(c.z_gnd, body.clone(), vec![hole(rf1), hole(rf2)], 0));
        let (we, ws) = (c.w_end / 2.0, c.w_strip / 2.0);
        let strip = if c.taper > 0.0 && (c.w_end - c.w_strip).abs() > 1e-9 {
            let (xa, xb) = (rf1 + c.taper, rf2 - c.taper);
            vec![
                [m(rf1), m(yc - we)],
                [m(xa), m(yc - we)],
                [m(xa), m(yc - ws)],
                [m(xb), m(yc - ws)],
                [m(xb), m(yc - we)],
                [m(rf2), m(yc - we)],
                [m(rf2), m(yc + we)],
                [m(xb), m(yc + we)],
                [m(xb), m(yc + ws)],
                [m(xa), m(yc + ws)],
                [m(xa), m(yc + we)],
                [m(rf1), m(yc + we)],
            ]
        } else {
            rect(rf1, yc - ws, rf2, yc + ws)
        };
        sheets.push(sheet(c.z_strip, strip, Vec::new(), 1));
        sheets.push(sheet(c.thick, body, Vec::new(), 0));
        // Stitching above the internal plane, between the rings.
        if c.stitch > 0.0 {
            let (x0, x1) = (
                rf1 + c.ring_r + c.stitch_r + 0.2,
                rf2 - c.ring_r - c.stitch_r - 0.2,
            );
            if x1 > x0 {
                let n = ((x1 - x0) / c.stitch).floor() as usize + 1;
                let start = xc - (n - 1) as f64 * c.stitch / 2.0;
                for k in 0..n {
                    let x = start + k as f64 * c.stitch;
                    for sy in [-1.0, 1.0] {
                        solids.push(cyl(
                            x,
                            yc + sy * c.stitch_off,
                            c.stitch_r,
                            c.z_gnd,
                            c.thick,
                            0,
                        ));
                    }
                }
            }
        }
        let port = |name: &str, axis: usize, high: bool, signal: u32| {
            let (span, deembed) = if axis == 0 {
                (ymax, c.feed)
            } else {
                (xmax, c.margin)
            };
            Port {
                name: name.into(),
                axis,
                high,
                lo: [0.0, m(-c.pcb_h)],
                hi: [m(span), m(top)],
                mode: Mode::Tem { signal },
                deembed: m(deembed),
                passive: signal == 2 && !c.dc_ports,
            }
        };
        Ok(Model {
            spec_ghz: None,
            lo: [0.0, 0.0, m(-c.pcb_h)],
            hi: [m(xmax), m(ymax), m(top)],
            walls: {
                let mut w = [Wall::Pec; 6];
                if c.open_top {
                    w[5] = Wall::Radiation;
                }
                w
            },
            er: 1.0,
            solids,
            sheets,
            ports: vec![
                port("RF1", 0, false, 1),
                port("RF2", 0, true, 1),
                port("DC1", 1, false, 2),
                port("DC2", 1, true, 2),
            ],
            copper: c.rough_um.map(|r| Copper {
                rough_um: r,
                sigma: crate::filter_line::COPPER,
                walls: [false, false, false, false, true, false],
            }),
            lumped: Vec::new(),
        })
    }
}

/// The X2AS-class limits: (from GHz, to GHz, return loss at least dB,
/// insertion loss at most dB).
pub const LIMITS: [(f64, f64, f64, f64); 3] = [
    (0.0, 2.5, 20.0, 0.05),
    (2.5, 3.5, 17.0, 0.10),
    (3.5, 6.0, 15.0, 0.15),
];

/// One band's worst figures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub lo: f64,
    pub hi: f64,
    pub rl_min: f64,
    pub rl_limit: f64,
    pub il_max: f64,
    pub il_limit: f64,
}

impl Band {
    pub fn pass(&self) -> bool {
        self.rl_min >= self.rl_limit && self.il_max <= self.il_limit
    }
}

/// The worst return loss (of S11 and S22) and insertion loss (S21) in each
/// band, from (GHz, |S11|, |S21|, |S22|) points.
pub fn grade(points: &[(f64, f64, f64, f64)]) -> Vec<Band> {
    LIMITS
        .iter()
        .filter_map(|&(lo, hi, rl, il)| {
            let pts: Vec<_> = points
                .iter()
                .filter(|p| p.0 > 0.0 && p.0 >= lo - 1e-9 && p.0 <= hi + 1e-9)
                .collect();
            if pts.is_empty() {
                return None;
            }
            let db = |x: f64| -20.0 * x.max(1e-12).log10();
            Some(Band {
                lo,
                hi,
                rl_min: pts
                    .iter()
                    .map(|p| db(p.1).min(db(p.3)))
                    .fold(f64::INFINITY, f64::min),
                rl_limit: rl,
                il_max: pts
                    .iter()
                    .map(|p| db(p.2))
                    .fold(f64::NEG_INFINITY, f64::max),
                il_limit: il,
            })
        })
        .collect()
}

/// The grade as text, one band a line.
pub fn report(bands: &[Band]) -> String {
    let mut o = String::new();
    for b in bands {
        o.push_str(&format!(
            "{:>4.1}-{:<4.1} GHz  RL {:>5.1} dB (>= {:>4.1})  IL {:.3} dB (<= {:.2})  {}\n",
            b.lo,
            b.hi,
            b.rl_min,
            b.rl_limit,
            b.il_max,
            b.il_limit,
            if b.pass() { "pass" } else { "FAIL" }
        ));
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_is_consistent() {
        let c = Crossover::default();
        let m = c.model().unwrap();
        assert_eq!(m.ports.len(), 4);
        // Every solid and sheet inside the box (the castellations' outer
        // halves sit over the board, inside it).
        for s in &m.solids {
            let (lo, hi) = match s.shape {
                Shape::Box { lo, hi } => (lo, hi),
                Shape::Prism { .. } | Shape::Loft { .. } => unreachable!(),
                Shape::Cyl { c, r, lo, hi, .. } => {
                    ([c[0] - r, c[1] - r, lo], [c[0] + r, c[1] + r, hi])
                }
            };
            for k in 0..3 {
                assert!(
                    lo[k] >= m.lo[k] - 1e-12 && hi[k] <= m.hi[k] + 1e-12,
                    "{s:?}"
                );
            }
        }
        // The RF feeds reach the x faces, the DC line the y faces.
        let x_touch = |net: u32| {
            m.sheets.iter().filter(|s| s.net == net).any(|s| {
                s.poly
                    .iter()
                    .any(|p| p[0] <= 1e-12 || p[0] >= m.hi[0] - 1e-12)
            })
        };
        let y_touch = |net: u32| {
            m.sheets.iter().filter(|s| s.net == net).any(|s| {
                s.poly
                    .iter()
                    .any(|p| p[1] <= 1e-12 || p[1] >= m.hi[1] - 1e-12)
            })
        };
        assert!(x_touch(1) && !y_touch(1));
        assert!(y_touch(2) && !x_touch(2));
        let mut bad = c;
        bad.z_strip = 2.0;
        assert!(bad.model().is_err());
        assert!(c.clone().set("w_strip", 0.5));
        assert!(!c.clone().set("nope", 1.0));
    }

    #[test]
    fn side_grounds() {
        let base = Crossover::default().model().unwrap();
        let c = Crossover {
            side_gnd: 1.3,
            ..Crossover::default()
        };
        let m = c.model().unwrap();
        // Four castellations and eight vias more, four pads.
        assert_eq!(m.solids.len(), base.solids.len() + 12);
        assert_eq!(m.sheets.len(), base.sheets.len() + 4);
        assert!(Crossover {
            side_gnd: 0.7,
            ..Crossover::default()
        }
        .model()
        .is_err());
    }

    #[test]
    fn stitching_vias() {
        let base = Crossover::default().model().unwrap();
        let c = Crossover {
            stitch: 0.8,
            ..Crossover::default()
        };
        let m = c.model().unwrap();
        // The cylinders added (the air cutting the castellations comes
        // after them).
        let cyl = |s: &&crate::fem3d::Solid| matches!(s.shape, Shape::Cyl { .. });
        let base_cyls = base.solids.iter().filter(cyl).count();
        let vias: Vec<_> = m
            .solids
            .iter()
            .filter(cyl)
            .skip(base_cyls)
            .cloned()
            .collect();
        // Rows either side of the line, from the internal ground to the top.
        assert!(
            vias.len() >= 6 && vias.len().is_multiple_of(2),
            "{}",
            vias.len()
        );
        for v in &vias {
            match v.shape {
                Shape::Cyl { lo, hi, c: cc, .. } => {
                    assert!((lo - c.z_gnd * MM).abs() < 1e-12 && (hi - c.thick * MM).abs() < 1e-12);
                    let yc = (c.margin + c.body / 2.0) * MM;
                    assert!(((cc[1] - yc).abs() - c.stitch_off * MM).abs() < 1e-12);
                }
                _ => panic!("not a via"),
            }
        }
        assert!(Crossover {
            stitch: 0.8,
            stitch_off: 0.3,
            ..Crossover::default()
        }
        .model()
        .is_err());
    }

    #[test]
    fn via_launch() {
        let c = Crossover {
            launch: Launch::Via,
            ..Crossover::default()
        };
        let m = c.model().unwrap();
        // No castellation-sized cylinders; two RF vias of net 1.
        let rf: Vec<_> = m
            .solids
            .iter()
            .filter(|s| s.fill == Fill::Pec { net: 1 })
            .collect();
        assert_eq!(rf.len(), 2);
        assert!(!m
            .solids
            .iter()
            .any(|s| matches!(s.shape, Shape::Cyl { r, .. } if (r - c.r_cast * MM).abs() < 1e-12)));
        // Ten ring vias and a ground grid besides.
        let gnd = m
            .solids
            .iter()
            .filter(|s| s.fill == Fill::Pec { net: 0 })
            .count();
        assert!(gnd > 10 + 8, "{gnd}");
        // No ground via in the DC channel, and none on the RF line's path
        // that reaches the stripline.
        let xc = (c.feed + c.body / 2.0) * MM;
        let yc = (c.margin + c.body / 2.0) * MM;
        for s in &m.solids {
            if let (Shape::Cyl { c: p, hi, .. }, Fill::Pec { net: 0 }) = (&s.shape, s.fill) {
                assert!((p[0] - xc).abs() > (c.w_dc / 2.0 + c.ch_gap) * MM, "{p:?}");
                if *hi > c.z_gnd * MM + 1e-12 {
                    assert!((p[1] - yc).abs() > (c.w_strip / 2.0) * MM, "{p:?}");
                }
            }
        }
        assert!(Crossover {
            launch: Launch::Via,
            ring_r: 0.3,
            ..Crossover::default()
        }
        .model()
        .is_err());
    }

    /// Distance from `q` to a polygon's outline, and whether it is inside.
    fn poly_dist(poly: &[[f64; 2]], q: [f64; 2]) -> (f64, bool) {
        let n = poly.len();
        let (mut d, mut inside) = (f64::INFINITY, false);
        for i in 0..n {
            let (a, b) = (poly[i], poly[(i + 1) % n]);
            d = d.min(crate::fdtd::seg_dist(q, a, b));
            if (a[1] > q[1]) != (b[1] > q[1])
                && q[0] < (b[0] - a[0]) * (q[1] - a[1]) / (b[1] - a[1]) + a[0]
            {
                inside = !inside;
            }
        }
        (d, inside)
    }

    #[test]
    fn fences_line_the_channel() {
        let c = Crossover {
            launch: Launch::Via,
            ..Crossover::default()
        };
        let none = Crossover { fence: 0.0, ..c }.model().unwrap();
        let m = c.model().unwrap();
        assert!(m.solids.len() > none.solids.len() + 10);
        // A row each side of the channel, the part's length, at the pitch.
        let xc = (c.feed + c.body / 2.0) * MM;
        let off = (c.w_dc / 2.0 + c.ch_gap + 0.12 + 0.1) * MM;
        let mut ys: Vec<f64> = m
            .solids
            .iter()
            .filter_map(|s| match s.shape {
                Shape::Cyl { c: p, .. } if (p[0] - (xc - off)).abs() < 1e-9 => Some(p[1]),
                _ => None,
            })
            .collect();
        ys.sort_by(|a, b| a.total_cmp(b));
        assert!(ys.len() >= 8, "{}", ys.len());
        for w in ys.windows(2) {
            assert!((w[1] - w[0] - c.fence * MM).abs() < 1e-9);
        }
        // No two vias overlap.
        let vias: Vec<([f64; 2], f64, f64, f64)> = m
            .solids
            .iter()
            .filter_map(|s| match s.shape {
                Shape::Cyl {
                    c: p, r, lo, hi, ..
                } => Some((p, r, lo, hi)),
                _ => None,
            })
            .collect();
        for (i, a) in vias.iter().enumerate() {
            for b in &vias[i + 1..] {
                let z_overlap = a.2.max(b.2) < a.3.min(b.3);
                let d = (a.0[0] - b.0[0]).hypot(a.0[1] - b.0[1]);
                assert!(!z_overlap || d > a.1 + b.1, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn via_launch_signals_clear_of_ground() {
        // Every signal sheet on the board's top copper keeps at least 0.1 mm
        // from the ground there (the feed was once wider than its notch).
        let m = Crossover {
            launch: Launch::Via,
            ..Crossover::default()
        }
        .model()
        .unwrap();
        let on_top = |s: &&Sheet| s.axis == 2 && s.at.abs() < 1e-12;
        let grounds: Vec<&Sheet> = m
            .sheets
            .iter()
            .filter(on_top)
            .filter(|s| s.net == 0)
            .collect();
        for s in m.sheets.iter().filter(on_top).filter(|s| s.net != 0) {
            let n = s.poly.len();
            for i in 0..n {
                let (a, b) = (s.poly[i], s.poly[(i + 1) % n]);
                for k in 0..=20 {
                    let t = k as f64 / 20.0;
                    let q = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                    for g in &grounds {
                        let (d, inside) = poly_dist(&g.poly, q);
                        assert!(
                            !inside && d >= 0.1 * MM - 1e-12,
                            "net {} at {q:?}: {d:e} m from ground",
                            s.net
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn tapered_strip() {
        let c = Crossover {
            taper: 0.6,
            w_end: 0.35,
            ..Crossover::default()
        };
        let m = c.model().unwrap();
        let strip = m.sheets.iter().find(|s| s.net == 1 && s.at > 0.0).unwrap();
        assert_eq!(strip.poly.len(), 12);
    }

    #[test]
    fn grades() {
        // A perfect through line passes; 0.2 dB loss at 5 GHz fails.
        let g = grade(&[
            (1.0, 0.01, 1.0, 0.01),
            (3.0, 0.05, 0.995, 0.05),
            (5.0, 0.1, 0.977, 0.1),
        ]);
        assert_eq!(g.len(), 3);
        assert!(g[0].pass() && g[1].pass());
        assert!(!g[2].pass(), "{}", report(&g));
    }
}
