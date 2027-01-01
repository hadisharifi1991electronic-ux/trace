//! A mated open-pin-field connector between two boards (`trace fem
//! pin_field key=value`), for the 3D FEM: Samtec's 0.8 mm SEAM8 and SEAF8,
//! 10 mm apart (SEAM8's 5 mm lead) or 7 mm (its 2 mm lead).
//!
//! The contacts are as the makers' prints cut them (SEAM8 sheet 2, SEAF8
//! sheet 2) and SEAM8's STEP model has them outside its body: 0.13 mm
//! blades in back-to-back rows 1.2 mm apart at their tails, 0.8 mm to the
//! next two rows. Bends and tapers are steps. The blades' widths are off the
//! prints' side and top views (the STEP model shows only part of the
//! terminal's). The prints do not give the width of the lead inside the
//! plastic (`leg`; it goes in through a slot as wide as the tail) nor the
//! plastic's permittivity (`er`).
//!
//! Which contact is what is a map, a letter a contact, rows A, B, ... from
//! a slash to the next: `S` a signal with a 50 ohm port on either board, `D`
//! the one to look at (its ports are 1 and 2), `P` and `N` a pair to look at
//! (ports 1, 2 and 3, 4), `G` ground, `.` joined to nothing.
//!
//! A port stands under its pad, between it and the board's plane, so S has
//! the pads in it and no trace. A ground pad has a hole to the plane right
//! under it. Axes: along a row x, across the rows y, from the terminal's
//! board to the socket's z. Dimensions are mm; copper is perfect.

use crate::fem3d::{c64, Fill, Lumped, Mesh, Model, Setup, Shape, Solid, Solution, Wall};

#[derive(Clone, Debug, PartialEq)]
pub struct PinField {
    /// Rows A, B, ... of letters.
    pub map: Vec<Vec<char>>,
    /// Board to board: 10 or 7.
    pub stack: f64,
    /// The terminal's blade, the socket's, and both in the plastic: widths.
    pub tip: f64,
    pub beam: f64,
    pub leg: f64,
    pub t: f64,
    /// The plastic.
    pub er: f64,
    pub tand: f64,
    /// The boards over their first plane.
    pub h: f64,
    pub er_b: f64,
    pub tand_b: f64,
    /// From the body out to the walls.
    pub air: f64,
    /// Half the field, cut down the middle of the middle column.
    pub half: f64,
    /// All of a connector: its bodies go on to their real ends, and its
    /// contacts are counted from 1.
    pub whole: f64,
    /// Along a row: 0.8 (SEAM8), or 1.27 (SEAM and SEAF, the FMC and FMC+
    /// connector: `searay`).
    pub pitch: f64,
}

/// Along a row, and between the middles of the back-to-back rows.
const PITCH: f64 = 0.8;
const PAIR: f64 = 2.0;
/// Of a contact's half of its pair, from the middle out: the wall between
/// the two, the pad's inner side, the terminal's outer face, the lead's
/// two faces, the next wall, the body's side.
const WALL: f64 = 0.13;
const PAD: [f64; 2] = [0.343, 0.84];
const FACE: f64 = 0.47;
const LEAD: [f64; 2] = [0.535, 0.665];
const SIDE: f64 = 1.15;
/// How far the bodies, the socket's well and the terminal's walls go on past
/// the last contact's cell.
const ENDS: [f64; 3] = [2.92, 1.24, 1.14];
/// Half the pad and the tail along the row.
const HALF: f64 = 0.28;
const SOLDER: f64 = 0.15;
/// The bodies stand this high off their boards.
const FOOT: f64 = 0.67;

impl Default for PinField {
    fn default() -> Self {
        PinField {
            map: Self::pattern("se", 4, 3).unwrap_or_default(),
            stack: 10.0,
            tip: 0.346,
            beam: 0.44,
            leg: 0.56,
            t: 0.13,
            er: 3.5,
            tand: 0.005,
            h: 0.127,
            er_b: 4.2,
            tand_b: 0.02,
            air: 2.0,
            half: 0.0,
            whole: 0.0,
            pitch: PITCH,
        }
    }
}

/// Samtec's 1.27 mm SEAM and SEAF, rows 1.27 mm apart, as their STEP models
/// (ASP-188588-01, ASP-184329-01: FMC+) cut them. All from the middle of a
/// back-to-back pair of rows out: the socket's nose stands there with its
/// beams on either side, and the terminal's blades close round them.
const BIG: f64 = 1.27;
/// The faces across the rows, those within 0.05 mm of each other made one:
/// the nose's with the socket's lead and its beam pressed in, the blade's
/// inner, the beam's crest, the blade's outer, the socket lead's with the
/// blade's where pressed out, the feet's, the wall's.
const U: [f64; 7] = [0.51, 0.56, 0.64, 0.705, 0.765, 0.968, 1.106];
/// Half widths along the row: the blade's bent tip, the blade, the beam and
/// the socket's tail, the feet.
const W: [f64; 3] = [0.1, 0.21, 0.36];
/// From a board to its connector's own zero (the solder under it).
const GAP: f64 = 0.05;

/// A port of the model: its contact's row and column, and on which board.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PinPort {
    pub row: usize,
    pub col: usize,
    pub socket: bool,
}

impl PinField {
    pub const KEYS: [&'static str; 14] = [
        "stack", "tip", "beam", "leg", "t", "er", "tand", "h", "er_b", "tand_b", "air", "half",
        "whole", "pitch",
    ];

    /// Set a dimension by name (mm); false if unknown.
    pub fn set(&mut self, k: &str, v: f64) -> bool {
        *match k {
            "stack" => &mut self.stack,
            "tip" => &mut self.tip,
            "beam" => &mut self.beam,
            "leg" => &mut self.leg,
            "t" => &mut self.t,
            "er" => &mut self.er,
            "tand" => &mut self.tand,
            "h" => &mut self.h,
            "er_b" => &mut self.er_b,
            "tand_b" => &mut self.tand_b,
            "air" => &mut self.air,
            "half" => &mut self.half,
            "whole" => &mut self.whole,
            "pitch" => &mut self.pitch,
            _ => return false,
        } = v;
        true
    }

    /// The 1.27 mm SEAM and SEAF, 8.5 mm apart (FMC+), with `map`.
    pub fn searay(map: Vec<Vec<char>>) -> PinField {
        PinField {
            map,
            stack: 8.5,
            leg: 0.92,
            pitch: BIG,
            ..PinField::default()
        }
    }

    fn big(&self) -> bool {
        self.pitch > 1.0
    }

    /// The maker's own test patterns, on `rows` x `cols` contacts: `se`
    /// every other contact a signal, `pair` pairs across the back-to-back
    /// rows with grounds between.
    pub fn pattern(name: &str, rows: usize, cols: usize) -> Option<Vec<Vec<char>>> {
        let mid = cols / 2;
        // The driven row: C of four or more, in the middle of the field.
        let deep = match rows {
            0..=3 => 0,
            4..=7 => 2,
            _ => rows / 4 * 2,
        };
        let at = |r: usize, c: usize| match name {
            "se" if (r, c) == (deep, mid) => Some('D'),
            "se" if (r + c + deep + mid).is_multiple_of(2) => Some('S'),
            "pair" if r / 2 == deep / 2 && c == mid => {
                Some(if r.is_multiple_of(2) { 'P' } else { 'N' })
            }
            "pair" if (r / 2 + c + deep / 2 + mid).is_multiple_of(2) => Some('S'),
            "se" | "pair" => Some('G'),
            _ => None,
        };
        (0..rows)
            .map(|r| (0..cols).map(|c| at(r, c)).collect())
            .collect()
    }

    /// Read a map: a pattern (`se`, `pair`, `se:6x5`) or its letters.
    pub fn read_map(&mut self, s: &str) -> Result<(), String> {
        let (name, size) = s.split_once(':').unwrap_or((s, "4x3"));
        if let Some((r, c)) = size.split_once('x') {
            if let (Ok(r), Ok(c)) = (r.parse::<usize>(), c.parse::<usize>()) {
                if let Some(m) = Self::pattern(name, r.min(10), c.min(50)) {
                    self.map = m;
                    return Ok(());
                }
            }
        }
        self.map = (s.split('/').map(|r| r.to_uppercase().chars().collect())).collect();
        Ok(())
    }

    pub fn check(&self) -> Result<(), String> {
        let bad = |t: &str| Err(format!("pin_field: {t}"));
        let cols = self.map.first().map_or(0, Vec::len);
        if self.map.len() < 2 || !self.map.len().is_multiple_of(2) || cols == 0 {
            return bad("the map wants an even number of rows, 2 to 10 (map=se, map=pair:6x5 or letters: GSG/SGS)");
        }
        if self.map.iter().any(|r| r.len() != cols) {
            return bad("the map's rows are not all as long");
        }
        let all = || self.map.iter().flatten();
        if let Some(c) = all().find(|c| !"SDPNG.".contains(**c)) {
            return bad(&format!("{c} in the map: S, D, P, N, G and . only"));
        }
        if !all().any(|c| *c == 'G') || !all().any(|c| "SDPN".contains(*c)) {
            return bad("the map wants a ground and a signal");
        }
        let n = |x: char| all().filter(|c| **c == x).count();
        if n('D') > 1 || n('P') > 1 || n('P') != n('N') || n('D') + n('P') > 1 {
            return bad("one D, or one P and one N");
        }
        if self.pitch != PITCH && self.pitch != BIG {
            return bad("pitch is 0.8 (SEAM8) or 1.27 mm (SEAM and SEAF)");
        }
        if self.big() {
            if self.stack != 8.5 && self.stack != 10.0 {
                return bad("stack is 8.5 or 10 mm at a pitch of 1.27 (SEAM's 2 and 3.5 mm leads on a 6.5 mm SEAF)");
            }
            if !(2.0 * W[1]..=1.1).contains(&self.leg) {
                return bad("the lead in the plastic is 0.45 to 1.1 mm wide (leg)");
            }
            if self.whole > 0.5 {
                return bad("whole=1 is for a pitch of 0.8");
            }
        } else if self.stack != 7.0 && self.stack != 10.0 {
            return bad("stack is 7 or 10 mm (SEAM8's 2 and 5 mm leads)");
        }
        if [self.t, self.h, self.air, self.tip]
            .iter()
            .any(|v| *v <= 0.0)
        {
            return bad("sizes must be above 0");
        }
        if self.big() {
        } else if self.tip > self.beam || self.beam > self.leg || self.leg > 2.0 * HALF + 1e-9 {
            return bad(
                "the terminal's blade is no wider than the socket's, that than the lead, that than its 0.56 mm pad (tip, beam, leg)",
            );
        }
        if !self.big() && (self.t > LEAD[1] - WALL - 0.1 || (self.t - 0.13).abs() > 0.03) {
            return bad("the contacts are 0.13 mm thick (t within 0.03)");
        }
        if self.half > 0.5 {
            let even = cols.is_multiple_of(2);
            let turned = |r: &Vec<char>| r.iter().zip(r.iter().rev()).any(|(a, b)| a != b);
            if even || self.map.iter().any(turned) {
                return bad("half=1 wants a map the same both ways round its middle column");
            }
        }
        Ok(())
    }

    /// The ports of S in turn: the one looked at first, then the others, each
    /// on the terminal's board and then the socket's.
    pub fn ports(&self) -> Vec<PinPort> {
        let cols = self.map.first().map_or(0, Vec::len);
        let first = if self.half > 0.5 { cols / 2 } else { 0 };
        let mut v = Vec::new();
        for want in ["DP", "N", "S"] {
            for (row, r) in self.map.iter().enumerate() {
                for (col, c) in r.iter().enumerate().skip(first) {
                    if want.contains(*c) {
                        v.extend([false, true].map(|socket| PinPort { row, col, socket }));
                    }
                }
            }
        }
        // Of a whole connector the nearest come first.
        if self.whole > 0.5 && !v.is_empty() {
            let of = |p: &PinPort| self.middle(p.row, p.col);
            let away = |p: &PinPort| {
                let s = if p.row.is_multiple_of(2) { -1.0 } else { 1.0 };
                [of(p)[0], of(p)[1] + s * 0.6]
            };
            let first = away(&v[0]);
            let far = |p: &PinPort| {
                let q = away(p);
                (q[0] - first[0]).hypot(q[1] - first[1])
            };
            let n = if self.map.iter().flatten().any(|c| *c == 'P') {
                4
            } else {
                2
            };
            v[n..].sort_by(|a, b| far(a).total_cmp(&far(b)));
        }
        v
    }

    /// A contact's name on the connector: row A up, the middle column 16 as
    /// in the maker's report.
    pub fn name(&self, p: &PinPort) -> String {
        let mid = self.map.first().map_or(0, Vec::len) / 2;
        let row = (b'A' + p.row as u8) as char;
        let n = match self.whole > 0.5 {
            true => p.col + 1,
            false => (16 + p.col).saturating_sub(mid),
        };
        let eight = if self.big() { "" } else { "8" };
        let end = if p.socket { "SEAF" } else { "SEAM" };
        format!("{end}{eight}_{row}{n}")
    }

    pub(crate) fn middle(&self, row: usize, col: usize) -> [f64; 2] {
        let cols = self.map.first().map_or(0, Vec::len);
        [
            (col as f64 - (cols as f64 - 1.0) / 2.0) * self.pitch,
            ((row / 2) as f64 - (self.map.len() as f64 / 2.0 - 1.0) / 2.0)
                * if self.big() { 2.0 * BIG } else { PAIR },
        ]
    }

    pub fn model(&self) -> Result<Model, String> {
        self.check()?;
        if self.big() {
            return Ok(self.big_model());
        }
        let (rows, cols) = (self.map.len(), self.map[0].len());
        let top = self.stack;
        // The terminal's floor, the socket's rim, where the two touch, the
        // terminal's end, the socket's floor.
        let floor = top - 4.7;
        let (rim, touch, end, well) = (top - 4.57, top - 3.86, top - 2.79, top - 2.2);
        // (Past the last contacts: the body, the socket's well, the walls.)
        let past = if self.whole > 0.5 { ENDS } else { [0.0; 3] };
        let [x1, xw, xr] = past.map(|e| cols as f64 / 2.0 * PITCH + e);
        let y1 = (rows as f64 / 2.0 - 1.0) / 2.0 * PAIR + SIDE;
        let (wx, wy) = (x1 + self.air, y1 + self.air);
        let cut = if self.half > 0.5 { 0.0 } else { -wx };
        let mut solids: Vec<Solid> = Vec::new();
        let mut add = |lo: [f64; 3], hi: [f64; 3], fill: Fill| {
            let lo = [lo[0].max(cut), lo[1], lo[2]];
            if hi[0] > lo[0] + 1e-9 {
                solids.push(Solid {
                    shape: Shape::Box {
                        lo: lo.map(|v| v * 1e-3),
                        hi: hi.map(|v| v * 1e-3),
                    },
                    fill,
                });
            }
        };
        let diel = |er, tand| Fill::Dielectric { er, tand };
        let (lcp, none) = (diel(self.er, self.tand), diel(1.0, 0.0));
        let fr4 = diel(self.er_b, self.tand_b);
        add([-wx, -wy, -self.h], [wx, wy, 0.0], fr4);
        add([-wx, -wy, top], [wx, wy, top + self.h], fr4);
        // The bodies' floors, and all of the socket's well.
        add([-x1, -y1, FOOT], [x1, y1, floor], lcp);
        add([-x1, -y1, rim], [x1, y1, top - FOOT], lcp);
        let (tip, beam, leg) = (self.tip / 2.0, self.beam / 2.0, self.leg / 2.0);
        for pair in 0..rows / 2 {
            let yc = self.middle(2 * pair, 0)[1];
            // Between the walls the well is open; the terminal's wall and
            // the ribs beside its blades stand in it.
            let q = LEAD[0];
            add([-xw, yc - q, rim], [xw, yc + q, well], none);
            add([-xr, yc - WALL, floor], [xr, yc + WALL, end], lcp);
            for col in 0..cols {
                let xc = self.middle(0, col)[0];
                let wide = PITCH / 2.0;
                for (a, b) in [(xc - wide, xc - beam), (xc + beam, xc + wide)] {
                    add([a, yc - FACE, floor], [b, yc + FACE, end], lcp);
                }
                for s in [-1.0, 1.0] {
                    // Behind each lead and beside the socket's blade: air.
                    let mut open = |w: f64, u0: f64, u1: f64, z0: f64, z1: f64| {
                        let (a, b) = (yc + s * u0, yc + s * u1);
                        add([xc - w, a.min(b), z0], [xc + w, a.max(b), z1], none);
                    };
                    open(leg, WALL, q, FOOT, floor);
                    open(leg, WALL, q, well, top - FOOT);
                    open(beam, q, PAD[1], rim, well);
                }
            }
        }
        for (row, r) in self.map.iter().enumerate() {
            for (col, kind) in r.iter().enumerate() {
                let [xc, yc] = self.middle(row, col);
                let s = if row % 2 == 0 { -1.0 } else { 1.0 };
                let net = if *kind == 'G' {
                    0
                } else {
                    (row * cols + col + 1) as u32
                };
                let mut bar = |w: f64, u: [f64; 2], z: [f64; 2]| {
                    let (a, b) = (yc + s * u[0], yc + s * u[1]);
                    add(
                        [xc - w, a.min(b), z[0]],
                        [xc + w, a.max(b), z[1]],
                        Fill::Pec { net },
                    );
                };
                let thin = [FACE - self.t, FACE];
                // The terminal: solder, tail, lead, the step in, blade, tip.
                bar(HALF, PAD, [0.0, SOLDER]);
                bar(HALF, LEAD, [0.0, FOOT]);
                bar(leg, LEAD, [FOOT, rim]);
                bar(tip, [thin[0], LEAD[1]], [floor, rim]);
                bar(tip, thin, [floor, end]);
                bar(tip, [WALL + 0.07, FACE], [end - self.t, end]);
                // The socket: the same from above, and its blade's bump.
                bar(HALF, PAD, [top - SOLDER, top]);
                bar(HALF, LEAD, [top - FOOT, top]);
                bar(leg, LEAD, [well, top - FOOT]);
                bar(beam, LEAD, [touch - 0.42, well]);
                bar(tip, [FACE, LEAD[0]], [touch - 0.1, touch + 0.1]);
                if *kind == 'G' {
                    bar(tip, [FACE, LEAD[1]], [-self.h, 0.0]);
                    bar(tip, [FACE, LEAD[1]], [top, top + self.h]);
                }
            }
        }
        Ok(self.boxed([wx, wy], solids, [LEAD[1]; 2], tip))
    }

    /// The model of these solids, out to `w` from the middle, its ports at
    /// `u` from their pairs' middles (the terminal's and the socket's) and
    /// `half` wide on either side.
    fn boxed(&self, [wx, wy]: [f64; 2], solids: Vec<Solid>, u: [f64; 2], half: f64) -> Model {
        let top = self.stack;
        let mut lumped = Vec::new();
        for p in self.ports() {
            let [xc, yc] = self.middle(p.row, p.col);
            let s = if p.row % 2 == 0 { -1.0 } else { 1.0 };
            let (z0, z1) = if p.socket {
                (top, top + self.h)
            } else {
                (-self.h, 0.0)
            };
            let on_cut = self.half > 0.5 && xc.abs() < 1e-9;
            let lo = if on_cut { xc } else { xc - half };
            lumped.push(Lumped {
                name: self.name(&p),
                axis: 1,
                z: (yc + s * u[p.socket as usize]) * 1e-3,
                lo: [lo * 1e-3, z0 * 1e-3],
                hi: [(xc + half) * 1e-3, z1 * 1e-3],
                dir: 1,
                // Half a port on the cut: twice its ohms.
                r: if on_cut { 100.0 } else { 50.0 },
                film: false,
            });
        }
        let (side, cut) = if self.half > 0.5 {
            (Wall::Magnetic, 0.0)
        } else {
            (Wall::Radiation, -wx)
        };
        let r = Wall::Radiation;
        Model {
            spec_ghz: None,
            lo: [cut, -wy, -self.h].map(|v| v * 1e-3),
            hi: [wx, wy, top + self.h].map(|v| v * 1e-3),
            walls: [side, r, r, r, Wall::Pec, Wall::Pec],
            er: 1.0,
            solids,
            sheets: Vec::new(),
            ports: Vec::new(),
            copper: None,
            lumped,
        }
    }

    /// The model at a pitch of 1.27 mm. The blade and the beam press each
    /// other aside; that each gives half of it is a guess, as are the
    /// terminal's width in its plastic (`leg`, the socket's) and `er`.
    fn big_model(&self) -> Model {
        let (rows, cols) = (self.map.len(), self.map[0].len());
        let top = self.stack;
        let [nose, face, touch, back, lead, foot, wall] = U;
        let [tip, blade, feet] = W;
        // The terminal's floor; its blades' straight end, their tip's, and
        // the top of the walls behind them.
        let floor = top - 6.59;
        let (bend, end, rim) = (floor + 1.96, floor + 2.48, floor + 2.74);
        // Under the terminal's plastic; heights of the socket's model, from
        // its own board.
        let stand = 0.77;
        let y = |v: f64| top - GAP - v;
        let x1 = cols as f64 / 2.0 * BIG;
        let y1 = rows as f64 / 2.0 * BIG;
        let (wx, wy) = (x1 + self.air, y1 + self.air);
        let cut = if self.half > 0.5 { 0.0 } else { -wx };
        let mut solids: Vec<Solid> = Vec::new();
        let mut add = |lo: [f64; 3], hi: [f64; 3], fill: Fill| {
            let lo = [lo[0].max(cut), lo[1], lo[2]];
            if hi[0] > lo[0] + 1e-9 {
                solids.push(Solid {
                    shape: Shape::Box {
                        lo: lo.map(|v| v * 1e-3),
                        hi: hi.map(|v| v * 1e-3),
                    },
                    fill,
                });
            }
        };
        let diel = |er, tand| Fill::Dielectric { er, tand };
        let (lcp, board) = (diel(self.er, self.tand), diel(self.er_b, self.tand_b));
        add([-wx, -wy, -self.h], [wx, wy, 0.0], board);
        add([-wx, -wy, top], [wx, wy, top + self.h], board);
        // The two floors; the nose between the beams, the walls behind the
        // blades and the ribs between them.
        add([-x1, -y1, stand], [x1, y1, floor], lcp);
        add([-x1, -y1, y(3.54)], [x1, y1, y(1.64)], lcp);
        for pair in 0..rows / 2 {
            let yc = self.middle(2 * pair, 0)[1];
            add([-x1, yc - nose, y(6.04)], [x1, yc + nose, y(3.54)], lcp);
            for s in [-1.0, 1.0] {
                let mut slab = |x: [f64; 2], u: [f64; 2]| {
                    let (a, b) = (yc + s * u[0], yc + s * u[1]);
                    add([x[0], a.min(b), floor], [x[1], a.max(b), rim], lcp);
                };
                slab([-x1, x1], [wall, BIG]);
                for col in 0..cols {
                    let xc = self.middle(0, col)[0];
                    for e in [-1.0, 1.0] {
                        let (a, b) = (xc + e * blade, xc + e * BIG / 2.0);
                        slab([a.min(b), a.max(b)], [lead, wall]);
                    }
                }
            }
        }
        let leg = self.leg / 2.0;
        for (row, r) in self.map.iter().enumerate() {
            for (col, kind) in r.iter().enumerate() {
                let [xc, yc] = self.middle(row, col);
                let s = if row % 2 == 0 { -1.0 } else { 1.0 };
                let net = if *kind == 'G' {
                    0
                } else {
                    (row * cols + col + 1) as u32
                };
                let mut bar = |w: f64, u: [f64; 2], z: [f64; 2]| {
                    let (a, b) = (yc + s * u[0], yc + s * u[1]);
                    add(
                        [xc - w, a.min(b), z[0].min(z[1])],
                        [xc + w, a.max(b), z[0].max(z[1])],
                        Fill::Pec { net },
                    );
                };
                // The terminal: solder, tail, lead, blade (pressed aside
                // from half its way), and its tip bent out.
                bar(feet, [back, foot], [0.0, stand]);
                bar(feet, [face, back], [0.0, stand]);
                bar(leg, [face, back], [stand, floor]);
                let mid = y(5.45);
                bar(blade, [face, back], [floor, mid]);
                bar(blade, [touch, lead], [mid, bend]);
                bar(tip, [back, foot], [bend, y(4.27)]);
                bar(tip, [lead, foot], [y(4.27), end]);
                // The socket: solder, tail, lead in the plastic, beam.
                bar(feet, [lead, foot], [top, y(0.73)]);
                bar(feet, [nose, lead], [top, y(0.73)]);
                bar(blade, [nose, lead], [y(0.73), y(1.64)]);
                bar(leg, [nose, lead], [y(1.64), y(3.54)]);
                bar(blade, [nose, back], [y(3.54), y(4.27)]);
                bar(blade, [nose, touch], [y(4.27), y(5.45)]);
                bar(blade, [nose, face], [y(5.45), y(5.70)]);
                if *kind == 'G' {
                    bar(blade, [face, back], [-self.h, 0.0]);
                    bar(blade, [back, lead], [top, top + self.h]);
                }
            }
        }
        self.boxed([wx, wy], solids, [back, lead], blade)
    }

    /// A starting grid with a plane on every face of metal and plastic, to
    /// `ghz`: the blades keep their true size from the first pass.
    pub fn mesh(&self, model: &Model, ghz: f64) -> Mesh {
        let er = self.er.max(self.er_b);
        let step = 299_792_458.0 / (ghz * 1e9) / er.sqrt() / 5.0;
        // (6 in its place: a third more unknowns, S11 0.1 dB from it.)
        let grow = 15.0;
        let axis = |a: usize| {
            let mut v = vec![model.lo[a], model.hi[a]];
            for s in &model.solids {
                if let Shape::Box { lo, hi } = &s.shape {
                    v.extend([lo[a], hi[a]]);
                }
            }
            for l in &model.lumped {
                match a {
                    0 => v.extend([l.lo[0], l.hi[0]]),
                    1 => v.push(l.z),
                    _ => v.extend([l.lo[1], l.hi[1]]),
                }
            }
            v.sort_by(f64::total_cmp);
            v.dedup_by(|b, a| *b - *a < 1e-9);
            loop {
                let gap = |i: usize| v[i + 1] - v[i];
                let wide = (0..v.len() - 1).find(|&i| {
                    let mut most = step;
                    if i > 0 {
                        most = most.min(grow * gap(i - 1));
                    }
                    if i + 2 < v.len() {
                        most = most.min(grow * gap(i + 1));
                    }
                    gap(i) > most * 1.001
                });
                let Some(i) = wide else {
                    return v;
                };
                v.insert(i + 1, (v[i] + v[i + 1]) / 2.0);
            }
        };
        crate::fem3d::grid_warped(&axis(0), &axis(1), &axis(2), |p| p)
    }
}

/// What the contact or pair looked at does, at each frequency.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub f: Vec<f64>,
    /// Sent back at the terminal's board, and passed on to the socket's (of
    /// a pair its odd mode, against 100 ohm).
    pub back: Vec<c64>,
    pub on: Vec<c64>,
    /// Sent back at the socket's board, driven there.
    pub back2: Vec<c64>,
    /// The other signals' contacts, and what each hears at the end driven
    /// and at the other.
    pub heard: Vec<(String, Vec<c64>, Vec<c64>)>,
}

impl PinField {
    /// The solver's settings for S up to `ghz` over `n` points, and the
    /// model's own starting mesh.
    pub fn setup(&self, model: &Model, ghz: f64, n: usize) -> Setup {
        Setup {
            f_adapt: ghz / 2.0,
            sweep: (1..=n).map(|k| ghz * k as f64 / n as f64).collect(),
            max_passes: 1,
            max_unknowns: 900_000,
            // Each port against its own ohms: one on the cut has 100.
            z_ref: None,
            iterative: Some(false),
            start: Some(self.mesh(model, ghz / 2.0)),
            ..Setup::default()
        }
    }

    /// The settings of its HFSS script.
    pub fn hfss(&self, ghz: f64) -> Setup {
        Setup {
            f_adapt: ghz * 0.75,
            sweep: (1..=400).map(|k| ghz * k as f64 / 400.0).collect(),
            max_passes: 12,
            z_ref: (self.half < 0.5).then_some(50.0),
            ..Setup::default()
        }
    }

    /// Its HFSS script; of a whole connector with ports on the first `near`
    /// contacts alone, the other signals ending in 50 ohm.
    pub fn script(&self, ghz: f64, near: usize, name: &str) -> Result<String, String> {
        let m = self.model()?;
        let parts = match self.whole > 0.5 {
            true => m.lumped.len().saturating_sub(2 * near.max(1)),
            false => 0,
        };
        let opt = crate::hfss::Options {
            parts,
            name: name.into(),
            ..Default::default()
        };
        let title = format!(
            "Pin-field connector, {} x {}",
            self.map.len(),
            self.map[0].len()
        );
        Ok(crate::hfss::script_with(&m, &self.hfss(ghz), &title, &opt).script)
    }

    /// S between ports `i` and `j` of the whole connector, read from a
    /// solution of the whole or of half of it. A lumped port counts its
    /// volts upwards: the socket's from its pad to its plane, turned here.
    fn between(&self, s: &[c64], i: usize, j: usize, p: &[PinPort]) -> c64 {
        let mid = self.map[0].len() / 2;
        let turn = if p[i].socket == p[j].socket {
            1.0
        } else {
            -1.0
        };
        let one = self.half > 0.5 && (p[i].col == mid) != (p[j].col == mid);
        let share = if one { 0.5f64.sqrt() } else { 1.0 };
        s[i * p.len() + j] * turn * share
    }

    pub fn seen(&self, sol: &Solution) -> Result<Seen, String> {
        let p = self.ports();
        if p.len() != sol.n() {
            return Err("the solution is of another map".into());
        }
        let pair = self.map.iter().flatten().any(|c| *c == 'P');
        let mut v = Seen {
            f: sol.f.clone(),
            ..Seen::default()
        };
        let first = if pair { 4 } else { 2 };
        for q in p.iter().skip(first).step_by(2) {
            let n = self.name(q);
            let n = n.trim_start_matches("SEAM8_").trim_start_matches("SEAM_");
            let n = n.to_string();
            v.heard.push((n, Vec::new(), Vec::new()));
        }
        for s in &sol.s {
            let at = |i: usize, j: usize| self.between(s, i, j, &p);
            // Out at board `b`, driven at board `a`.
            let main = |b: usize, a: usize| {
                if pair {
                    (at(b, a) - at(b, 2 + a) - at(2 + b, a) + at(2 + b, 2 + a)) * 0.5
                } else {
                    at(b, a)
                }
            };
            v.back.push(main(0, 0));
            v.on.push(main(1, 0));
            v.back2.push(main(1, 1));
            for (k, h) in v.heard.iter_mut().enumerate() {
                let i = first + 2 * k;
                let of = |i: usize| {
                    if pair {
                        (at(i, 0) - at(i, 2)) * 0.5f64.sqrt()
                    } else {
                        at(i, 0)
                    }
                };
                h.1.push(of(i));
                h.2.push(of(i + 1));
            }
        }
        Ok(v)
    }
}

impl Seen {
    /// The delay through it at the lowest frequency, ps.
    pub fn delay(&self) -> f64 {
        match (self.f.first(), self.on.first()) {
            (Some(f), Some(s)) => -s.arg() / std::f64::consts::TAU / f * 1e3,
            _ => 0.0,
        }
    }

    /// The first frequency at which `db` of a curve is past `level`: under
    /// it (`fall`) or over it.
    pub fn past(&self, c: &[c64], level: f64, fall: bool) -> Option<f64> {
        let d: Vec<f64> = c
            .iter()
            .map(|s| 20.0 * s.norm().max(1e-9).log10())
            .collect();
        let out = |v: f64| if fall { v < level } else { v > level };
        let k = d.iter().position(|v| out(*v))?;
        if k == 0 {
            return self.f.first().copied();
        }
        let t = (level - d[k - 1]) / (d[k] - d[k - 1]);
        Some(self.f[k - 1] + t * (self.f[k] - self.f[k - 1]))
    }

    /// The contact or pair looked at as a two-port, against `z` ohms (50,
    /// or a pair's 100).
    pub fn touchstone(&self, z: f64) -> String {
        let mut t = format!("! Connector, from Trace\n# GHz S RI R {z}\n");
        for k in 0..self.f.len() {
            let (a, b, c) = (self.back[k], self.on[k], self.back2[k]);
            t += &format!("{:.6}", self.f[k]);
            for s in [a, b, b, c] {
                t += &format!(" {:.7} {:.7}", s.re, s.im);
            }
            t.push('\n');
        }
        t
    }

    pub fn csv(&self) -> String {
        let db = |s: &c64| 20.0 * s.norm().max(1e-9).log10();
        let mut t = "GHz,S11 dB,S21 dB,S21 deg".to_string();
        for h in &self.heard {
            t += &format!(",{0} near dB,{0} far dB", h.0);
        }
        t.push('\n');
        for k in 0..self.f.len() {
            let on = &self.on[k];
            t += &format!(
                "{:.4},{:.3},{:.3},{:.2}",
                self.f[k],
                db(&self.back[k]),
                db(on),
                on.arg().to_degrees()
            );
            for h in &self.heard {
                t += &format!(",{:.2},{:.2}", db(&h.1[k]), db(&h.2[k]));
            }
            t.push('\n');
        }
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_of_contacts() {
        let c = PinField::default();
        assert_eq!(
            c.map,
            vec![
                vec!['G', 'S', 'G'],
                vec!['S', 'G', 'S'],
                vec!['G', 'D', 'G'],
                vec!['S', 'G', 'S']
            ]
        );
        let p = c.ports();
        assert_eq!((p.len(), c.name(&p[0])), (12, "SEAM8_C16".into()));
        let m = c.model().unwrap();
        assert!(crate::fem3d::path_breaks(&m, &c.mesh(&m, 20.0)).is_empty());
    }

    /// The FMC+ connector: every contact joins its two boards and touches no
    /// other.
    #[test]
    fn a_searay() {
        let map = |t: &str| t.split('/').map(|r| r.chars().collect()).collect();
        let c = PinField::searay(map("SGGS/GPNG/SGGS/GSSG"));
        let m = c.model().unwrap();
        let mesh = c.mesh(&m, 20.0);
        assert!(crate::fem3d::path_breaks(&m, &mesh).is_empty());
        assert_eq!(
            (m.lumped.len(), c.name(&c.ports()[0])),
            (16, "SEAM_B15".into())
        );
        // No metal of two nets in the same place.
        let metal: Vec<_> = (m.solids.iter())
            .filter_map(|s| match (&s.shape, &s.fill) {
                (Shape::Box { lo, hi }, Fill::Pec { net }) => Some((*lo, *hi, *net)),
                _ => None,
            })
            .collect();
        for (i, a) in metal.iter().enumerate() {
            for b in &metal[..i] {
                let over = (0..3).all(|k| a.0[k] < b.1[k] + 1e-6 && b.0[k] < a.1[k] + 1e-6);
                assert!(!over || a.2 == b.2, "{a:?} {b:?}");
            }
        }
        assert!(PinField { stack: 7.0, ..c }.check().is_err());
    }

    /// The whole of a SEAM8-20: its own names, bodies as long as the print's,
    /// ports on the nearest and 50 Ω on the rest.
    #[test]
    fn a_whole_connector() {
        let c = PinField {
            map: PinField::pattern("se", 8, 20).unwrap(),
            whole: 1.0,
            ..PinField::default()
        };
        let p = c.ports();
        assert_eq!(p.len(), 160);
        let mut names: Vec<_> = p.iter().map(|p| c.name(p)).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 160);
        assert!(names.contains(&"SEAF8_H20".to_string()));
        let s = c.script(10.0, 6, "whole").unwrap();
        let n = |t: &str| s.lines().filter(|l| l.starts_with(t)).count();
        assert_eq!(n("step(\"LumpedRLC "), 148);
        assert!(s.contains("10.92mm"));
        assert!(s.contains("whole.s%dp\" % 12"));
    }

    /// Half the field says what all of it does, and a contact is a line of
    /// about 60 ps (the maker measured 62).
    #[test]
    fn half_is_as_good_as_the_whole() {
        let run = |half: f64| {
            let c = PinField {
                map: PinField::pattern("se", 4, 3).unwrap(),
                half,
                ..PinField::default()
            };
            let m = c.model().unwrap();
            let s = Setup {
                order: 1,
                f_adapt: 1.0,
                sweep: vec![1.0],
                ..c.setup(&m, 10.0, 1)
            };
            c.seen(&crate::fem3d::solve(&m, &s, |_| true).unwrap())
                .unwrap()
        };
        let (a, b) = (run(0.0), run(1.0));
        assert!((a.on[0] - b.on[0]).norm() < 0.02, "{:?} {:?}", a.on, b.on);
        assert!(
            (a.back[0] - b.back[0]).norm() < 0.03,
            "{:?} {:?}",
            a.back,
            b.back
        );
        // One neighbour off the cut, heard the same in both.
        let b17 = |v: &Seen| v.heard.iter().find(|h| h.0 == "B17").unwrap().1[0].norm();
        assert!(
            (b17(&a) / b17(&b) - 1.0).abs() < 0.1,
            "{} {}",
            b17(&a),
            b17(&b)
        );
        assert!((50.0..90.0).contains(&a.delay()), "{}", a.delay());
    }
}
