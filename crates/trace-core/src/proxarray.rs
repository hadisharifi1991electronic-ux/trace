//! Four proximity-coupled patches in a 2 x 2 square with their combiner, on
//! the same boards (`trace fem antenna patch_proximity_2x2`): the lines run
//! on the layer under the patches and end in one 50 ohm line at the board's
//! lower edge.
//!
//! The lower pair is the upper one mirrored, fed from above, so that no two
//! lines cross; that turns its field over, and half a wavelength more line
//! turns it back. Left and right are mirror images: with `half` 1 only
//! x > 0 is solved, its middle a magnetic wall.
//!
//! From the patches: an arm up and one down from the junction (`cx`, `yt`),
//! a bar inwards in two widths, the middle junction, the line down to the
//! edge in two widths. Axes: x across, y up the board, the ground at z = 0.
//! Dimensions are mm; copper is a perfect, zero-thickness sheet.

use crate::fem3d::{Fill, Lumped, Model, Shape, Sheet, Solid, Wall};
use crate::{Board, LayerKind, LayerRef, Length, Pad, Point, Polygon, StackLayer};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;

macro_rules! dims {
    ($($(#[$m:meta])* $k:ident = $v:expr,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct ProxArray { $($(#[$m])* pub $k: f64,)* }

        /// At 4 GHz, on three 1.524 mm RO4350B boards and two bond films.
        impl Default for ProxArray {
            fn default() -> Self { ProxArray { $($k: $v,)* } }
        }

        impl ProxArray {
            pub const KEYS: &'static [&'static str] = &[$(stringify!($k),)*];

            pub fn get(&self, key: &str) -> Option<f64> {
                match key { $(stringify!($k) => Some(self.$k),)* _ => None }
            }

            pub fn set(&mut self, key: &str, v: f64) -> bool {
                match key { $(stringify!($k) => self.$k = v,)* _ => return false }
                true
            }
        }
    };
}

dims! {
    er = 3.66,
    tand = 0.0037,
    /// Board under the lines, and over them.
    h1 = 1.524,
    h2 = 3.25,
    /// Patch: length (y), width (x).
    l = 15.8,
    w = 23.3,
    /// The arm's end under the patch; its stub: length from the arm's
    /// middle, width, middle's distance from the patch's edge.
    ov = 4.8,
    ls = 8.6,
    ws = 1.6,
    sd = 6.4,
    /// Patch to patch, middles, across and along.
    px = 52.0,
    py = 52.0,
    /// The side junctions' and the bar's y. Half the two arms' difference.
    yt = 9.5,
    /// The arms' width.
    wa = 3.1,
    /// The bar: width and length from the junction; width of the rest.
    w1 = 5.0,
    l1 = 11.35,
    w2 = 1.7,
    /// The line down: width and length from the middle; width of the rest.
    w3 = 6.9,
    l3 = 5.9,
    wf = 3.1,
    /// Two matching sections in that line: start from the upper boards'
    /// edge, length (0: none), width.
    d4 = 15.0,
    l4 = 8.4,
    w4 = 1.6,
    d5 = 36.4,
    l5 = 5.6,
    w5 = 5.9,
    /// Board past the patches; the lines' board past the upper ones, for a
    /// connector.
    margin = 15.0,
    cut = 0.0,
    air = 25.0,
    /// 1: only x > 0 (its port reads 100 ohm for 50).
    half = 1.0,
    /// 0: no combiner, a port at `pa` from each patch's edge instead, to
    /// design it by. 2: the combiner by itself, ports at the same places on
    /// its arms, no patches or stubs.
    feed = 1.0,
    pa = 9.0,
}

type Rect = [f64; 4];

impl ProxArray {
    /// Scaled from 4 GHz, boards and all.
    pub fn for_freq(f_ghz: f64) -> ProxArray {
        let mut a = ProxArray::default();
        let k = 4.0 / f_ghz;
        for key in Self::KEYS {
            if !matches!(*key, "er" | "tand" | "half" | "feed") {
                let v = a.get(key).unwrap_or(0.0);
                a.set(key, (v * k * 1000.0).round() / 1000.0);
            }
        }
        a
    }

    pub fn describe(&self) -> String {
        let all: Vec<String> = (Self::KEYS.iter())
            .filter_map(|k| Some(format!("{k}={}", self.get(k)?)))
            .collect();
        all.join(" ")
    }

    /// The upper patch's lower edge.
    fn edge(&self) -> f64 {
        (self.py - self.l) / 2.0
    }

    /// The lower board's outline: half its width, its two ends, and where
    /// the upper boards begin.
    pub fn outline(&self) -> [f64; 4] {
        let y = self.py / 2.0 + self.l / 2.0 + self.margin;
        [
            self.px / 2.0 + self.w / 2.0 + self.margin,
            -y - self.cut.max(0.0),
            y,
            -y,
        ]
    }

    /// The line's matching sections: two ends (y) and the width.
    fn sections(&self) -> Vec<(f64, f64, f64)> {
        let y = self.outline()[3];
        [(self.d4, self.l4, self.w4), (self.d5, self.l5, self.w5)]
            .into_iter()
            .filter(|q| q.1 > 0.0)
            .map(|(d, l, w)| (y + d, y + d + l, w))
            .collect()
    }

    /// The patches and the lines at x > 0 (those from x = 0 are half of
    /// one across the middle).
    pub fn copper(&self) -> (Vec<Rect>, Vec<Rect>) {
        let s = self;
        let (cx, e) = (s.px / 2.0, s.edge());
        let alone = s.feed > 1.5;
        let patches: Vec<Rect> = if alone {
            Vec::new()
        } else {
            [e, -e - s.l]
                .map(|y| [cx - s.w / 2.0, y, cx + s.w / 2.0, y + s.l])
                .to_vec()
        };
        let a = s.wa / 2.0;
        let mut lines = Vec::new();
        if s.feed > 0.5 {
            let (lo, hi) = (s.yt - s.w1 / 2.0, s.yt + s.w1 / 2.0);
            // Both arms from the bar's edges, and the bar across them.
            let end = if alone { e - s.pa } else { e + s.ov };
            lines.push([cx - a, hi, cx + a, end]);
            lines.push([cx - a, -end, cx + a, lo]);
            let x1 = cx - s.l1;
            lines.push([x1, lo, cx + a, hi]);
            lines.push([0.0, s.yt - s.w2 / 2.0, x1, s.yt + s.w2 / 2.0]);
            let y3 = s.yt - s.w2 / 2.0;
            lines.push([0.0, y3 - s.l3, s.w3 / 2.0, y3]);
            let mut y = s.outline()[1];
            for (a, b, w) in s.sections() {
                lines.push([0.0, y, s.wf / 2.0, a]);
                lines.push([0.0, a, w / 2.0, b]);
                y = b;
            }
            lines.push([0.0, y, s.wf / 2.0, y3 - s.l3]);
        } else {
            lines.push([cx - a, e - s.pa, cx + a, e + s.ov]);
            lines.push([cx - a, -e - s.ov, cx + a, -e + s.pa]);
        }
        if s.ls > a && s.ws > 0.0 && !alone {
            for y in [e - s.sd, s.sd - e] {
                lines.push([cx + a, y - s.ws / 2.0, cx + s.ls, y + s.ws / 2.0]);
            }
        }
        (patches, lines)
    }

    pub fn check(&self) -> Result<(), String> {
        let s = self;
        let bad = |t: &str| Err(format!("patch_proximity_2x2: {t}"));
        let sizes = [
            s.h1, s.h2, s.l, s.w, s.wa, s.w1, s.w2, s.w3, s.wf, s.l1, s.l3,
        ];
        if sizes.iter().any(|v| *v <= 0.0) {
            return bad("sizes must be above 0");
        }
        if s.px <= s.w + 0.5 || s.py <= s.l + 0.5 {
            return bad("the patches touch (px, py)");
        }
        if s.ov <= 0.0 || s.ov >= s.l {
            return bad("the arms must end under the patches (ov)");
        }
        if s.px / 2.0 + s.ls >= s.outline()[0] {
            return bad("the stubs run off the board (ls, margin)");
        }
        let stub = s.sd + s.ws / 2.0;
        if s.feed > 0.5 {
            // (The stub leaves the arm on the other side than the bar: they
            // may meet it at one height.)
            let past = if s.feed > 1.5 { s.pa } else { 1.0 };
            if s.edge() - s.yt - s.w1 / 2.0 < past {
                return bad("no room between the bar and the upper patch (py, yt, w1)");
            }
            if s.l1 > s.px / 2.0 - s.w2 / 2.0 - 0.5 {
                return bad("the bar's first length passes the middle (l1, px)");
            }
            let mut y = s.outline()[1];
            for (a, b, w) in s.sections() {
                if a <= y || w <= 0.0 {
                    return bad("the line's sections overlap or leave it (d4, l4, d5, l5)");
                }
                y = b;
            }
            if y >= s.yt - s.w2 / 2.0 - s.l3 {
                return bad("the line's sections reach the combiner (d4, l4, d5, l5)");
            }
            // The wide bar and the wide line down must not meet.
            if s.px / 2.0 - s.l1 < s.w3 / 2.0 + 0.3 {
                return bad("the bar's wide part reaches the line down (l1, w3)");
            }
        } else if s.pa <= stub || s.pa >= s.edge() {
            return bad("the ports stand on the stubs or past the middle (pa)");
        }
        Ok(())
    }

    /// The whole array as a board to be made: patches on top, the lines
    /// inside, ground below. With `cut` the upper boards end that far
    /// short of the lower one, a zone without the upper layers, where an
    /// edge SMA (Amphenol 132289, its body from the maker's drawing) sits
    /// on the lines.
    pub fn board(&self) -> Result<Board, String> {
        self.check()?;
        let s = self;
        if s.feed != 1.0 {
            return Err("patch_proximity_2x2: only the array with its combiner is a board".into());
        }
        let mm = Length::from_mm;
        let pt = |x: f64, y: f64| Point { x: mm(x), y: mm(y) };
        let quad = |r: Rect| {
            vec![
                pt(r[0], r[1]),
                pt(r[2], r[1]),
                pt(r[2], r[3]),
                pt(r[0], r[3]),
            ]
        };
        let layer = |name: &str, kind, t: f64| StackLayer {
            name: name.into(),
            altium_id: None,
            kind,
            thickness: mm(t),
            dielectric_constant: None,
            loss_tangent: None,
            roughness_um: None,
            material: None,
            spec_ghz: None,
            etch_factor: None,
        };
        let known = (s.er - 3.66).abs() < 0.03;
        let sheet = |name: String, t: f64, film: bool| StackLayer {
            dielectric_constant: Some(if film && known { 3.52 } else { s.er }),
            loss_tangent: Some(if film && known { 0.004 } else { s.tand }),
            material: Some(
                match (known, film) {
                    (true, false) => "RO4350B",
                    (true, true) => "RO4450F",
                    (false, false) => "Laminate",
                    (false, true) => "Bond film",
                }
                .into(),
            ),
            ..layer(&name, LayerKind::Dielectric, t)
        };
        const CU: f64 = 0.035;
        let mut st = vec![layer("Patches", LayerKind::Copper, CU)];
        // Over the lines: as many boards as the lower one fits, a film
        // under each.
        let n = (s.h2 / s.h1 + 1e-6).floor().max(1.0);
        let board = if s.h2 < s.h1 { s.h2 } else { s.h1 };
        let film = (s.h2 - n * board) / n;
        for i in 1..=n as usize {
            st.push(sheet(format!("Core {i}"), board, false));
            if film > 0.005 {
                st.push(sheet(format!("Bond film {i}"), film, true));
            }
        }
        st.push(layer("Lines", LayerKind::Copper, CU));
        st.push(sheet(format!("Core {}", n as usize + 1), s.h1, false));
        st.push(layer("Ground", LayerKind::Copper, CU));
        let lower: Vec<String> = st[st.len() - 3..].iter().map(|l| l.name.clone()).collect();

        let mut b = Board::default();
        b.stackup.layers = st;
        let [x, y0, y1, over] = s.outline();
        b.geometry.outline = quad([-x, y0, x, y1]);
        for name in ["GND", "RF", "PATCH1", "PATCH2", "PATCH3", "PATCH4"] {
            b.nets.push(crate::Net {
                name: name.into(),
                ..Default::default()
            });
        }
        let copper = |layer: LayerRef, net: Option<u32>, outline, holes| Polygon {
            layer,
            net,
            outline,
            holes,
            pour: None,
            component: None,
            teardrop: false,
        };
        let g = &mut b.geometry;
        let (patches, lines) = s.copper();
        let both = |r: &Rect| {
            if r[0] == 0.0 {
                vec![[-r[2], r[1], r[2], r[3]]]
            } else {
                vec![*r, [-r[2], r[1], -r[0], r[3]]]
            }
        };
        for (i, r) in patches.iter().flat_map(both).enumerate() {
            let net = Some(2 + i as u32);
            g.polygons
                .push(copper(LayerRef::Copper(0), net, quad(r), vec![]));
        }
        // The lines as one piece of copper.
        let parts: Vec<Vec<[f64; 2]>> = (lines.iter().flat_map(both))
            .map(|r| vec![[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]])
            .collect();
        let none: Vec<Vec<[f64; 2]>> = Vec::new();
        for shape in parts.overlay(&none, OverlayRule::Union, FillRule::NonZero) {
            let mut rings = shape
                .iter()
                .map(|r| r.iter().map(|p| pt(p[0], p[1])).collect::<Vec<_>>());
            let outline = rings.next().unwrap_or_default();
            let holes = rings.collect();
            g.polygons
                .push(copper(LayerRef::Copper(1), Some(1), outline, holes));
        }
        let all = [-x, y0, x, y1];
        g.polygons
            .push(copper(LayerRef::Copper(2), Some(0), quad(all), vec![]));
        // No solder mask on either side.
        let top = [-x, over, x, y1];
        g.areas
            .push(copper(LayerRef::Other(37), None, quad(top), vec![]));
        g.areas
            .push(copper(LayerRef::Other(38), None, quad(all), vec![]));
        if s.cut > 0.0 {
            b.zones.push(crate::flex::Zone {
                name: "Connector step".into(),
                outline: quad([-x, y0, x, over]),
                layers: lower,
                ..Default::default()
            });
        }
        if s.cut >= 6.0 {
            s.connector(&mut b, y0);
        }
        crate::connectivity::analyse(&mut b);
        b.rules = crate::rules::filled(&b);
        Ok(b)
    }

    /// The edge SMA at x = 0 on the lower edge `y0`: pads and body.
    fn connector(&self, b: &mut Board, y0: f64) {
        let mm = Length::from_mm;
        let pt = |x: f64, y: f64| Point { x: mm(x), y: mm(y) };
        let g = &mut b.geometry;
        let mut pad = |name: &str, net, x: f64, w: f64, l: f64| {
            g.pads.push(Pad {
                layer: LayerRef::Copper(1),
                net: Some(net),
                component: Some(0),
                name: name.into(),
                at: pt(x, y0 + l / 2.0),
                size_x: mm(w),
                size_y: mm(l),
                hole: Length(0),
                shape: crate::PadShape::Rect,
                rotation_deg: 0.0,
                outline: vec![],
                stack: vec![],
                fab: Default::default(),
            })
        };
        pad("1", 1, 0.0, self.wf, 4.6);
        pad("2", 0, -5.25, 3.5, 5.1);
        pad("3", 0, 5.25, 3.5, 5.1);
        for x in [-6.0, 6.0] {
            for y in [0.8, 2.0, 3.2, 4.4] {
                g.vias.push(crate::Via {
                    net: Some(0),
                    from_layer: 1,
                    to_layer: 2,
                    at: pt(x, y0 + y),
                    diameter: mm(0.8),
                    hole: mm(0.4),
                    rings: vec![],
                    fab: Default::default(),
                });
            }
        }
        b.components.push(crate::Component {
            designator: "J1".into(),
            footprint: "SMA_EDGE_132289".into(),
            library_ref: Some("132289".into()),
            x: mm(0.0),
            y: mm(y0),
            rotation_deg: 0.0,
            side: crate::Side::Top,
            sheet: None,
            params: [
                ("Manufacturer", "Amphenol RF"),
                ("Part Number", "132289"),
                ("Description", "SMA jack, board edge, 50 ohm"),
            ]
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .into(),
            locked: false,
        });
        // The body fits a board near 1.57 mm.
        if !(1.4..=1.7).contains(&self.h1) {
            return;
        }
        let mut raise = |r: Rect, lo: f64, hi: f64| {
            let mil = |v: f64| v / 0.0254;
            let outline = [[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]];
            g.bodies.push(crate::Body3d {
                component: Some(0),
                model: u32::MAX,
                at: pt(0.0, y0),
                rotation_deg: 0.0,
                model_rotation_deg: [0.0; 3],
                standoff: Length(0),
                bottom: false,
                opacity: 1.0,
                extruded: Some(crate::Extrusion {
                    outline: outline.map(|p| p.map(mil)).to_vec(),
                    lo: mm(lo),
                    hi: mm(hi),
                    color: [212, 175, 85],
                }),
            });
        };
        // Heights from the lines' copper; the pin lies on it.
        let (zc, f, t) = (0.38, 4.76, 1.65);
        raise([-f, -t, f, 0.0], zc - f, zc + f);
        raise([-zc, 0.0, zc, 4.6], 0.0, 2.0 * zc);
        for x in [-4.25, 4.25] {
            let (a, b) = (x - 0.51, x + 0.51);
            raise([a, 0.0, b, 4.75], 0.0, 1.02);
            raise([a, 0.0, b, 4.75], -1.73 - 1.02, -1.73);
        }
        // The round barrel in level slices.
        let (r, n) = (3.175, 14);
        for i in 0..n {
            let z = |i: usize| -r * (std::f64::consts::PI * i as f64 / n as f64).cos();
            let (lo, hi) = (z(i), z(i + 1));
            let m = (lo + hi) / 2.0;
            let w = (r * r - m * m).sqrt();
            raise([-w, -t - 9.7, w, -t], zc + lo, zc + hi);
        }
    }

    pub fn model(&self) -> Result<Model, String> {
        self.check()?;
        let s = self;
        let m = |v: f64| v * 1e-3;
        let half = s.half > 0.5;
        let [bx, y0, y1, over] = s.outline();
        let left = if half { 0.0 } else { -bx };
        let top = s.h1 + s.h2;
        let slab = |ya: f64, za: f64, zb: f64| Solid {
            shape: Shape::Box {
                lo: [left, ya, za].map(m),
                hi: [bx, y1, zb].map(m),
            },
            fill: Fill::Dielectric {
                er: s.er,
                tand: s.tand,
            },
        };
        let sheet = |z: f64, r: Rect, net| Sheet {
            axis: 2,
            at: m(z),
            poly: [[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]]
                .iter()
                .map(|p| p.map(m))
                .collect(),
            holes: Vec::new(),
            disc: None,
            net,
        };
        // Each rectangle, with its mirror image where all is solved.
        let both = |r: Rect| -> Vec<Rect> {
            if half {
                vec![r]
            } else if r[0] == 0.0 {
                vec![[-r[2], r[1], r[2], r[3]]]
            } else {
                vec![r, [-r[2], r[1], -r[0], r[3]]]
            }
        };
        let (patches, lines) = s.copper();
        let mut sheets = vec![sheet(0.0, [left, y0, bx, y1], 0)];
        let mut net = 2;
        for r in patches.into_iter().flat_map(both) {
            sheets.push(sheet(top, r, net));
            net += 1;
        }
        // Without the combiner each arm is a net of its own.
        for r in lines.into_iter().flat_map(both) {
            let n = if s.feed > 0.5 {
                1
            } else {
                let side = (r[0] < 0.0) as u32 * 2 + (r[1] + r[3] < 0.0) as u32;
                net + side
            };
            sheets.push(sheet(s.h1, r, n));
        }
        let port = |name: String, y: f64, x0: f64, x1: f64, r: f64| Lumped {
            name,
            axis: 1,
            z: m(y),
            lo: [m(x0), 0.0],
            hi: [m(x1), m(s.h1)],
            dir: 1,
            r,
        };
        let mut lumped = Vec::new();
        if s.feed > 0.5 {
            let (x0, r) = if half {
                (0.0, 100.0)
            } else {
                (-s.wf / 2.0, 50.0)
            };
            lumped.push(port("P1".into(), y0, x0, s.wf / 2.0, r));
        }
        if s.feed < 0.5 || s.feed > 1.5 {
            let (cx, a, y) = (s.px / 2.0, s.wa / 2.0, s.edge() - s.pa);
            for sx in if half { vec![1.0] } else { vec![1.0, -1.0] } {
                for y in [y, -y] {
                    let name = format!("P{}", lumped.len() + 1);
                    lumped.push(port(name, y, sx * cx - a, sx * cx + a, 50.0));
                }
            }
        }
        let a = s.air;
        let mut walls = [Wall::Radiation; 6];
        if half {
            walls[0] = Wall::Magnetic;
        }
        Ok(Model {
            spec_ghz: None,
            lo: [if half { 0.0 } else { m(left - a) }, m(y0 - a), m(-a)],
            hi: [m(bx + a), m(y1 + a), m(top + a)],
            walls,
            er: 1.0,
            solids: vec![slab(y0, 0.0, s.h1), slab(over, s.h1, top)],
            sheets,
            ports: Vec::new(),
            copper: None,
            lumped,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_patches_and_their_combiner() {
        let a = ProxArray::default();
        let h = a.model().unwrap();
        assert_eq!((h.sheets.len(), h.lumped.len()), (15, 1));
        assert_eq!((h.walls[0], h.lumped[0].r), (Wall::Magnetic, 100.0));
        let all = ProxArray { half: 0.0, ..a }.model().unwrap();
        // The bar's middle and the line down (six pieces) are one strip
        // each; all else is there twice.
        assert_eq!(all.sheets.len(), 1 + 2 * 14 - 7);
        assert_eq!(all.lumped[0].r, 50.0);
        // Each strip of the combiner touches another.
        let (_, lines) = a.copper();
        for (i, r) in lines.iter().enumerate() {
            let on = |q: &[f64; 4]| {
                r[0] <= q[2] + 1e-9
                    && q[0] <= r[2] + 1e-9
                    && r[1] <= q[3] + 1e-9
                    && q[1] <= r[3] + 1e-9
            };
            assert!((0..lines.len()).any(|j| j != i && on(&lines[j])), "{r:?}");
        }
        // The arms differ by twice the junction's height.
        let e = a.edge();
        assert!(((e + a.yt) - (e - a.yt) - 2.0 * a.yt).abs() < 1e-9);
        let comb = ProxArray {
            feed: 2.0,
            pa: 4.0,
            ..a
        }
        .model()
        .unwrap();
        assert_eq!((comb.sheets.len(), comb.lumped.len()), (11, 3));
        let four = ProxArray {
            half: 0.0,
            feed: 0.0,
            ..a
        };
        assert_eq!(four.model().unwrap().lumped.len(), 4);
        assert!(ProxArray { yt: 16.0, ..a }.model().is_err());
        assert!(ProxArray { px: 20.0, ..a }.model().is_err());
        assert!(ProxArray { d5: 20.0, ..a }.model().is_err());
        assert!(ProxArray { l5: 16.0, ..a }.model().is_err());
        let f = ProxArray::for_freq(8.0);
        assert!((f.l - a.l / 2.0).abs() < 1e-9 && f.er == a.er && f.half == 1.0);
    }

    #[test]
    fn the_array_as_a_board() {
        let a = ProxArray {
            cut: 8.0,
            ..ProxArray::default()
        };
        let b = a.board().unwrap();
        let cu: Vec<&str> = (b.stackup.copper_layers())
            .map(|l| l.name.as_str())
            .collect();
        assert_eq!(cu, ["Patches", "Lines", "Ground"]);
        // Over the lines as thick as solved.
        let up: f64 = b.stackup.layers[1..5]
            .iter()
            .map(|l| l.thickness.mm())
            .sum();
        assert!((up - 3.25).abs() < 1e-3);
        let on = |l| (b.geometry.polygons.iter()).filter(move |p| p.layer == LayerRef::Copper(l));
        assert_eq!((on(0).count(), on(1).count(), on(2).count()), (4, 1, 1));
        // The parts of the board keep to their side of the step, also with
        // an outline rounded as the 3D view's.
        let out: Vec<[f64; 2]> = (b.geometry.outline.iter())
            .map(|q| [q.x.mil() as f32 as f64, q.y.mil() as f32 as f64])
            .collect();
        let st = crate::flex::steps(&b, &out, &[]);
        assert_eq!(
            st.iter().map(|s| s.rings[0].len()).collect::<Vec<_>>(),
            [4, 4]
        );
        // The connector stands in the step, and its nets are joined.
        let mil = |p: Point| [p.x.mil(), p.y.mil()];
        assert!((b.geometry.pads.iter()).all(|p| crate::flex::zone_at(&b, mil(p.at)) == Some(0)));
        assert!(b.nets[..2].iter().all(|n| n.is_complete()));
        let v = crate::drc::check(&b, 100);
        assert!(
            v.iter().all(|v| v.kind == crate::drc::Kind::BoardEdge),
            "{v:?}"
        );
        // Without the step: no zone and no connector.
        let b = ProxArray::default().board().unwrap();
        assert!(b.zones.is_empty() && b.components.is_empty());
    }
}
