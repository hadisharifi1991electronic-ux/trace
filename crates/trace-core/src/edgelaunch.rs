//! An edge-mount SMA on a grounded coplanar line, with a matching section
//! under and past its pin: the line goes through a few steps of its own
//! width and gap to the pour, which an optimiser moves until S11 meets its
//! goals (`run`). The connector is in the model: flange, PTFE, pin lying on
//! the line, legs over and under the board (a common 9.5 mm square edge
//! SMA with a 1.27 mm pin unless changed).
//!
//! Axes as in `launch.rs`: x across, y along the line (board for y > 0,
//! its edge at y = 0), z up, the ground plane under the line at z = 0.
//! Dimensions are mm. Copper is a perfect, zero-thickness sheet.

use crate::antenna::{goal_fit, GoalFit, S11Goal};
use crate::fem3d::{self, Fill, Mode, Model, Port, Setup, Shape, Sheet, Solid, Wall};
use crate::optimize::{self, Eval, Method, Space};
use crate::{
    Board, Component, LayerKind, LayerRef, Length, Net, Pad, PadShape, Point, Polygon, Side, Via,
};

/// One step of the matching section, from the board's edge inwards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    /// Copper width, gap to the pour each side, length along the line.
    pub w: f64,
    pub g: f64,
    pub l: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EdgeLaunch {
    /// Laminate over the ground plane.
    pub h: f64,
    pub er: f64,
    pub tand: f64,
    /// Laminate under that plane (0: the plane is the board's bottom).
    pub below: f64,
    /// The line past the matching section: width, gap; the board's length.
    pub w: f64,
    pub g: f64,
    pub len: f64,
    /// The pin's radius and its length on the board.
    pub pin_r: f64,
    pub pin_on: f64,
    /// Its radius inside the connector (0: the same).
    pub core_r: f64,
    pub er_ptfe: f64,
    /// Flange: side of its square, thickness; coax behind it to the port.
    pub flange: f64,
    pub flange_t: f64,
    pub coax: f64,
    /// Legs: outer face to outer face, width, thickness, length on the board.
    pub leg_span: f64,
    pub leg_w: f64,
    pub leg_t: f64,
    pub leg_l: f64,
    /// Ground vias beside the gap: pitch (0: none), radius, copper left
    /// between the gap and the via's hole.
    pub via_pitch: f64,
    pub via_r: f64,
    pub via_clear: f64,
    /// The matching section, from the board's edge inwards.
    pub steps: Vec<Step>,
}

impl Default for EdgeLaunch {
    fn default() -> Self {
        let mut e = EdgeLaunch {
            h: 0.8,
            er: 3.66,
            tand: 0.004,
            below: 0.0,
            w: 0.0,
            g: 0.25,
            len: 16.0,
            pin_r: 0.635,
            pin_on: 4.0,
            core_r: 0.0,
            er_ptfe: 2.05,
            flange: 9.52,
            flange_t: 1.65,
            coax: 1.5,
            leg_span: 9.52,
            leg_w: 1.1,
            leg_t: 1.0,
            leg_l: 4.75,
            via_pitch: 1.0,
            via_r: 0.15,
            via_clear: 0.2,
            steps: Vec::new(),
        };
        e.w = e.line_width(50.0);
        e.set_steps(3);
        e
    }
}

/// K(k)/K(k'), by the arithmetic-geometric mean.
fn k_ratio(k: f64) -> f64 {
    let agm = |mut a: f64, mut b: f64| {
        for _ in 0..40 {
            (a, b) = ((a + b) / 2.0, (a * b).sqrt());
        }
        a
    };
    let kp = (1.0 - k * k).max(0.0).sqrt();
    // K(k) = pi / (2 agm(1, k')).
    agm(1.0, k) / agm(1.0, kp)
}

/// A grounded coplanar line's impedance (conformal mapping, thin copper).
pub fn cpwg_z0(w: f64, g: f64, h: f64, er: f64) -> f64 {
    use std::f64::consts::PI;
    let (a, b) = (w / 2.0, w / 2.0 + g);
    let k1 = k_ratio(a / b);
    let k3 = k_ratio((PI * a / (2.0 * h)).tanh() / (PI * b / (2.0 * h)).tanh());
    let q = k3 / k1;
    let eeff = (1.0 + er * q) / (1.0 + q);
    60.0 * PI / eeff.sqrt() / (k1 + k3)
}

impl EdgeLaunch {
    /// The board's and connector's dimensions, by name with a label.
    pub const KEYS: [(&'static str, &'static str); 22] = [
        ("h", "Laminate over the ground plane"),
        ("er", "Its Er"),
        ("tand", "Its loss tangent"),
        ("below", "Laminate under that plane"),
        ("w", "Line width"),
        ("g", "Line's gap to the pour"),
        ("len", "Length of line modelled"),
        ("via_pitch", "Ground vias: pitch (0: none)"),
        ("via_r", "Ground vias: hole radius"),
        ("via_clear", "Ground vias: from the gap"),
        ("pin_r", "Pin radius"),
        ("pin_on", "Pin length on the board"),
        ("core_r", "Pin radius inside (0: same)"),
        ("er_ptfe", "Er round the pin (PTFE)"),
        ("flange", "Flange, side of the square"),
        ("flange_t", "Flange thickness"),
        ("coax", "Coax behind the flange"),
        ("leg_span", "Legs, outside to outside"),
        ("leg_w", "Leg width"),
        ("leg_t", "Leg thickness"),
        ("leg_l", "Leg length on the board"),
        ("steps", "Steps in the matching section"),
    ];

    fn slot(&mut self, k: &str) -> Option<&mut f64> {
        Some(match k {
            "h" => &mut self.h,
            "er" => &mut self.er,
            "tand" => &mut self.tand,
            "below" => &mut self.below,
            "w" => &mut self.w,
            "g" => &mut self.g,
            "len" => &mut self.len,
            "via_pitch" => &mut self.via_pitch,
            "via_r" => &mut self.via_r,
            "via_clear" => &mut self.via_clear,
            "pin_r" => &mut self.pin_r,
            "pin_on" => &mut self.pin_on,
            "core_r" => &mut self.core_r,
            "er_ptfe" => &mut self.er_ptfe,
            "flange" => &mut self.flange,
            "flange_t" => &mut self.flange_t,
            "coax" => &mut self.coax,
            "leg_span" => &mut self.leg_span,
            "leg_w" => &mut self.leg_w,
            "leg_t" => &mut self.leg_t,
            "leg_l" => &mut self.leg_l,
            _ => {
                // w1, g1, l1, w2 ...: the steps, from the edge.
                let n: usize = k.get(1..)?.parse().ok()?;
                let s = self.steps.get_mut(n.checked_sub(1)?)?;
                match &k[..1] {
                    "w" => &mut s.w,
                    "g" => &mut s.g,
                    "l" => &mut s.l,
                    _ => return None,
                }
            }
        })
    }

    pub fn set(&mut self, k: &str, v: f64) -> bool {
        if k == "steps" {
            self.set_steps(v.round().clamp(0.0, 6.0) as usize);
            return true;
        }
        self.slot(k).map(|s| *s = v).is_some()
    }

    pub fn get(&self, k: &str) -> Option<f64> {
        if k == "steps" {
            return Some(self.steps.len() as f64);
        }
        self.clone().slot(k).copied()
    }

    /// The width that makes the line `z0` ohms with its gap.
    pub fn line_width(&self, z0: f64) -> f64 {
        let (mut lo, mut hi) = (0.02, 10.0);
        for _ in 0..60 {
            let mid = (lo + hi) / 2.0;
            if cpwg_z0(mid, self.g, self.h, self.er) > z0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (lo * 1000.0).round() / 1000.0
    }

    /// `n` steps, each as the line itself, so nothing is matched yet: they
    /// share the pin's length and as much again half past its end.
    pub fn set_steps(&mut self, n: usize) {
        let l = (self.pin_on * 1.5 / n.max(1) as f64 * 100.0).round() / 100.0;
        self.steps = vec![
            Step {
                w: self.w,
                g: self.g,
                l,
            };
            n
        ];
    }

    /// The same launch with no matching: the line runs to the edge.
    pub fn plain(&self) -> EdgeLaunch {
        let mut p = self.clone();
        for s in &mut p.steps {
            (s.w, s.g) = (p.w, p.g);
        }
        p
    }

    /// The pin's radius inside the connector.
    fn core(&self) -> f64 {
        if self.core_r > 0.0 {
            self.core_r
        } else {
            self.pin_r
        }
    }

    /// Outer radius of the 50 ohm coax round the pin.
    pub fn coax_r(&self) -> f64 {
        self.core() * (50.0 * self.er_ptfe.sqrt() / 59.96).exp()
    }

    /// The matching section's length.
    pub fn matched(&self) -> f64 {
        self.steps.iter().map(|s| s.l).sum()
    }

    /// Runs of (y0, y1, half the copper's width, half the opening's), from
    /// the edge to the board's end; steps no shorter than 1 um.
    fn runs(&self) -> Vec<[f64; 4]> {
        let mut out: Vec<[f64; 4]> = Vec::new();
        let mut y = 0.0;
        let line = Step {
            w: self.w,
            g: self.g,
            l: (self.len - self.matched()).max(0.0),
        };
        for s in self.steps.iter().chain([&line]) {
            if s.l < 1e-3 {
                continue;
            }
            let (a, b) = (s.w / 2.0, s.w / 2.0 + s.g);
            match out.last_mut() {
                Some(r) if (r[2] - a).abs() < 1e-6 && (r[3] - b).abs() < 1e-6 => r[1] = y + s.l,
                _ => out.push([y, y + s.l, a, b]),
            }
            y += s.l;
        }
        out
    }

    /// The opening in the pour: runs of (y0, y1, half its width). Where it
    /// widens it does so one gap early (at most half the next step), so a
    /// wide strip's corner keeps clear of the pour beside a narrow one.
    pub fn openings(&self) -> Vec<[f64; 3]> {
        let runs = self.runs();
        let mut out: Vec<[f64; 3]> = runs.iter().map(|r| [r[0], r[1], r[3]]).collect();
        for i in 1..runs.len() {
            let (a, b) = (&runs[i - 1], &runs[i]);
            let long = |r: &[f64; 4]| (r[1] - r[0]) / 2.0;
            let y = if b[3] > a[3] {
                b[0] - (b[3] - b[2]).min(long(a))
            } else {
                b[0] + (a[3] - a[2]).min(long(b))
            };
            (out[i - 1][1], out[i][0]) = (y, y);
        }
        out
    }

    /// The copper's outline (`open`: the opening's in the pour), closed
    /// polygon through both sides.
    pub fn outline(&self, open: bool) -> Vec<[f64; 2]> {
        let runs: Vec<[f64; 3]> = if open {
            self.openings()
        } else {
            self.runs().iter().map(|r| [r[0], r[1], r[2]]).collect()
        };
        let mut right = Vec::new();
        for r in runs {
            right.push([r[2], r[0]]);
            right.push([r[2], r[1]]);
        }
        let mut all = right.clone();
        all.extend(right.iter().rev().map(|p| [-p[0], p[1]]));
        // Points shared by two runs of one width.
        all.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9);
        all
    }

    /// Half the width of the board modelled.
    pub fn half(&self) -> f64 {
        let open = self.runs().iter().map(|r| r[3]).fold(0.0, f64::max);
        (self.flange / 2.0).max(open + self.via_clear + 2.0 * self.via_r + 0.5) + 1.0
    }

    /// The ground vias' centres: a fence along both sides of the opening.
    pub fn vias(&self) -> Vec<[f64; 2]> {
        let mut out = Vec::new();
        if self.via_pitch <= 0.0 || self.via_r <= 0.0 {
            return out;
        }
        let near = self.via_r + self.via_clear;
        let runs = self.openings();
        let mut y = self.via_pitch.min(2.0 * near) / 2.0 + self.via_r;
        while y < self.len - self.via_r - 0.05 {
            let open = runs
                .iter()
                .filter(|r| r[0] < y + near && r[1] > y - near)
                .map(|r| r[2])
                .fold(0.0, f64::max);
            for sx in [-1.0, 1.0] {
                out.push([sx * (open + near), y]);
            }
            y += self.via_pitch;
        }
        out
    }

    pub fn check(&self) -> Result<(), String> {
        let bad = |t: &str| Err(t.to_string());
        if self.w <= 0.0 || self.g <= 0.0 || self.h <= 0.0 || self.pin_r <= 0.0 {
            return bad("the line's width and gap, the laminate and the pin must be above 0");
        }
        if self
            .steps
            .iter()
            .any(|s| s.w <= 0.0 || s.g <= 0.0 || s.l < 0.0)
        {
            return bad("a step's width and gap must be above 0");
        }
        if self.len < self.matched() + 1.0 || self.len < self.leg_l + 1.0 {
            return bad(
                "the line must be at least 1 mm longer than the matching section and the legs",
            );
        }
        let leg_in = self.leg_span / 2.0 - self.leg_w;
        let under = (self.runs().iter())
            .filter(|r| r[0] < self.leg_l)
            .map(|r| r[3])
            .fold(0.0, f64::max);
        if under > leg_in - 0.05 {
            return Err(format!(
                "the opening is {:.2} mm wide where the legs stand {:.2} mm apart",
                2.0 * under,
                2.0 * leg_in
            ));
        }
        // The bore stands the pin's radius over the strip.
        let up = self.coax_r().powi(2) - self.pin_r.powi(2);
        let bore = up.max(0.0).sqrt().min(self.coax_r() / 0.5393 / 2.0);
        let edge = self.runs().first().map_or(0.0, |r| r[2]);
        if edge > bore - 0.05 {
            return Err(format!(
                "the strip is {:.2} mm wide at the board's edge, where the flange's bore leaves {:.2} mm: it would touch the flange",
                2.0 * edge,
                2.0 * bore
            ));
        }
        if self.pin_on >= self.len {
            return bad("the pin is longer than the board");
        }
        Ok(())
    }

    /// The model. `whole`: the connector with its outside (flange, barrel,
    /// legs under the board), for the 3D view and fields; else metal fills
    /// everything behind the flange's face, which nothing but the coax
    /// leaves, and only the half at x > 0 is there: the same launch on a
    /// smaller mesh, for the optimiser. Its ports are 100 ohm for 50.
    pub fn model(&self, whole: bool) -> Result<Model, String> {
        self.check()?;
        let s = self;
        let m = |v: f64| v * 1e-3;
        let half = s.half();
        let y0 = -(s.flange_t + s.coax);
        let zc = s.h + s.pin_r;
        let cr = s.coax_r();
        let bottom = -s.below;
        let air = 3.0;
        let zlo = if whole {
            (zc - s.flange / 2.0).min(bottom - s.leg_t) - 1.5
        } else {
            (zc - cr - 0.5).min(bottom - s.leg_t) - 1.0
        };
        let ztop = if whole {
            zc + s.flange / 2.0 + 1.5
        } else {
            (zc + cr).max(s.h + s.leg_t) + air
        };
        let bx = |lo: [f64; 3], hi: [f64; 3], fill: Fill| Solid {
            shape: Shape::Box {
                lo: lo.map(m),
                hi: hi.map(m),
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
        let mut solids = vec![bx(
            [-half, 0.0, 0.0],
            [half, s.len, s.h],
            diel(s.er, s.tand),
        )];
        if s.below > 0.0 {
            solids.push(bx(
                [-half, 0.0, bottom],
                [half, s.len, 0.0],
                diel(s.er, s.tand),
            ));
        }
        let f = s.flange / 2.0;
        if whole {
            solids.push(bx([-f, -s.flange_t, zc - f], [f, 0.0, zc + f], pec(0)));
            solids.push(ycyl((f * 0.67).max(cr + 0.4), y0, -s.flange_t, pec(0)));
        } else {
            solids.push(bx([-half, y0, zlo], [half, 0.0, ztop], pec(0)));
        }
        // For the search, square metal of the same capacitance in place of
        // round (a bar 1.695 r across for a rod, a square bore R / 0.5393
        // for a round one): it lies on the mesh's own lines, where a round
        // coax on a mesh this small reads 55-60 ohm.
        let round = |r: f64, side: f64, a: f64, b: f64, fill: Fill| {
            if whole {
                ycyl(r, a, b, fill)
            } else {
                let q = side / 2.0;
                bx([-q, a, zc - q], [q, b, zc + q], fill)
            }
        };
        let core = s.core();
        let (rod, inner, bore) = (1.695 * s.pin_r, 1.695 * core, cr / 0.5393);
        solids.push(round(cr, bore, y0, 0.0, diel(s.er_ptfe, 0.0002)));
        {
            // PTFE where the pin goes: a dielectric's faces are always mesh
            // lines, a conductor's may be merged away (Z0 139 ohm once).
            solids.push(round(core, inner, y0, 0.0, diel(s.er_ptfe, 0.0002)));
        }
        // The pin, and solder under it onto the line (a pin only touching
        // the sheet along a line may not join it in the mesh).
        if core == s.pin_r {
            solids.push(round(core, inner, y0, s.pin_on, pec(1)));
        } else {
            solids.push(round(core, inner, y0, 0.0, pec(1)));
            solids.push(round(s.pin_r, rod, 0.0, s.pin_on, pec(1)));
        }
        let sw = if whole { 0.7 * s.pin_r } else { rod / 2.0 };
        solids.push(bx([-sw, 0.0, s.h], [sw, s.pin_on, zc], pec(1)));
        for sx in [-1.0, 1.0] {
            let (a, b) = (sx * (s.leg_span / 2.0 - s.leg_w), sx * s.leg_span / 2.0);
            solids.push(bx(
                [a.min(b), 0.0, s.h],
                [a.max(b), s.leg_l, s.h + s.leg_t],
                pec(0),
            ));
            if whole {
                solids.push(bx(
                    [a.min(b), 0.0, bottom - s.leg_t],
                    [a.max(b), s.leg_l, bottom],
                    pec(0),
                ));
            }
        }
        if whole {
            for v in s.vias() {
                solids.push(Solid {
                    shape: Shape::Cyl {
                        axis: 2,
                        c: [m(v[0]), m(v[1])],
                        r: m(s.via_r),
                        lo: m(bottom),
                        hi: m(s.h),
                    },
                    fill: pec(0),
                });
            }
        } else if s.via_pitch > 0.0 {
            // The via fence as a wall along its middle: the vias stand far
            // closer than a tenth of a wave.
            let t = s.via_r * 0.5;
            for r in s.openings() {
                let x = r[2] + s.via_clear + s.via_r;
                for sx in [-1.0, 1.0] {
                    let (a, b) = (sx * (x - t), sx * half);
                    solids.push(bx([a.min(b), r[0], bottom], [a.max(b), r[1], s.h], pec(0)));
                }
            }
        }
        {
            // Laminate where each step's copper and gap end: a dielectric's
            // faces are always mesh lines, so every design is solved with
            // its own widths, not with the nearest the mesh offers.
            let strips = s.runs().into_iter().map(|r| [r[0], r[1], r[2]]);
            for [y0, y1, x] in strips.chain(s.openings()) {
                solids.insert(1, bx([-x, y0, 0.0], [x, y1, s.h], diel(s.er, s.tand)));
            }
        }
        let sheet = |at: f64, poly: Vec<[f64; 2]>, net| Sheet {
            axis: 2,
            at: m(at),
            poly: poly.iter().map(|p| [m(p[0]), m(p[1])]).collect(),
            holes: Vec::new(),
            disc: None,
            net,
        };
        let full = |at| {
            let p = vec![[-half, 0.0], [half, 0.0], [half, s.len], [-half, s.len]];
            sheet(at, p, 0)
        };
        let mut sheets = vec![full(0.0)];
        // The strip as one rectangle a step (they join where they butt):
        // the start mesh is refined along each to its own width.
        for r in s.runs() {
            let p = vec![[-r[2], r[0]], [r[2], r[0]], [r[2], r[1]], [-r[2], r[1]]];
            sheets.push(sheet(s.h, p, 1));
        }
        if s.below > 0.0 {
            sheets.push(full(bottom));
        }
        for sx in [-1.0, 1.0] {
            let mut p: Vec<[f64; 2]> = Vec::new();
            for r in s.openings() {
                p.push([sx * r[2], r[0]]);
                p.push([sx * r[2], r[1]]);
            }
            p.push([sx * half, s.len]);
            p.push([sx * half, 0.0]);
            if sx < 0.0 {
                p.reverse();
            }
            sheets.push(sheet(s.h, p, 0));
        }
        let wide = (s.w / 2.0 + s.g + (3.0 * s.h).max(1.0)).min(half);
        let port = |name: &str, high: bool, lo: [f64; 2], hi: [f64; 2]| Port {
            name: name.into(),
            axis: 1,
            high,
            lo: lo.map(m),
            hi: hi.map(m),
            mode: Mode::Tem { signal: 1 },
            deembed: 0.0,
            passive: false,
        };
        let c = cr * 1.05;
        let mut walls = [Wall::Radiation; 6];
        (walls[2], walls[3]) = (Wall::Pec, Wall::Pec);
        let left = if whole {
            -half
        } else {
            walls[0] = Wall::Magnetic;
            0.0
        };
        Ok(Model {
            spec_ghz: None,
            lo: [m(left), m(y0), m(zlo)],
            hi: [m(half), m(s.len), m(ztop)],
            walls,
            er: 1.0,
            solids,
            sheets,
            ports: vec![
                if whole {
                    port("SMA", false, [-c, zc - c], [c, zc + c])
                } else {
                    port("SMA", false, [left, zlo], [half, ztop])
                },
                port(
                    "Line",
                    true,
                    [if whole { -wide } else { 0.0 }, 0.0],
                    [wide, (s.h + 4.0 * s.h.max(s.g)).min(ztop)],
                ),
            ],
            copper: None,
            lumped: Vec::new(),
        })
    }

    /// The launch as a board to copy from: the strip and the pours as fixed
    /// copper (a pour's clearance rule would move the gaps), the planes, the
    /// via fence, and the connector's pads as J1. The connector's
    /// flange is against the lower edge, the line running up the board.
    pub fn board(&self) -> Board {
        const MIL: f64 = 1.0 / 0.0254;
        let two = self.below <= 0.0;
        let thick = self.h + self.below.max(0.0);
        let half = self.half();
        let mut b = crate::newdoc::board(&crate::newdoc::NewBoard {
            size: [2.0 * half * MIL, self.len * MIL],
            copper: if two { 2 } else { 4 },
            thickness: thick * MIL,
            ..Default::default()
        });
        // The dielectrics as they were solved.
        let n = b
            .stackup
            .layers
            .iter()
            .filter(|l| l.kind == LayerKind::Dielectric)
            .count();
        let mut i = 0;
        for l in &mut b.stackup.layers {
            if l.kind == LayerKind::Dielectric {
                let t = match (two, i) {
                    (true, _) | (_, 0) => self.h,
                    _ => self.below / (n - 1) as f64,
                };
                l.thickness = Length::from_mil(t * MIL);
                l.dielectric_constant = Some(self.er);
                l.loss_tangent = Some(self.tand);
                l.material = None;
                i += 1;
            }
        }
        for name in ["GND", "RF"] {
            b.nets.push(Net {
                name: name.into(),
                ..Default::default()
            });
        }
        let at = |p: [f64; 2]| Point::mil((p[0] + half) * MIL, p[1] * MIL);
        let last = if two { 1 } else { 3 };
        let area = |layer: u8, net: u32, pts: Vec<[f64; 2]>| Polygon {
            layer: LayerRef::Copper(layer),
            net: Some(net),
            outline: pts.into_iter().map(at).collect(),
            holes: Vec::new(),
            pour: None,
            component: None,
            teardrop: false,
        };
        let g = &mut b.geometry;
        g.polygons.push(area(0, 1, self.outline(false)));
        for sx in [-1.0, 1.0] {
            let mut p: Vec<[f64; 2]> = Vec::new();
            for r in self.openings() {
                p.push([sx * r[2], r[0]]);
                p.push([sx * r[2], r[1]]);
            }
            p.push([sx * half, self.len]);
            p.push([sx * half, 0.0]);
            g.polygons.push(area(0, 0, p));
        }
        for l in 1..=last {
            let p = vec![
                [-half, 0.0],
                [half, 0.0],
                [half, self.len],
                [-half, self.len],
            ];
            g.polygons.push(area(l, 0, p));
        }
        for v in self.vias() {
            g.vias.push(Via {
                net: Some(0),
                from_layer: 0,
                to_layer: last,
                at: at(v),
                diameter: Length::from_mil(4.0 * self.via_r * MIL),
                hole: Length::from_mil(2.0 * self.via_r * MIL),
                rings: Vec::new(),
                fab: Default::default(),
            });
        }
        b.components.push(Component {
            designator: "J1".into(),
            footprint: "SMA_EDGE".into(),
            library_ref: None,
            x: at([0.0, 0.0]).x,
            y: at([0.0, 0.0]).y,
            rotation_deg: 0.0,
            side: Side::Top,
            sheet: None,
            params: Default::default(),
            locked: false,
        });
        let sma = crate::connmodel::EdgeSma {
            flange: self.flange,
            flange_t: self.flange_t,
            pin_r: self.pin_r,
            pin_on: self.pin_on,
            core_r: if self.core_r > 0.0 {
                self.core_r
            } else {
                self.pin_r
            },
            leg_span: self.leg_span - self.leg_w,
            leg_w: self.leg_w,
            leg_t: self.leg_t,
            leg_l: self.leg_l,
            grip: b.stackup.total_thickness().mm(),
            ..Default::default()
        };
        crate::connmodel::mount(&mut b, 0, at([0.0, 0.0]), "SMA_EDGE", sma.step("SMA_EDGE"));
        let mut pad = |layer: u8, net: u32, name: &str, x: f64, w: f64, l: f64| {
            b.geometry.pads.push(Pad {
                layer: LayerRef::Copper(layer),
                net: Some(net),
                component: Some(0),
                name: name.into(),
                at: at([x, l / 2.0]),
                size_x: Length::from_mil(w * MIL),
                size_y: Length::from_mil(l * MIL),
                hole: Length(0),
                shape: PadShape::Rect,
                rotation_deg: 0.0,
                outline: Vec::new(),
                stack: Vec::new(),
                fab: Default::default(),
            })
        };
        // The pin's land no wider than the narrowest strip it lies on.
        let w = (self.runs().iter())
            .filter(|r| r[0] < self.pin_on)
            .map(|r| 2.0 * r[2])
            .fold(f64::MAX, f64::min);
        pad(0, 1, "1", 0.0, w, self.pin_on);
        let x = (self.leg_span - self.leg_w) / 2.0;
        for (i, (l, sx)) in [(0, -1.0), (0, 1.0), (last, -1.0), (last, 1.0)]
            .into_iter()
            .enumerate()
        {
            pad(l, 0, &format!("G{}", i + 1), sx * x, self.leg_w, self.leg_l);
        }
        crate::connectivity::analyse(&mut b);
        b
    }

    /// The steps' dimensions an optimiser may move, with limits that fit
    /// between the legs.
    pub fn offers(&self) -> Vec<Vary> {
        let room = self.leg_span / 2.0 - self.leg_w - 0.1;
        let mut out = Vec::new();
        for i in 1..=self.steps.len() {
            let r = |v: f64| (v * 100.0).round() / 100.0;
            let w_hi = r((2.0 * self.pin_r * 2.2).max(1.5 * self.w).min(room));
            let step = 0.05;
            for (k, lo, hi) in [
                ("w", r((0.5 * self.w).max(0.15)), w_hi),
                ("g", 0.15, r((room - w_hi / 2.0).clamp(0.2, 2.0))),
                ("l", 0.4, r(self.pin_on * 0.9)),
            ] {
                out.push(Vary {
                    key: format!("{k}{i}"),
                    on: true,
                    lo,
                    hi,
                    step,
                });
            }
        }
        out
    }

    /// Solves it: (GHz, S11 dB, S21 dB).
    pub fn solve(
        &self,
        whole: bool,
        setup: &Setup,
        progress: impl FnMut(&str) -> bool,
    ) -> Result<Vec<[f64; 3]>, String> {
        let mut setup = setup.clone();
        if !whole {
            setup.z_ref = setup.z_ref.map(|z| 2.0 * z);
        }
        let sol = fem3d::solve(&self.model(whole)?, &setup, progress)?;
        let db = |z: &faer::c64| 20.0 * z.re.hypot(z.im).max(1e-9).log10();
        let n = sol.n();
        Ok((sol.f.iter().zip(&sol.s))
            .map(|(f, s)| [*f, db(&s[0]), db(&s[n])])
            .collect())
    }
}

/// A dimension the search may move.
#[derive(Clone, Debug)]
pub struct Vary {
    pub key: String,
    pub on: bool,
    pub lo: f64,
    pub hi: f64,
    pub step: f64,
}

/// A way onto the board that the search can move and solve.
pub trait Launch: Clone {
    fn read(&self, k: &str) -> Option<f64>;
    fn put(&mut self, k: &str, v: f64) -> bool;
    fn sound(&self) -> Result<(), String>;
    /// (GHz, S11 dB, S21 dB).
    fn curve(&self, setup: &Setup, go: &dyn Fn(&str) -> bool) -> Result<Vec<[f64; 3]>, String>;
    /// Whether a correction for one mesh is in it: another mesh would then
    /// check nothing.
    fn corrected(&self) -> bool {
        false
    }
}

impl Launch for EdgeLaunch {
    fn read(&self, k: &str) -> Option<f64> {
        self.get(k)
    }
    fn put(&mut self, k: &str, v: f64) -> bool {
        self.set(k, v)
    }
    fn sound(&self) -> Result<(), String> {
        self.check()
    }
    fn curve(&self, setup: &Setup, go: &dyn Fn(&str) -> bool) -> Result<Vec<[f64; 3]>, String> {
        self.solve(false, setup, |m| go(m))
    }
}

#[derive(Clone, Debug)]
pub struct Trial<L = EdgeLaunch> {
    pub launch: L,
    pub fit: Option<GoalFit>,
    /// GHz, S11 and S21 in dB.
    pub curve: Vec<[f64; 3]>,
    pub error: Option<String>,
    pub secs: f64,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub goals: Vec<S11Goal>,
    pub vary: Vec<Vary>,
    pub method: Method,
    pub budget: usize,
    pub unknowns: usize,
    pub order: usize,
    pub seed: u64,
    /// Refine up to `unknowns`, not until S settles: the last checks.
    pub fine: bool,
}

impl Plan {
    pub fn new(e: &EdgeLaunch, lo: f64, hi: f64) -> Plan {
        Plan {
            goals: vec![S11Goal {
                lo,
                hi,
                db: -20.0,
                weight: 1.0,
            }],
            vary: e.offers(),
            method: Method::Bayes,
            budget: 40,
            fine: false,
            unknowns: 100_000,
            order: 2,
            seed: 11,
        }
    }

    pub fn setup(&self) -> Setup {
        let lo = self.goals.iter().map(|g| g.lo).fold(f64::MAX, f64::min);
        let hi = self.goals.iter().map(|g| g.hi).fold(f64::MIN, f64::max);
        let mut sweep: Vec<f64> = (0..33).map(|i| lo + (hi - lo) * i as f64 / 32.0).collect();
        sweep.extend(self.goals.iter().flat_map(|g| [g.lo, g.hi]));
        sweep.sort_by(f64::total_cmp);
        sweep.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        Setup {
            f_adapt: hi,
            sweep,
            z_ref: Some(50.0),
            max_unknowns: self.unknowns,
            order: self.order,
            // Half of the points the default takes; the goals are read to
            // a tenth of a dB no matter.
            interp_tol: 0.01,
            interp_max: 9,
            fill: self.fine,
            delta_s: if self.fine { 0.002 } else { 0.02 },
            ..Setup::default()
        }
    }
}

pub fn trial<L: Launch>(e: &L, plan: &Plan, go: &dyn Fn(&str) -> bool) -> Trial<L> {
    let t0 = std::time::Instant::now();
    let (curve, error) = match e.curve(&plan.setup(), go) {
        Ok(c) => (c, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let s11: Vec<(f64, f64)> = curve.iter().map(|c| (c[0], c[1])).collect();
    Trial {
        launch: e.clone(),
        fit: goal_fit(&s11, &plan.goals),
        curve,
        error,
        secs: t0.elapsed().as_secs_f64(),
    }
}

/// The launch as given and the best found, both on the finer mesh.
#[derive(Clone, Debug)]
pub struct Best<L = EdgeLaunch> {
    pub given: Trial<L>,
    pub best: Trial<L>,
}

/// The launch as given is solved first, then up to the budget of others.
/// Gives the best (None: nothing beat the first).
pub fn run<L: Launch>(
    e: &L,
    plan: &Plan,
    go: &dyn Fn(&str) -> bool,
    on: &mut dyn FnMut(&Trial<L>),
) -> Result<Option<Best<L>>, String> {
    let vary: Vec<&Vary> = plan.vary.iter().filter(|v| v.on && v.hi > v.lo).collect();
    if vary.is_empty() {
        return Err("nothing to vary: tick a dimension with room between its limits".into());
    }
    if plan.goals.iter().any(|g| g.hi <= g.lo || g.lo <= 0.0) {
        return Err("a goal's band must run upwards from above 0 GHz".into());
    }
    let first = trial(e, plan, go);
    if let Some(x) = first.error {
        return Err(x);
    }
    on(&first);
    let base = first.fit.as_ref().map_or(f64::MIN, |f| f.value());
    let patience = (6.0 * first.secs).max(60.0);
    let space = Space {
        names: vary.iter().map(|v| v.key.clone()).collect(),
        lo: vary.iter().map(|v| v.lo).collect(),
        hi: vary.iter().map(|v| v.hi).collect(),
        step: vary.iter().map(|v| v.step).collect(),
    };
    let start: Vec<f64> = (vary.iter())
        .map(|v| e.read(&v.key).unwrap_or(v.lo).clamp(v.lo, v.hi))
        .collect();
    let mut worst = base.min(-1.0);
    let mut found: Vec<Trial<L>> = Vec::new();
    let mut objective = |p: &[f64]| -> Option<f64> {
        if !go("") {
            return None;
        }
        let mut d = e.clone();
        for (k, v) in space.names.iter().zip(p) {
            d.put(k, *v);
        }
        if d.sound().is_err() {
            return Some(1.2 * worst);
        }
        // One the solver cannot get through must not hold up the rest.
        let t0 = std::time::Instant::now();
        let mut t = trial(&d, plan, &|m: &str| {
            t0.elapsed().as_secs_f64() < patience && go(m)
        });
        if t.error.is_some() {
            if !go("") {
                return None;
            }
            if t.secs >= patience {
                t.error = Some(format!("given up after {:.0} s", t.secs));
            }
        }
        on(&t);
        let Some(v) = t.fit.as_ref().map(|f| f.value()) else {
            return Some(1.2 * worst);
        };
        worst = worst.min(v);
        found.push(t);
        Some(v)
    };
    let known: [Eval; 0] = [];
    optimize::run(
        plan.method,
        &space,
        Some(&start),
        &known,
        plan.budget,
        plan.seed,
        &mut objective,
    );
    // The best few again, and the launch as given, on a finer mesh:
    // on the search's own a design can look a dB or two better than it is.
    let value = |t: &Trial<L>| t.fit.as_ref().map_or(f64::MIN, |f| f.value());
    found.sort_by(|a, b| value(b).total_cmp(&value(a)));
    found.retain(|t| value(t) > base);
    found.truncate(3);
    if found.is_empty() {
        return Ok(None);
    }
    if e.corrected() {
        let best = found.remove(0);
        return Ok(Some(Best { given: first, best }));
    }
    let mut fine = Plan {
        unknowns: plan.unknowns * 2,
        fine: true,
        ..plan.clone()
    };
    let mut best: Option<Trial<L>> = None;
    let mut given = first.clone();
    for (i, t) in std::iter::once(&first).chain(&found).enumerate() {
        go(&format!(
            "checking {} on a finer mesh",
            ["the given", "the best", "the second", "the third"][i]
        ));
        let mut c = trial(&t.launch, &fine, go);
        // The start mesh can fill twice the unknowns by itself: the same
        // mesh again checks nothing.
        while c.fit.is_some() && c.curve == t.curve && fine.unknowns < 8 * plan.unknowns {
            fine.unknowns *= 2;
            go(&format!(
                "that was the same mesh: again with up to {} unknowns",
                fine.unknowns
            ));
            c = trial(&t.launch, &fine, go);
        }
        if c.fit.is_none() {
            break;
        }
        if i == 0 {
            given = c;
            continue;
        }
        // It holds up: no need to try the next.
        let holds = value(&c) >= found.get(i).map_or(f64::MIN, value);
        if best.as_ref().is_none_or(|b| value(&c) > value(b)) {
            best = Some(c);
        }
        if holds {
            break;
        }
    }
    let best = match best {
        Some(b) if value(&b) > value(&given) => b,
        Some(_) => return Ok(None),
        // Stopped before the checks.
        None => found.swap_remove(0),
    };
    Ok(Some(Best { given, best }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_50_ohm_line_and_its_launch() {
        // Wen's CPWG on 0.8 mm: a wide gap comes to a microstrip's width.
        let e = EdgeLaunch::default();
        assert!((cpwg_z0(e.w, e.g, e.h, e.er) - 50.0).abs() < 0.1);
        let far = EdgeLaunch {
            g: 5.0,
            ..e.clone()
        };
        let ms = crate::antenna::microstrip_width(50.0, e.er, e.h);
        assert!((far.line_width(50.0) / ms - 1.0).abs() < 0.12);
        // Not matched yet: one run, a plain strip.
        assert_eq!(e.outline(false).len(), 4);
        assert!((e.coax_r() / e.pin_r - 3.3).abs() < 0.1);
        let mut d = e.clone();
        assert!(d.set("w2", 2.0) && d.set("g2", 0.6) && !d.set("w9", 1.0));
        assert_eq!(d.outline(false).len(), 12);
        // Every via clear of the opening.
        for v in d.vias() {
            for r in d.openings() {
                let dy = (r[0] - v[1]).max(v[1] - r[1]).max(0.0);
                let dx = (v[0].abs() - r[2]).max(0.0);
                assert!(dx.hypot(dy) > d.via_r + d.via_clear - 1e-6);
            }
        }
        // A wide step beside a narrow one: the pour clear of its corner.
        let mut n = e.clone();
        for (k, v) in [("w1", 0.8), ("g1", 0.3), ("w2", 2.6), ("g2", 0.5)] {
            n.set(k, v);
        }
        for r in n.runs() {
            for q in n.openings() {
                let dy = (r[0] - q[1]).max(q[0] - r[1]).max(0.0);
                let dx = (q[2] - r[2]).max(0.0);
                assert!(dx.hypot(dy) > 0.2, "strip {r:?} pour {q:?}");
            }
        }
        assert_eq!(d.model(true).unwrap().ports.len(), 2);
        assert_eq!(d.plain(), e);
        let b = d.board();
        assert_eq!((b.geometry.pads.len(), b.geometry.polygons.len()), (5, 4));
        assert_eq!(b.geometry.vias.len(), d.vias().len());
        assert!(b.nets.iter().all(|n| !n.is_open()), "one net in pieces");
        assert!(d.board().geometry.vias.len() > 20);
        // A strip that would short to the flange, and a pin of two radii.
        let mut t = e.clone();
        for (k, v) in [("h", 1.524), ("w", 3.3), ("g", 2.0), ("pin_r", 0.38)] {
            assert!(t.set(k, v));
        }
        t.set("core_r", 0.635);
        t.set("leg_w", 1.02);
        t.set_steps(1);
        assert!((t.coax_r() - e.coax_r()).abs() < 1e-9 && t.check().is_ok());
        t.set("w1", 4.0);
        t.set("g1", 1.6);
        assert!(t.check().unwrap_err().contains("flange"));
        d.set("g1", 4.0);
        assert!(d.check().unwrap_err().contains("legs"));
    }

    #[test]
    fn a_half_launch_keeps_its_power() {
        // The line port smaller than its wall, its gap's edges off the mesh
        // lines, and a symmetry plane through both ports: each once lost
        // the power or shorted the line. Lossless but for what the open
        // sides take, which at 1 GHz is next to nothing.
        let mut e = EdgeLaunch {
            tand: 0.0,
            ..EdgeLaunch::default()
        };
        e.set("w2", 1.8);
        e.set("g2", 0.6);
        let setup = Setup {
            f_adapt: 4.0,
            sweep: vec![1.0],
            z_ref: Some(50.0),
            max_unknowns: 45_000,
            max_passes: 1,
            order: 2,
            ..Setup::default()
        };
        let c = e.solve(false, &setup, |_| true).unwrap()[0];
        let sum = 10f64.powf(c[1] / 10.0) + 10f64.powf(c[2] / 10.0);
        assert!((sum - 1.0).abs() < 0.02, "|S11|² + |S21|² = {sum:.3}");
        assert!(c[1] < -20.0, "S11 {:.1} dB at 1 GHz", c[1]);
    }
}
