//! An SMA standing on a four-layer board, its pin going into the board from
//! above, and the way from its pad to the 50 ohm line, for the 3D FEM and
//! the search of `edgelaunch::run`. Two of them, from their makers'
//! drawings:
//!
//! - Samtec SMA-J-P-x-RA-SM1: soldered on top, its pin ending on a round pad
//!   there; the line leaves on the top layer between two of its feet.
//! - Amphenol 132225 (901-10434): four posts and the pin through the board;
//!   the line leaves on the bottom, so that the hole leaves no stub.
//!
//! The board is matched to it by the openings round the pad in every layer
//! and a stretch of line of its own width. The connector is there up to
//! its coax (50 ohm PTFE); the bend inside it is in neither drawing.
//!
//! Port 1 is that coax, port 2 the line. Axes: the pin at x = y = 0, the
//! line towards y > 0, the bottom copper at z = 0. Dimensions are mm; copper
//! is a perfect, zero-thickness sheet.

use crate::edgelaunch::{cpwg_z0, Launch, Vary};
use crate::fem3d::{self, Fill, Mode, Model, Port, Setup, Shape, Sheet, Solid, Wall};

/// The connector, as its drawing has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sma {
    pub name: &'static str,
    /// Through the board, or soldered on top.
    pub through: bool,
    /// Half the body's square, its feet's side, their height.
    pub half: f64,
    pub foot: f64,
    pub foot_h: f64,
    /// Radii of the pin and of the posts, and how far they reach below the
    /// feet (0: a surface part).
    pub pin_r: f64,
    pub post_r: f64,
    pub down: f64,
    /// The posts (or ground pads) from the pin, each way.
    pub post: f64,
    /// Radius of the pin's pad; half a ground pad's side (radius of a round
    /// one).
    pub pad: f64,
    pub gnd: f64,
    /// Radii of the holes for pin and posts.
    pub hole: f64,
    pub post_hole: f64,
}

pub const SAMTEC: Sma = Sma {
    name: "Samtec SMA-J-P-x-RA-SM1",
    through: false,
    half: 3.5,
    foot: 1.6,
    foot_h: 0.4,
    pin_r: 0.635,
    post_r: 0.0,
    down: 0.0,
    post: 2.7,
    pad: 0.85,
    gnd: 1.15,
    hole: 0.0,
    post_hole: 0.0,
};

pub const AMPHENOL: Sma = Sma {
    name: "Amphenol 132225",
    through: true,
    half: 3.175,
    foot: 1.6,
    foot_h: 0.5,
    pin_r: 0.635,
    post_r: 0.5,
    down: 3.94,
    post: 2.54,
    pad: 1.05,
    gnd: 0.95,
    hole: 0.75,
    post_hole: 0.6,
};

const PTFE: f64 = 2.05;

#[derive(Clone, Debug, PartialEq)]
pub struct StandSma {
    pub sma: Sma,
    /// The three laminates from the line's side to the other: thickness,
    /// Er, loss tangent.
    pub h: [f64; 3],
    pub er: [f64; 3],
    pub tand: [f64; 3],
    /// The line and its gap to the pour beside it.
    pub w: f64,
    pub g: f64,
    pub len: f64,
    /// The pin's pad.
    pub pad: f64,
    /// Radius of the openings round the pin: in the line's own layer, in
    /// the plane next to it, in the plane after that (0: whole, for a
    /// surface part), and on the far side (a through part's top).
    pub mouth: f64,
    pub cut: f64,
    pub deep: f64,
    pub far: f64,
    /// The line's first stretch, from the pin's middle.
    pub w1: f64,
    pub l1: f64,
    /// Ground vias: radius, pitch along the line.
    pub via_r: f64,
    pub pitch: f64,
    /// What a measured (or HFSS) S11 has over Trace's own of the same
    /// launch: GHz, real, imaginary. Added to every S11 solved, since a
    /// launch a few hundredths of a mm away is off by much the same.
    pub more: Vec<[f64; 3]>,
}

impl StandSma {
    /// On a common 1.6 mm FR-4 four-layer board (0.21 mm of 7628 under the
    /// outer layers, a 1.065 mm core).
    pub fn new(sma: Sma) -> StandSma {
        let mut s = StandSma {
            sma,
            h: [0.2104, 1.065, 0.2104],
            er: [4.4, 4.6, 4.4],
            tand: [0.02; 3],
            w: 0.0,
            g: 0.3,
            len: 12.0,
            pad: sma.pad,
            mouth: if sma.through { 1.6 } else { 1.3 },
            cut: if sma.through { 1.3 } else { 0.0 },
            deep: if sma.through { 1.3 } else { 0.0 },
            far: if sma.through { 1.6 } else { 0.0 },
            w1: 0.0,
            l1: 3.0,
            via_r: 0.15,
            pitch: 1.0,
            more: Vec::new(),
        };
        // The body over it and the vias beside it take some 2 ohm.
        s.w = s.line_width(52.0);
        s.w1 = s.w;
        s
    }

    pub const KEYS: [&'static str; 22] = [
        "h1", "h2", "h3", "er1", "er2", "er3", "tand1", "tand2", "tand3", "w", "g", "len", "pad",
        "mouth", "cut", "deep", "far", "w1", "l1", "via_r", "pitch", "down",
    ];

    pub fn label(k: &str) -> &'static str {
        match k {
            "pad" => "Pin's pad, radius",
            "mouth" => "Opening in the line's layer, radius",
            "cut" => "Opening in the plane next to the line, radius",
            "deep" => "Opening in the plane after that, radius",
            "far" => "Opening on the connector's side, radius",
            "w1" => "First stretch of line, width",
            "l1" => "First stretch, length from the pin",
            "w" => "Line width",
            "down" => "Pins, length from the board's top (cut them shorter)",
            "g" => "Line's gap to the pour",
            _ => "",
        }
    }

    fn slot(&mut self, k: &str) -> Option<&mut f64> {
        Some(match k {
            "h1" => &mut self.h[0],
            "h2" => &mut self.h[1],
            "h3" => &mut self.h[2],
            "er1" => &mut self.er[0],
            "er2" => &mut self.er[1],
            "er3" => &mut self.er[2],
            "tand1" => &mut self.tand[0],
            "tand2" => &mut self.tand[1],
            "tand3" => &mut self.tand[2],
            "w" => &mut self.w,
            "g" => &mut self.g,
            "len" => &mut self.len,
            "pad" => &mut self.pad,
            "mouth" => &mut self.mouth,
            "cut" => &mut self.cut,
            "deep" => &mut self.deep,
            "far" => &mut self.far,
            "w1" => &mut self.w1,
            "l1" => &mut self.l1,
            "via_r" => &mut self.via_r,
            "pitch" => &mut self.pitch,
            "down" => &mut self.sma.down,
            _ => return None,
        })
    }

    pub fn set(&mut self, k: &str, v: f64) -> bool {
        self.slot(k).map(|s| *s = v).is_some()
    }

    pub fn get(&self, k: &str) -> Option<f64> {
        self.clone().slot(k).copied()
    }

    /// The width that makes the line `z0` ohms with its gap.
    pub fn line_width(&self, z0: f64) -> f64 {
        let (mut lo, mut hi) = (0.02, 10.0);
        for _ in 0..60 {
            let mid = (lo + hi) / 2.0;
            if cpwg_z0(mid, self.g, self.h[0], self.er[0]) > z0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (lo * 1000.0).round() / 1000.0
    }

    /// Outer radius of the connector's 50 ohm coax.
    pub fn bore(&self) -> f64 {
        self.sma.pin_r * (50.0 * PTFE.sqrt() / 59.96).exp()
    }

    /// Half the opening for the line at `y`.
    fn lane(&self, y: f64) -> f64 {
        self.g + if y < self.l1 { self.w1 } else { self.w } / 2.0
    }

    /// The ground vias' centres: round the openings, along the line, and at
    /// a surface part's ground pads.
    pub fn vias(&self) -> Vec<[f64; 2]> {
        let (s, r) = (&self.sma, self.via_r);
        let mut out: Vec<[f64; 2]> = Vec::new();
        let near = r + 0.2;
        let ring = [self.mouth, self.cut, self.deep, self.far]
            .into_iter()
            .fold(0.0, f64::max)
            + near;
        let lane = self.g + self.w.max(self.w1) / 2.0 + near;
        // Off a surface part's pads (solder would run down the holes) and a
        // through part's posts.
        let free = |v: [f64; 2]| {
            let d = [(v[0].abs() - s.post).abs(), (v[1].abs() - s.post).abs()];
            if s.through {
                d[0].hypot(d[1]) > s.gnd + r + 0.1
            } else {
                d[0].max(d[1]) > s.gnd + r + 0.1
            }
        };
        for i in 0..16 {
            let t = std::f64::consts::PI * f64::from(i) / 8.0;
            let v = [ring * t.sin(), ring * t.cos()];
            if free(v) && (v[1] < 0.0 || v[0].abs() >= lane) {
                out.push(v);
            }
        }
        if !s.through {
            let (a, b) = (s.post + s.gnd + near + 0.1, s.post);
            for v in [[a, -b], [a, b], [b, -a], [b, a]] {
                out.push(v);
                out.push([-v[0], v[1]]);
            }
        }
        let mut y = ring + 0.1;
        while y < self.len - r - 0.05 {
            let x = self.lane(y - near).max(self.lane(y + near)) + near;
            for v in [[x, y], [-x, y]] {
                let clear = out
                    .iter()
                    .all(|o| (o[0] - v[0]).hypot(o[1] - v[1]) > 4.0 * r + 0.25);
                if free(v) && clear {
                    out.push(v);
                }
            }
            y += self.pitch;
        }
        out
    }

    pub fn check(&self) -> Result<(), String> {
        let (s, c) = (self, &self.sma);
        let bad = |t: &str| Err(t.to_string());
        if s.h.iter().any(|v| *v <= 0.0) || s.w.min(s.w1).min(s.g).min(s.via_r) <= 0.0 {
            return bad("the laminates, the line, its gap and the vias must be above 0");
        }
        if s.pad < c.hole + 0.15 || s.pad < c.pin_r {
            return bad("the pad is smaller than the hole or the pin");
        }
        if s.mouth < s.pad + 0.12 {
            return bad("the pad touches the pour beside it (pad, mouth)");
        }
        if c.through && c.down < s.h.iter().sum::<f64>() + 0.1 {
            return bad("the pins end inside the board (down)");
        }
        if c.through && (s.cut.min(s.deep) < c.hole + 0.2 || s.far < s.pad + 0.12) {
            return bad("the hole or its pad touches a plane (cut, deep, far)");
        }
        let all = [s.mouth, s.cut, s.deep, s.far];
        let most = all.into_iter().fold(0.0, f64::max);
        let post = c.post * std::f64::consts::SQRT_2;
        if c.through && most > post - c.post_hole - 0.25 {
            return bad("an opening reaches the posts' holes");
        }
        if !c.through && s.mouth > (c.post - c.gnd) * std::f64::consts::SQRT_2 {
            return bad("the opening cuts into the ground pads (mouth)");
        }
        // The line passes between the ground pads or posts.
        let room = c.post - if c.through { c.post_hole + 0.2 } else { c.gnd };
        if s.lane(0.0).max(s.lane(s.len)) > room {
            return bad("the line and its gaps do not pass between the ground pads");
        }
        if s.l1 < s.pad || s.len < s.l1.max(c.half + 1.0) + 2.0 {
            return bad(
                "the first stretch ends inside the pad, or the line is too short (l1, len)",
            );
        }
        Ok(())
    }

    /// Outline of the pour's part at x > 0 in the line's layer.
    pub fn pour(&self, half: f64, back: f64) -> Vec<[f64; 2]> {
        let r = self.mouth;
        let lane = self.lane(0.0).min(r * 0.98);
        let last = std::f64::consts::PI - (lane / r).asin();
        let mut p = vec![[half, back], [half, self.len]];
        let (a, b) = (self.lane(0.0), self.lane(self.len));
        p.push([b, self.len]);
        let top = (r * r - lane * lane).sqrt();
        if self.l1 > top {
            // The wider opening goes on one gap past the step.
            let y = if a > b {
                self.l1 + self.g
            } else {
                self.l1 - self.g
            };
            let y = y.max(top + 0.01);
            p.push([b, y]);
            p.push([a, y]);
        }
        let n = 20;
        for i in 0..=n {
            // From the lane round to straight behind the pin.
            let t = last * f64::from(n - i) / f64::from(n);
            p.push([r * t.sin(), -r * t.cos()]);
        }
        p.push([0.0, back]);
        p
    }

    /// The model. `whole`: both halves, with round metal, to look at or for
    /// another solver; else the half at x > 0, its ports 100 ohm for 50,
    /// with square metal of the round one's capacitance (it lies on the
    /// mesh's own lines, where a round coax on a small mesh reads high).
    pub fn model(&self, whole: bool) -> Result<Model, String> {
        self.check()?;
        let (s, c) = (self, &self.sma);
        let m = |v: f64| v * 1e-3;
        let top: f64 = s.h.iter().sum();
        // The copper's heights from the line's side on; the board is upside
        // down for a line on the bottom.
        let at = |k: usize| {
            let d: f64 = s.h[..k].iter().sum();
            if c.through {
                d
            } else {
                top - d
            }
        };
        let (half, back) = (c.half + 3.0, -(c.half + 2.0));
        // A whole plane shields all behind it.
        let zlo = if c.through {
            top - c.down - 3.0
        } else if s.cut <= 0.0 {
            at(1)
        } else if s.deep <= 0.0 {
            at(2)
        } else {
            0.0
        };
        let zhi = top + c.foot_h + 2.5;
        let bx = |lo: [f64; 3], hi: [f64; 3], fill: Fill| Solid {
            shape: Shape::Box {
                lo: lo.map(m),
                hi: hi.map(m),
            },
            fill,
        };
        let pec = |net| Fill::Pec { net };
        let diel = |er, tand| Fill::Dielectric { er, tand };
        let rod = |p: [f64; 2], r: f64, a: f64, b: f64, fill: Fill| {
            if whole {
                Solid {
                    shape: Shape::Cyl {
                        axis: 2,
                        c: p.map(m),
                        r: m(r),
                        lo: m(a),
                        hi: m(b),
                    },
                    fill,
                }
            } else {
                let q = 1.695 * r / 2.0;
                bx([p[0] - q, p[1] - q, a], [p[0] + q, p[1] + q, b], fill)
            }
        };
        let mut solids = Vec::new();
        for k in 0..3 {
            let (a, b) = (at(k), at(k + 1));
            let (a, b) = (a.min(b).max(zlo), a.max(b));
            if b > a + 1e-9 {
                solids.push(bx(
                    [-half, back, a],
                    [half, s.len, b],
                    diel(s.er[k], s.tand[k]),
                ));
            }
        }
        if !whole {
            // Laminate where the line's copper and gap end: a dielectric's
            // faces are always mesh lines.
            let (a, b) = (at(0).min(at(1)), at(0).max(at(1)));
            let f = || diel(s.er[0], s.tand[0]);
            // And over and under the copper.
            let (t, u) = (0.3 * s.h[0], if c.through { -1.0 } else { 1.0 });
            let l = [-half, 0.0];
            let (p, q) = (at(0), at(0) - u * t);
            solids.push(bx([l[0], l[1], p.min(q)], [half, s.len, p.max(q)], f()));
            let q = at(0) + u * t;
            let air = diel(1.0, 0.0);
            solids.push(bx([l[0], l[1], p.min(q)], [half, s.len, p.max(q)], air));
            for (y0, y1, w) in [(0.0, s.l1, s.w1), (s.l1, s.len, s.w)] {
                let x = w / 2.0;
                solids.push(bx([-x - s.g, y0, a], [x + s.g, y1, b], f()));
                solids.push(bx([-x, y0, a], [x, y1, b], f()));
                // Lines close by the edges, where the field peaks: with a
                // cell or two across the gap the mesh holds a line 15 %
                // off its impedance.
                for x in [x, x + s.g] {
                    for d in [-0.15, 0.15] {
                        let x = x + d * s.g;
                        solids.push(bx([-x, y0, a], [x, y1, b], f()));
                    }
                }
            }
        }
        // The body, its feet and coax.
        let q = c.half;
        solids.push(bx([-q, -q, top + c.foot_h], [q, q, zhi], pec(0)));
        for sx in [-1.0, 1.0] {
            for sy in [-1.0, 1.0] {
                let (x, y): (f64, f64) = (sx * q, sy * q);
                let (u, v): (f64, f64) = (sx * (q - c.foot), sy * (q - c.foot));
                solids.push(bx(
                    [x.min(u), y.min(v), top],
                    [x.max(u), y.max(v), top + c.foot_h],
                    pec(0),
                ));
                if c.through {
                    let p = [sx * c.post, sy * c.post];
                    solids.push(rod(p, c.post_hole, 0.0, top, pec(0)));
                    solids.push(rod(p, c.post_r, top - c.down, 0.0, pec(0)));
                }
            }
        }
        let bore = s.bore();
        let ptfe = || diel(PTFE, 0.0002);
        if whole {
            solids.push(rod([0.0; 2], bore, top + c.foot_h, zhi, ptfe()));
        } else {
            let b = bore / 0.5393 / 2.0;
            solids.push(bx([-b, -b, top + c.foot_h], [b, b, zhi], ptfe()));
        }
        solids.push(rod([0.0; 2], c.pin_r, top + c.foot_h, zhi, ptfe()));
        for v in s.vias() {
            if whole || v[0] > -s.via_r {
                solids.push(rod(v, s.via_r, zlo.max(0.0), top, pec(0)));
            }
        }
        solids.push(rod([0.0; 2], c.pin_r, top, zhi, pec(1)));
        if c.through {
            solids.push(rod([0.0; 2], c.hole, 0.0, top, pec(1)));
            solids.push(rod([0.0; 2], c.pin_r, top - c.down, 0.0, pec(1)));
        }

        let sheet = |z: f64, poly: Vec<[f64; 2]>, net| Sheet {
            axis: 2,
            at: m(z),
            poly: poly.iter().map(|p| p.map(m)).collect(),
            holes: Vec::new(),
            disc: None,
            net,
        };
        let rect = |z: f64, lo: [f64; 2], hi: [f64; 2], net| {
            sheet(z, vec![lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]], net)
        };
        let disc = |z: f64, r: f64| {
            let mut d = sheet(z, Vec::new(), 1);
            d.disc = Some(([0.0, 0.0], m(r)));
            d
        };
        let line = at(0);
        let mut sheets = vec![
            disc(line, s.pad),
            rect(line, [-s.w1 / 2.0, 0.0], [s.w1 / 2.0, s.l1], 1),
            rect(line, [-s.w / 2.0, s.l1], [s.w / 2.0, s.len], 1),
        ];
        if c.through {
            sheets.push(disc(top, s.pad));
        }
        let right = s.pour(half, back);
        let mut left: Vec<[f64; 2]> = right.iter().map(|p| [-p[0], p[1]]).collect();
        left.reverse();
        sheets.push(sheet(line, right, 0));
        sheets.push(sheet(line, left, 0));
        for (k, r) in [(1, s.cut), (2, s.deep), (3, s.far)] {
            let z = at(k);
            if z < zlo - 1e-9 {
                continue;
            }
            let mut p = rect(z, [-half, back], [half, s.len], 0);
            if r > 0.0 {
                p.holes = vec![([0.0, 0.0], [0.0, 0.0], m(r))];
            }
            sheets.push(p);
        }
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
        let left = if whole { -1.0 } else { 0.0 };
        let r = (bore * 1.05).min(c.half);
        let wide = (s.w / 2.0 + s.g + 1.0).min(half);
        let up = 4.0 * s.h[0].max(s.g);
        let z = if c.through {
            [-up, at(1)]
        } else {
            [at(1), (line + up).min(zhi)]
        };
        let mut walls = [Wall::Radiation; 6];
        (walls[3], walls[5]) = (Wall::Pec, Wall::Pec);
        if !whole {
            walls[0] = Wall::Magnetic;
        }
        if !c.through {
            walls[4] = Wall::Pec;
        }
        Ok(Model {
            spec_ghz: None,
            lo: [m(left * half), m(back), m(zlo)],
            hi: [m(half), m(s.len), m(zhi)],
            walls,
            er: 1.0,
            solids,
            sheets,
            ports: vec![
                port("SMA", 2, [left * r, -r], [r, r]),
                port("Line", 1, [left * wide, z[0]], [wide, z[1]]),
            ],
            copper: None,
            lumped: Vec::new(),
        })
    }

    /// The launch as a board to copy from: fixed copper (a pour's clearance
    /// rule would move the openings), the vias, and the connector as J1.
    pub fn board(&self) -> crate::Board {
        use crate::{
            Component, Land, LayerKind, LayerRef, Length, Net, Pad, PadShape, Point, Polygon, Side,
            Via,
        };
        const MIL: f64 = 1.0 / 0.0254;
        let (s, c) = (self, &self.sma);
        let (half, back) = (c.half + 3.0, -(c.half + 2.0));
        let mut b = crate::newdoc::board(&crate::newdoc::NewBoard {
            size: [2.0 * half * MIL, (s.len - back) * MIL],
            copper: 4,
            thickness: s.h.iter().sum::<f64>() * MIL,
            ..Default::default()
        });
        // From the top down; a through part's line is on the bottom.
        let from_top = |k: usize| if c.through { 2 - k } else { k };
        let mut i = 0;
        for l in &mut b.stackup.layers {
            if l.kind == LayerKind::Dielectric && i < 3 {
                let k = from_top(i);
                l.thickness = Length::from_mil(s.h[k] * MIL);
                l.dielectric_constant = Some(s.er[k]);
                l.loss_tangent = Some(s.tand[k]);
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
        let layer = |k: usize| if c.through { 3 - k as u8 } else { k as u8 };
        let at = |p: [f64; 2]| Point::mil((p[0] + half) * MIL, (p[1] - back) * MIL);
        let mm = |v: f64| Length::from_mil(v * MIL);
        let area = |l: u8, net: u32, pts: Vec<[f64; 2]>| Polygon {
            layer: LayerRef::Copper(l),
            net: Some(net),
            outline: pts.into_iter().map(at).collect(),
            holes: Vec::new(),
            pour: None,
            component: None,
            teardrop: false,
        };
        let g = &mut b.geometry;
        let (x, y) = (s.w1 / 2.0, s.w / 2.0);
        let line = vec![
            [-x, 0.0],
            [x, 0.0],
            [x, s.l1],
            [y, s.l1],
            [y, s.len],
            [-y, s.len],
            [-y, s.l1],
            [-x, s.l1],
        ];
        g.polygons.push(area(layer(0), 1, line));
        let right = s.pour(half, back);
        let left = right.iter().map(|p| [-p[0], p[1]]).collect();
        g.polygons.push(area(layer(0), 0, right));
        g.polygons.push(area(layer(0), 0, left));
        for (k, r) in [(1, s.cut), (2, s.deep), (3, s.far)] {
            let mut p = area(
                layer(k),
                0,
                vec![[-half, back], [half, back], [half, s.len], [-half, s.len]],
            );
            if r > 0.0 {
                p.holes.push(
                    (0..72)
                        .map(|i| (f64::from(i) * 5.0).to_radians())
                        .map(|t| at([r * t.cos(), r * t.sin()]))
                        .collect(),
                );
            }
            g.polygons.push(p);
        }
        for v in s.vias() {
            g.vias.push(Via {
                net: Some(0),
                from_layer: 0,
                to_layer: 3,
                at: at(v),
                diameter: mm(4.0 * s.via_r),
                hole: mm(2.0 * s.via_r),
                rings: Vec::new(),
                fab: Default::default(),
            });
        }
        let o = at([0.0, 0.0]);
        let mut j = Component {
            designator: "J1".into(),
            footprint: if c.through {
                "SMA_132225"
            } else {
                "SMA-J-P-X-RA-SM1"
            }
            .into(),
            library_ref: None,
            x: o.x,
            y: o.y,
            rotation_deg: 0.0,
            side: Side::Top,
            sheet: None,
            params: Default::default(),
            locked: false,
        };
        j.params.insert("Part".into(), c.name.into());
        b.components.push(j);
        let mut pad = |name: String, net: u32, p: [f64; 2], size: f64, hole: f64| {
            b.geometry.pads.push(Pad {
                layer: if c.through {
                    LayerRef::AllCopper
                } else {
                    LayerRef::Copper(0)
                },
                net: Some(net),
                component: Some(0),
                name,
                at: at(p),
                size_x: mm(size),
                size_y: mm(size),
                hole: mm(hole),
                shape: if net == 0 && !c.through {
                    PadShape::Rect
                } else {
                    PadShape::Round
                },
                rotation_deg: 0.0,
                outline: Vec::new(),
                // The planes keep clear of the hole, not of a pad: the pin's
                // has none on their layers.
                stack: if net == 1 && c.through {
                    [0, 3]
                        .map(|layer| Land {
                            layer,
                            shape: PadShape::Round,
                            size_x: mm(size),
                            size_y: mm(size),
                            rotation_deg: 0.0,
                            outline: Vec::new(),
                        })
                        .to_vec()
                } else {
                    Vec::new()
                },
                fab: Default::default(),
            })
        };
        pad("1".into(), 1, [0.0, 0.0], 2.0 * s.pad, 2.0 * c.hole);
        let q = c.post;
        for (i, p) in [[-q, -q], [q, -q], [q, q], [-q, q]].into_iter().enumerate() {
            pad(format!("{}", i + 2), 0, p, 2.0 * c.gnd, 2.0 * c.post_hole);
        }
        crate::connectivity::analyse(&mut b);
        b
    }

    /// What the search may move.
    pub fn offers(&self) -> Vec<Vary> {
        let c = &self.sma;
        let r = |v: f64| (v * 100.0).round() / 100.0;
        let v = |key: &str, lo: f64, hi: f64, step: f64| Vary {
            key: key.into(),
            on: true,
            lo: r(lo),
            hi: r(hi),
            step,
        };
        let mut out = vec![
            v("w1", (0.4 * self.w).max(0.12), 3.0 * self.w, 0.02),
            v("l1", self.pad + 0.4, 6.5, 0.1),
        ];
        if c.through {
            let most = c.post * std::f64::consts::SQRT_2 - c.post_hole - 0.25;
            out.push(v("mouth", self.pad + 0.15, most, 0.05));
            out.push(v("cut", c.hole + 0.2, most, 0.05));
            out.push(v("deep", c.hole + 0.2, most, 0.05));
            out.push(v("far", self.pad + 0.15, most, 0.05));
        } else {
            let most = (c.post - c.gnd) * std::f64::consts::SQRT_2 - 0.02;
            out.push(v("mouth", self.pad + 0.15, most, 0.05));
            out.push(v("cut", 0.0, 2.2, 0.05));
        }
        out
    }
}

impl StandSma {
    /// (GHz, S11, S21).
    fn solved(
        &self,
        setup: &Setup,
        go: &dyn Fn(&str) -> bool,
    ) -> Result<Vec<(f64, [faer::c64; 2])>, String> {
        let mut setup = setup.clone();
        setup.z_ref = setup.z_ref.map(|z| 2.0 * z);
        let sol = fem3d::solve(&self.model(false)?, &setup, |l| go(l))?;
        let n = sol.n();
        Ok((sol.f.iter().zip(&sol.s))
            .map(|(f, s)| (*f, [s[0] + self.off(*f), s[n]]))
            .collect())
    }

    fn off(&self, f: f64) -> faer::c64 {
        let m = &self.more;
        let c = |k: usize| faer::c64::new(m[k][1], m[k][2]);
        match m.iter().position(|p| p[0] >= f) {
            None => m
                .last()
                .map_or(faer::c64::new(0.0, 0.0), |_| c(m.len() - 1)),
            Some(0) => c(0),
            Some(k) => {
                let t = (f - m[k - 1][0]) / (m[k][0] - m[k - 1][0]);
                c(k - 1) * (1.0 - t) + c(k) * t
            }
        }
    }

    /// Takes a measured S11 of this very launch (GHz, value; upwards) to
    /// correct every later solve by.
    pub fn follow(
        &mut self,
        s11: &[(f64, faer::c64)],
        setup: &Setup,
        go: &dyn Fn(&str) -> bool,
    ) -> Result<(), String> {
        self.more.clear();
        let own = self.solved(setup, go)?;
        let (Some(a), Some(b)) = (s11.first(), s11.last()) else {
            return Err("no frequencies in it".into());
        };
        let short = |f: f64| f < a.0 - 0.02 * b.0 || f > 1.02 * b.0;
        if let Some((f, _)) = own.iter().find(|(f, _)| short(*f)) {
            return Err(format!(
                "it runs from {} to {} GHz, and {f:.2} GHz is wanted",
                a.0, b.0
            ));
        }
        self.more = (own.iter())
            .map(|(f, s)| {
                let near = |p: &&(f64, faer::c64), q: &&(f64, faer::c64)| {
                    (p.0 - f).abs().total_cmp(&(q.0 - f).abs())
                };
                let d = s11.iter().min_by(near).map_or(s[0], |m| m.1) - s[0];
                [*f, d.re, d.im]
            })
            .collect();
        Ok(())
    }
}

impl Launch for StandSma {
    fn read(&self, k: &str) -> Option<f64> {
        self.get(k)
    }
    fn put(&mut self, k: &str, v: f64) -> bool {
        self.set(k, v)
    }
    fn sound(&self) -> Result<(), String> {
        self.check()
    }
    fn corrected(&self) -> bool {
        !self.more.is_empty()
    }
    fn curve(&self, setup: &Setup, go: &dyn Fn(&str) -> bool) -> Result<Vec<[f64; 3]>, String> {
        let db = |z: &faer::c64| 20.0 * z.re.hypot(z.im).max(1e-9).log10();
        Ok((self.solved(setup, go)?.iter())
            .map(|(f, s)| [*f, db(&s[0]), db(&s[1])])
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_correction_between_its_points() {
        let mut s = StandSma::new(SAMTEC);
        assert_eq!(s.off(3.0), faer::c64::new(0.0, 0.0));
        s.more = vec![[1.0, 0.1, 0.0], [3.0, 0.3, -0.2]];
        let at = |f: f64, re: f64, im: f64| {
            let d = s.off(f) - faer::c64::new(re, im);
            assert!(d.re.hypot(d.im) < 1e-12, "{f}");
        };
        at(0.5, 0.1, 0.0);
        at(2.0, 0.2, -0.1);
        at(9.0, 0.3, -0.2);
    }

    #[test]
    fn both_connectors_stand_on_the_board() {
        for sma in [SAMTEC, AMPHENOL] {
            let s = StandSma::new(sma);
            s.check().unwrap();
            let m = s.model(false).unwrap();
            assert_eq!(m.ports.len(), 2);
            let b = s.board();
            assert_eq!((b.geometry.pads.len(), b.nets.len()), (5, 2));
            assert_eq!(m.lo[0], 0.0);
            for v in s.vias() {
                assert!(v[0].hypot(v[1]) - s.via_r > s.mouth.max(s.cut) + 0.1);
                assert!(v[1] < 0.0 || v[0].abs() - s.via_r > s.w / 2.0 + s.g);
            }
            for o in s.offers() {
                assert!(o.lo < o.hi && s.get(&o.key).is_some(), "{o:?}");
            }
            let mut b = s.clone();
            for k in StandSma::KEYS {
                assert!(b.set(k, 1.0), "{k}");
            }
        }
        let mut s = StandSma::new(AMPHENOL);
        s.set("cut", 0.8);
        assert!(s.check().unwrap_err().contains("plane"));
    }

    /// Every ground via must be in the mesh when the unknowns allow it: 6
    /// of the Amphenol's 14 (half of it) stayed out at any limit.
    #[test]
    fn no_via_left_out_of_the_mesh() {
        for sma in [SAMTEC, AMPHENOL] {
            let setup = Setup {
                f_adapt: 8.0,
                max_unknowns: 400_000,
                ..Setup::default()
            };
            let said = std::cell::RefCell::new(Vec::new());
            let m = StandSma::new(sma).model(false).unwrap();
            // Only the start mesh: stopped before the first solve.
            let r = fem3d::solve(&m, &setup, |l| {
                said.borrow_mut().push(l.to_string());
                !l.contains("copper path") && !l.starts_with("note")
            });
            assert!(r.is_err());
            let said = said.into_inner();
            assert!(!said.iter().any(|l| l.contains("left out")), "{said:?}");
        }
    }
}
