//! A top-mount edge SMA launch onto a grounded coplanar line, for the 3D
//! FEM (`trace fem sma_top key=value`): the connector's body rests on the
//! board's top with its flange against the board edge, two arms on the
//! top pour, four posts down to the reference plane, and a thin centre
//! pin lying on the line. Dimensions default to SV Microwave's
//! 2921-61493 (its drawing and STEP model) on a CPWG 21.3 mil wide with
//! 6 mil gaps 15.8 mil over its ground.
//!
//! The connector's inside is not in the vendor's data: it is taken as a
//! 50 ohm PTFE coax round the pin up to the flange's back face (`bore`
//! and `bore_len` put a wider bore in the flange instead). Port 1 is that
//! coax, port 2 the line. Copper is a perfect, zero-thickness sheet as in
//! the other line models. Axes: x across, y along the line (board for
//! y > 0, the edge at y = 0), z up (the reference plane at z = 0).

use crate::fem3d::{Fill, Mode, Model, Port, Shape, Sheet, Solid, Wall};

/// Dimensions in mm.
#[derive(Clone, Debug)]
pub struct SmaTop {
    /// Line width, gap to the pour, laminate over the reference plane.
    pub w: f64,
    pub g: f64,
    pub h: f64,
    pub er: f64,
    pub tand: f64,
    /// Line length past the board edge.
    pub len: f64,
    /// Board below the reference plane (laminate).
    pub below: f64,
    /// Reference plane pulled back from the board edge.
    pub pullback: f64,
    /// Centre pin radius and its length on the board from the edge.
    pub pin_r: f64,
    pub pin_on: f64,
    /// Flange thickness; coax length behind it to the port.
    pub flange: f64,
    pub coax: f64,
    /// Bore radius round the pin in the flange (0: the 50 ohm coax's)
    /// and its length from the flange's back face; PTFE fill.
    pub bore: f64,
    pub bore_len: f64,
    pub er_ptfe: f64,
    /// Arms: inner and outer x, thickness, depth from the edge.
    pub arm_in: f64,
    pub arm_out: f64,
    pub arm_t: f64,
    pub arm_d: f64,
    /// Posts: radius, x, distances from the edge.
    pub post_r: f64,
    pub post_x: f64,
    pub post_y: [f64; 2],
    /// Ground vias along the line: pitch and radius (0 pitch: none).
    pub via_pitch: f64,
    pub via_r: f64,
}

impl Default for SmaTop {
    fn default() -> Self {
        SmaTop {
            w: 21.3 * 0.0254,
            g: 6.0 * 0.0254,
            h: 15.8 * 0.0254,
            er: 3.5,
            tand: 0.002,
            len: 8.0,
            below: 2.18,
            pullback: 0.25,
            pin_r: 0.1525,
            pin_on: 1.27,
            flange: 1.52,
            coax: 1.0,
            bore: 0.0,
            bore_len: 0.0,
            er_ptfe: 2.05,
            arm_in: 1.588,
            arm_out: 3.746,
            arm_t: 0.787,
            arm_d: 5.08,
            post_r: 0.4065,
            post_x: 2.664,
            post_y: [2.083, 4.293],
            via_pitch: 1.0,
            via_r: 0.15,
        }
    }
}

impl SmaTop {
    pub const KEYS: [&'static str; 22] = [
        "w",
        "g",
        "h",
        "er",
        "tand",
        "len",
        "below",
        "pullback",
        "pin_r",
        "pin_on",
        "flange",
        "coax",
        "bore",
        "bore_len",
        "er_ptfe",
        "arm_in",
        "arm_out",
        "arm_t",
        "arm_d",
        "post_r",
        "post_x",
        "via_pitch",
    ];

    /// Set a dimension by name (mm; w, g and h in mil); false if unknown.
    pub fn set(&mut self, k: &str, v: f64) -> bool {
        let mil = v * 0.0254;
        match k {
            "w" => self.w = mil,
            "g" => self.g = mil,
            "h" => self.h = mil,
            "er" => self.er = v,
            "tand" => self.tand = v,
            "len" => self.len = v,
            "below" => self.below = v,
            "pullback" => self.pullback = v,
            "pin_r" => self.pin_r = v,
            "pin_on" => self.pin_on = v,
            "flange" => self.flange = v,
            "coax" => self.coax = v,
            "bore" => self.bore = v,
            "bore_len" => self.bore_len = v,
            "er_ptfe" => self.er_ptfe = v,
            "arm_in" => self.arm_in = v,
            "arm_out" => self.arm_out = v,
            "arm_t" => self.arm_t = v,
            "arm_d" => self.arm_d = v,
            "post_r" => self.post_r = v,
            "post_x" => self.post_x = v,
            "via_pitch" => self.via_pitch = v,
            _ => return false,
        }
        true
    }

    /// Outer radius of a 50 ohm coax round the pin in PTFE.
    pub fn coax_r(&self) -> f64 {
        self.pin_r * (50.0 * self.er_ptfe.sqrt() / 59.96).exp()
    }

    pub fn model(&self) -> Result<Model, String> {
        let s = self;
        if s.w <= 0.0 || s.g <= 0.0 || s.h <= 0.0 || s.len <= s.arm_d {
            return Err("sma_top: w, g, h > 0 and len > arm_d".into());
        }
        let m = |v: f64| v * 1e-3;
        let half = s.arm_out + 2.0;
        let y0 = -(s.flange + s.coax);
        let zlo = -s.below - 0.5;
        let ztop = s.h + s.arm_t + 3.0;
        let zc = s.h + s.pin_r;
        let bx = |lo: [f64; 3], hi: [f64; 3], fill: Fill| Solid {
            shape: Shape::Box {
                lo: [m(lo[0]), m(lo[1]), m(lo[2])],
                hi: [m(hi[0]), m(hi[1]), m(hi[2])],
            },
            fill,
        };
        let pec = |net| Fill::Pec { net };
        let diel = |er, tand| Fill::Dielectric { er, tand };
        let ycyl = |r: f64, a: f64, b: f64, fill| Solid {
            shape: Shape::Cyl {
                axis: 1,
                c: [0.0, m(zc)],
                r: m(r),
                lo: m(a),
                hi: m(b),
            },
            fill,
        };
        let zcyl = |x: f64, y: f64, r: f64, a: f64, b: f64| Solid {
            shape: Shape::Cyl {
                axis: 2,
                c: [m(x), m(y)],
                r: m(r),
                lo: m(a),
                hi: m(b),
            },
            fill: pec(0),
        };
        let mut solids = vec![
            // The board: laminate over and under the reference plane.
            bx(
                [-half, 0.0, -s.below],
                [half, s.len, 0.0],
                diel(s.er, s.tand),
            ),
            bx([-half, 0.0, 0.0], [half, s.len, s.h], diel(s.er, s.tand)),
            // The connector's body and flange behind the edge, the coax
            // through it, and its PTFE.
            bx([-half, y0, zlo], [half, 0.0, ztop], pec(0)),
            ycyl(s.coax_r(), y0, 0.0, diel(s.er_ptfe, 0.0002)),
        ];
        if s.bore > 0.0 && s.bore_len > 0.0 {
            solids.push(ycyl(
                s.bore,
                -s.bore_len.min(s.flange),
                0.0,
                diel(s.er_ptfe, 0.0002),
            ));
        }
        // The pin, and solder under it onto the line (a pin only touching
        // the sheet along a line may not join it in the mesh).
        solids.push(ycyl(s.pin_r, y0, s.pin_on, pec(1)));
        solids.push(bx(
            [-0.8 * s.pin_r, 0.0, s.h],
            [0.8 * s.pin_r, s.pin_on, zc],
            pec(1),
        ));
        // Arms on the pour and posts down to the reference plane.
        for sx in [-1.0, 1.0] {
            let (a, b) = (sx * s.arm_in, sx * s.arm_out);
            solids.push(bx(
                [a.min(b), 0.0, s.h],
                [a.max(b), s.arm_d, s.h + s.arm_t],
                pec(0),
            ));
            for py in s.post_y {
                solids.push(zcyl(sx * s.post_x, py, s.post_r, 0.0, s.h + s.arm_t));
            }
        }
        // Ground vias along both gaps past the arms.
        let vx = s.w / 2.0 + s.g + 0.25 + s.via_r;
        if s.via_pitch > 0.0 {
            let mut y = s.arm_d + s.via_pitch / 2.0;
            while y < s.len - s.via_pitch / 2.0 {
                for sx in [-1.0, 1.0] {
                    solids.push(zcyl(sx * vx, y, s.via_r, 0.0, s.h));
                }
                y += s.via_pitch;
            }
        }
        let sheet = |at: f64, x0: f64, x1: f64, ya: f64, yb: f64, net| Sheet {
            axis: 2,
            at: m(at),
            poly: vec![
                [m(x0), m(ya)],
                [m(x1), m(ya)],
                [m(x1), m(yb)],
                [m(x0), m(yb)],
            ],
            holes: Vec::new(),
            disc: None,
            net,
        };
        let gx = s.w / 2.0 + s.g;
        let sheets = vec![
            sheet(0.0, -half, half, s.pullback, s.len, 0),
            sheet(s.h, -s.w / 2.0, s.w / 2.0, 0.0, s.len, 1),
            sheet(s.h, -half, -gx, 0.0, s.len, 0),
            sheet(s.h, gx, half, 0.0, s.len, 0),
        ];
        let port = |name: &str, high: bool| Port {
            name: name.into(),
            axis: 1,
            high,
            lo: [m(-half), m(zlo)],
            hi: [m(half), m(ztop)],
            mode: Mode::Tem { signal: 1 },
            deembed: 0.0,
            passive: false,
        };
        Ok(Model {
            spec_ghz: None,
            lo: [m(-half), m(y0), m(zlo)],
            hi: [m(half), m(s.len), m(ztop)],
            walls: [Wall::Pec; 6],
            er: 1.0,
            solids,
            sheets,
            ports: vec![port("SMA", false), port("Line", true)],
            copper: None,
            lumped: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sma_top_builds() {
        let s = SmaTop::default();
        assert!((s.coax_r() / s.pin_r - 3.3).abs() < 0.1);
        let m = s.model().unwrap();
        assert_eq!(m.ports.len(), 2);
        // 4 posts, 2 arms, pin and solder, body, PTFE, 2 laminates, vias.
        assert!(m.solids.len() > 12);
    }
}
