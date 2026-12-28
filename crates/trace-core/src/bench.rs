//! Benchmarks for the 3D FEM against another solver (HFSS, openEMS): small,
//! well-known structures, each with its own sweep, that Trace solves and
//! also writes as an HFSS script, so the two S-parameter files can be laid
//! side by side (`trace bench`, `trace compare`).
//!
//! - `msline`: a plain 50 ohm microstrip (reflection floor, delay, loss).
//! - `stub`: an open quarter-wave stub on a microstrip, a notch near 4.8 GHz
//!   (resonance frequency and depth).
//! - `iris`: WR-90 with an inductive iris (a waveguide discontinuity, the
//!   textbook HFSS check).
//! - `via`: a microstrip on top to a stripline below through a via, with
//!   two return vias (a layer change).
//! - `crossover`: the X2AS-class crossover (castellation launch).
//!
//! All are lossless conductors, so the comparison is of the fields, not of
//! two loss models.

use crate::crossover::Crossover;
use crate::fem3d::{self, Fill, LineKind, Mode, Model, Port, Setup, Shape, Sheet, Solid, Wall};

const MM: f64 = 1e-3;

/// One benchmark: a model and the sweep both solvers run.
pub struct Case {
    pub name: &'static str,
    pub about: &'static str,
    pub model: Model,
    pub setup: Setup,
}

/// Evenly spaced frequencies, GHz.
fn sweep(lo: f64, hi: f64, n: usize) -> Vec<f64> {
    (0..n)
        .map(|i| lo + (hi - lo) * i as f64 / (n - 1).max(1) as f64)
        .collect()
}

fn setup(f_adapt: f64, sw: Vec<f64>, z_ref: Option<f64>) -> Setup {
    Setup {
        f_adapt,
        sweep: sw,
        z_ref,
        ..Setup::default()
    }
}

fn dbox(lo: [f64; 3], hi: [f64; 3], er: f64, tand: f64) -> Solid {
    Solid {
        shape: Shape::Box {
            lo: lo.map(|v| v * MM),
            hi: hi.map(|v| v * MM),
        },
        fill: Fill::Dielectric { er, tand },
    }
}

fn pec_box(lo: [f64; 3], hi: [f64; 3]) -> Solid {
    Solid {
        shape: Shape::Box {
            lo: lo.map(|v| v * MM),
            hi: hi.map(|v| v * MM),
        },
        fill: Fill::Pec { net: 0 },
    }
}

fn via(x: f64, y: f64, r: f64, z0: f64, z1: f64, net: u32) -> Solid {
    Solid {
        shape: Shape::Cyl {
            axis: 2,
            c: [x * MM, y * MM],
            r: r * MM,
            lo: z0 * MM,
            hi: z1 * MM,
        },
        fill: Fill::Pec { net },
    }
}

/// A rectangle of copper in the plane z, mm.
fn rect(z: f64, x0: f64, y0: f64, x1: f64, y1: f64, net: u32) -> Sheet {
    Sheet {
        axis: 2,
        at: z * MM,
        poly: vec![
            [x0 * MM, y0 * MM],
            [x1 * MM, y0 * MM],
            [x1 * MM, y1 * MM],
            [x0 * MM, y1 * MM],
        ],
        holes: Vec::new(),
        disc: None,
        net,
    }
}

fn disc(z: f64, x: f64, y: f64, r: f64, net: u32) -> Sheet {
    Sheet {
        axis: 2,
        at: z * MM,
        poly: Vec::new(),
        holes: Vec::new(),
        disc: Some(([x * MM, y * MM], r * MM)),
        net,
    }
}

/// Wave ports on both x faces of a box `ymax` by z0..z1 (mm), one signal.
fn x_ports(ymax: f64, z0: f64, z1: f64) -> Vec<Port> {
    ["P1", "P2"]
        .iter()
        .enumerate()
        .map(|(i, n)| Port {
            name: (*n).into(),
            axis: 0,
            high: i == 1,
            lo: [0.0, z0 * MM],
            hi: [ymax * MM, z1 * MM],
            mode: Mode::Tem { signal: 1 },
            deembed: 0.0,
            passive: false,
        })
        .collect()
}

/// The open-stub notch filter: RO4003C-like 0.508 mm, 50 ohm line (1.1
/// mm) 20 mm long, an open stub 8.6 mm long from its middle.
fn stub() -> Model {
    let (h, er, tand, w, len, ls) = (0.508, 3.55, 0.0027, 1.1, 20.0, 8.6);
    let yc = 4.0;
    let ymax = yc + w / 2.0 + ls + 4.0;
    let top = 3.0;
    let xs = len / 2.0;
    Model {
        spec_ghz: None,
        lo: [0.0, 0.0, -h * MM],
        hi: [len * MM, ymax * MM, top * MM],
        walls: [Wall::Pec; 6],
        er: 1.0,
        solids: vec![dbox([0.0, 0.0, -h], [len, ymax, 0.0], er, tand)],
        sheets: vec![
            rect(0.0, 0.0, yc - w / 2.0, len, yc + w / 2.0, 1),
            // The stub, from the line's centre so the two overlap.
            rect(0.0, xs - w / 2.0, yc, xs + w / 2.0, yc + w / 2.0 + ls, 1),
        ],
        ports: x_ports(ymax, -h, top),
        copper: None,
        lumped: Vec::new(),
    }
}

/// WR-90, 30 mm long, with an inductive iris (0.5 mm thick, 10 mm wide
/// window, full height) in the middle.
fn iris() -> Model {
    let (a, b, len, t, win) = (22.86, 10.16, 30.0, 0.5, 10.0);
    let mut m = fem3d::waveguide(a, b, len, None);
    let z0 = len / 2.0 - t / 2.0;
    m.solids
        .push(pec_box([0.0, 0.0, z0], [(a - win) / 2.0, b, z0 + t]));
    m.solids
        .push(pec_box([(a + win) / 2.0, 0.0, z0], [a, b, z0 + t]));
    m
}

/// A layer change: a 50 ohm microstrip on top (0.62 mm on 0.3 mm) down a
/// via (0.3 mm drill, 0.6 mm pads, 1.1 mm antipad) to a 50 ohm stripline
/// (0.29 mm between ground at the bottom and a plane 0.6 mm up), with two
/// return vias beside it. Er 3.66 throughout.
fn via_case() -> Model {
    let er = 3.66;
    let (z_strip, z_plane, z_top, air) = (0.3, 0.6, 0.9, 2.0);
    let (len, ymax) = (8.0, 6.0);
    let (xv, yc) = (len / 2.0, ymax / 2.0);
    let (w_top, w_strip) = (0.62, 0.29);
    let mut plane = rect(z_plane, 0.0, 0.0, len, ymax, 0);
    plane.holes = vec![([xv * MM, yc * MM], [xv * MM, yc * MM], 0.55 * MM)];
    Model {
        spec_ghz: None,
        lo: [0.0; 3],
        hi: [len * MM, ymax * MM, (z_top + air) * MM],
        walls: [Wall::Pec; 6],
        er: 1.0,
        solids: vec![
            dbox([0.0, 0.0, 0.0], [len, ymax, z_top], er, 0.0),
            via(xv, yc, 0.15, z_strip, z_top, 1),
            via(xv, yc - 1.0, 0.15, 0.0, z_plane, 0),
            via(xv, yc + 1.0, 0.15, 0.0, z_plane, 0),
        ],
        sheets: vec![
            rect(z_top, 0.0, yc - w_top / 2.0, xv, yc + w_top / 2.0, 1),
            disc(z_top, xv, yc, 0.3, 1),
            plane,
            disc(z_strip, xv, yc, 0.3, 1),
            rect(z_strip, xv, yc - w_strip / 2.0, len, yc + w_strip / 2.0, 1),
        ],
        ports: x_ports(ymax, 0.0, z_top + air),
        copper: None,
        lumped: Vec::new(),
    }
}

/// A 6-element Yagi-Uda for 165 MHz, from Hadi's HFSS project (Yagi_Uda,
/// HFSS 2016): aluminium rods 7.6 mm in radius on a 2.61 m boom along y; a
/// reflector 0.875 m, the driven element 0.616 m, four directors 0.55 m,
/// spaced as in the project. The driven element is fed at its centre
/// across a 10 mm gap (a 50 ohm lumped port) and sits 30 mm above the boom,
/// insulated from it, as a centre-fed element is mounted; the project fed
/// it at one tip, which leaves the port's voltage nowhere to stand. The
/// air box is the project's radiation cylinder's extent (1 m round the
/// boom), radiation walls all round. Metres in, model in metres.
pub fn yagi() -> Model {
    let r = 0.0076;
    let rod = |axis: usize, c: [f64; 2], lo: f64, hi: f64, net: u32| Solid {
        shape: Shape::Cyl { axis, c, r, lo, hi },
        fill: Fill::Pec { net },
    };
    // Elements lie along x, at height z = 0, crossing the boom (x = 0).
    let el = |y: f64, half: f64| rod(0, [y, 0.0], -half, half, 0);
    let (y_drv, z_drv, gap) = (0.63, 0.03, 0.010);
    let half_drv = 0.6163 / 2.0;
    let solids = vec![
        rod(1, [0.0, 0.0], 0.0, 2.61, 0),
        el(0.2, 0.875 / 2.0),
        el(1.0825, 0.55 / 2.0),
        el(1.535, 0.55 / 2.0),
        el(1.9875, 0.55 / 2.0),
        el(2.4401, 0.55 / 2.0),
        // The driven element's two halves, above the boom.
        rod(0, [y_drv, z_drv], -half_drv, -gap / 2.0, 1),
        rod(0, [y_drv, z_drv], gap / 2.0, half_drv, 2),
    ];
    Model {
        spec_ghz: None,
        lo: [-1.0, -0.1525, -1.0],
        hi: [1.0, 2.8475, 1.0],
        walls: [Wall::Radiation; 6],
        er: 1.0,
        solids,
        sheets: Vec::new(),
        ports: Vec::new(),
        copper: None,
        lumped: vec![fem3d::Lumped {
            film: false,
            name: "Feed".into(),
            axis: 2,
            z: z_drv,
            lo: [-gap / 2.0, y_drv - r],
            hi: [gap / 2.0, y_drv + r],
            dir: 0,
            r: 50.0,
        }],
    }
}

/// The 28 GHz patch from Hadi's HFSS project (Project1, solved): a 4.4 by
/// 3.5 mm patch 1.6 mm over a 10.5 by 12.5 mm ground, fed by a 0.5 mm line
/// to a 50 ohm lumped port standing at the board's edge (x = 10 mm),
/// radiation walls on a 15.5 by 17.7 by 7.5 mm air box. The project's
/// substrate box is vacuum (its FR4 is defined but not assigned), so the
/// patch stands on air, as here. All conductors perfect.
pub fn patch28() -> Model {
    Model {
        spec_ghz: None,
        lo: [-2.75 * MM, -2.85 * MM, -2.95 * MM],
        hi: [12.75 * MM, 14.85 * MM, 4.55 * MM],
        walls: [Wall::Radiation; 6],
        er: 1.0,
        solids: Vec::new(),
        sheets: vec![
            rect(0.0, -0.25, -0.25, 10.25, 12.25, 0),
            rect(1.6, 2.8, 4.25, 7.2, 7.75, 1),
            rect(1.6, 7.2, 6.0, 10.05, 6.5, 1),
        ],
        ports: Vec::new(),
        copper: None,
        lumped: vec![fem3d::Lumped {
            film: false,
            name: "P1".into(),
            axis: 0,
            z: 10.0 * MM,
            // (y, z): the feed's width, from the ground to the feed.
            lo: [6.0 * MM, 0.0],
            hi: [6.5 * MM, 1.6 * MM],
            dir: 1,
            r: 50.0,
        }],
    }
}

/// Buildable 28 GHz patches, from the textbook formulas (untuned starting
/// points): `kind` "pcb" (inset-fed on 0.508 mm RO4350B, a 50 ohm
/// microstrip to a grounded coplanar launch with a via fence at the board's
/// edge, for a 2.92 mm end-launch connector), "probe" (the same patch fed
/// by a coax pin from under the ground), "air" (the patch etched on a 0.2
/// mm RO4003C sheet held 1.4 mm over the ground on four standoffs, probe
/// fed). The pin's port is a lumped port across its clearance hole.
pub fn patch28_built(kind: &str) -> Option<Model> {
    let m = |v: f64| v * MM;
    let (size, air) = (12.0, 3.0);
    let (c0, c1) = (0.0, size);
    let mid = size / 2.0;
    let mut solids = Vec::new();
    let mut sheets = vec![rect(0.0, c0, c0, c1, c1, 0)];
    let mut lumped = Vec::new();
    // Patch on RO4350B (Er 3.66, 0.508 mm): W 3.5, L 2.56 mm.
    let (w, l) = (3.5, 2.56);
    let probe = |solids: &mut Vec<Solid>,
                 sheets: &mut Vec<Sheet>,
                 lumped: &mut Vec<fem3d::Lumped>,
                 x: f64,
                 y: f64,
                 z_top: f64| {
        // Pin up through a hole in the ground; the port across the hole.
        solids.push(via(x, y, 0.13, 0.0, z_top, 1));
        sheets[0].holes.push(([m(x), m(y)], [m(x), m(y)], m(0.45)));
        lumped.push(fem3d::Lumped {
            film: false,
            name: "Probe".into(),
            axis: 2,
            z: 0.0,
            // Pin's centre to past the hole's edge: both ends in metal.
            lo: [m(x), m(y - 0.06)],
            hi: [m(x + 0.55), m(y + 0.06)],
            dir: 0,
            r: 50.0,
        });
    };
    let top = match kind {
        "pcb" | "probe" => {
            let h = 0.508;
            solids.push(dbox([c0, c0, 0.0], [c1, c1, h], 3.66, 0.0037));
            let (px0, py0) = (mid - l / 2.0, mid - w / 2.0);
            if kind == "pcb" {
                // Inset feed: a 50 ohm line (1.1 mm) into the patch 0.75 mm,
                // 0.15 mm gaps either side, out to the board's edge.
                let (wf, inset, gap) = (1.1, 0.75, 0.15);
                let (fy0, fy1) = (mid - wf / 2.0, mid + wf / 2.0);
                let xe = px0 + l;
                let notch = xe - inset;
                let p = |x: f64, y: f64| [m(x), m(y)];
                sheets.push(Sheet {
                    axis: 2,
                    at: m(h),
                    poly: vec![
                        p(px0, py0),
                        p(xe, py0),
                        p(xe, fy0 - gap),
                        p(notch, fy0 - gap),
                        p(notch, fy1 + gap),
                        p(xe, fy1 + gap),
                        p(xe, py0 + w),
                        p(px0, py0 + w),
                    ],
                    holes: Vec::new(),
                    disc: None,
                    net: 1,
                });
                sheets.push(rect(h, notch, fy0, c1, fy1, 1));
                // Coplanar ground beside the last 2.5 mm, its via fence.
                let (g, xl) = (0.25, c1 - 2.5);
                sheets.push(rect(h, xl, c0, c1, fy0 - g, 0));
                sheets.push(rect(h, xl, fy1 + g, c1, c1, 0));
                let mut x = xl + 0.3;
                while x < c1 - 0.15 {
                    for y in [fy0 - g - 0.35, fy1 + g + 0.35] {
                        solids.push(via(x, y, 0.1, 0.0, h, 0));
                    }
                    x += 0.5;
                }
                lumped.push(fem3d::Lumped {
                    film: false,
                    name: "Edge".into(),
                    axis: 0,
                    z: m(c1 - 0.05),
                    lo: [m(fy0), 0.0],
                    hi: [m(fy1), m(h)],
                    dir: 1,
                    r: 50.0,
                });
            } else {
                sheets.push(rect(h, px0, py0, px0 + l, py0 + w, 1));
                probe(&mut solids, &mut sheets, &mut lumped, px0 + l * 0.3, mid, h);
            }
            h
        }
        "air" => {
            // RO4003C sheet 0.2 mm on top of a 1.4 mm air gap; the patch on
            // the sheet's top, larger as the field is mostly in air.
            let (gap, t) = (1.4, 0.2);
            let (wa, la) = (4.6, 4.2);
            let (s0, s1) = (mid - 3.5, mid + 3.5);
            solids.push(dbox([s0, s0, gap], [s1, s1, gap + t], 3.55, 0.0027));
            for (x, y) in [
                (s0, s0),
                (s1 - 0.8, s0),
                (s0, s1 - 0.8),
                (s1 - 0.8, s1 - 0.8),
            ] {
                solids.push(dbox([x, y, 0.0], [x + 0.8, y + 0.8, gap], 3.0, 0.005));
            }
            let (px0, py0) = (mid - la / 2.0, mid - wa / 2.0);
            sheets.push(rect(gap + t, px0, py0, px0 + la, py0 + wa, 1));
            probe(
                &mut solids,
                &mut sheets,
                &mut lumped,
                px0 + la * 0.3,
                mid,
                gap + t,
            );
            gap + t
        }
        _ => return None,
    };
    Some(Model {
        spec_ghz: None,
        lo: [m(c0 - air), m(c0 - air), m(-air)],
        hi: [m(c1 + air), m(c1 + air), m(top + air)],
        walls: [Wall::Radiation; 6],
        er: 1.0,
        solids,
        sheets,
        ports: Vec::new(),
        copper: None,
        lumped,
    })
}

/// Hadi's 2.4 GHz RHCP patch (HFSS Antenna_2.4GHZ_RHCP, solved): a 37 mm
/// square patch, two opposite corners (-x+y, +x-y) cut 3.25 mm, on 1.52 mm
/// of Er 2.55 (ZYF255DA, tan d 0.0018), 82.4 by 89.4 mm with its ground;
/// probe fed at x = -10.6 mm by a coax (0.5 mm pin, 3 mm outer, PTFE Er
/// 2.1, 9.5 mm long under the ground); four M3 screws (floating metal, in
/// 3.2 mm holes) near the corners; 75 mm of air round it all, radiation
/// walls. HFSS's wave port at the coax's end becomes a 50 ohm lumped port
/// across the coax's mouth, pin to outer, where HFSS's integration line
/// runs, so the 9.5 mm of 74 ohm line stays in, as in HFSS.
pub fn patch_rhcp() -> Model {
    let (dx, dy, dz, l, cut) = (82.4, 89.4, 1.52, 37.0, 3.25);
    let (fx, zc, r_pin, r_out, wall) = (-10.6, -9.5, 0.5, 3.0, 0.3);
    let pad = 75.0;
    let h = l / 2.0;
    let screws = [(37.0, -35.0), (-37.0, 35.0), (-37.0, -35.0), (37.0, 35.0)];
    let mut solids = vec![dbox(
        [-dx / 2.0, -dy / 2.0, 0.0],
        [dx / 2.0, dy / 2.0, dz],
        2.55,
        0.0018,
    )];
    // Coax: copper tube, PTFE inside, the pin up to the patch.
    solids.push(via(fx, 0.0, r_out + wall, zc, 0.0, 0));
    solids.push(Solid {
        shape: Shape::Cyl {
            axis: 2,
            c: [fx * MM, 0.0],
            r: r_out * MM,
            lo: zc * MM,
            hi: 0.0,
        },
        fill: Fill::Dielectric {
            er: 2.1,
            tand: 0.001,
        },
    });
    solids.push(via(fx, 0.0, r_pin, zc, dz, 1));
    // Screws: shank through the board and 4 mm below, head on top.
    for (k, &(x, y)) in screws.iter().enumerate() {
        let net = 2 + k as u32;
        solids.push(via(x, y, 1.5, dz - 4.0, dz, net));
        solids.push(via(x, y, 2.25, dz, dz + 2.0, net));
    }
    let mut ground = rect(0.0, -dx / 2.0, -dy / 2.0, dx / 2.0, dy / 2.0, 0);
    ground
        .holes
        .push(([fx * MM, 0.0], [fx * MM, 0.0], r_out * MM));
    for &(x, y) in &screws {
        ground
            .holes
            .push(([x * MM, y * MM], [x * MM, y * MM], 1.6 * MM));
    }
    let p = |x: f64, y: f64| [x * MM, y * MM];
    let patch = Sheet {
        axis: 2,
        at: dz * MM,
        // The square, corners (-h, +h) and (+h, -h) cut.
        poly: vec![
            p(-h, -h),
            p(h - cut, -h),
            p(h, -h + cut),
            p(h, h),
            p(-h + cut, h),
            p(-h, h - cut),
        ],
        holes: Vec::new(),
        disc: None,
        net: 1,
    };
    Model {
        spec_ghz: None,
        lo: [
            (-dx / 2.0 - pad) * MM,
            (-dy / 2.0 - pad) * MM,
            (zc - pad) * MM,
        ],
        hi: [
            (dx / 2.0 + pad) * MM,
            (dy / 2.0 + pad) * MM,
            (dz + 2.0 + pad) * MM,
        ],
        walls: [Wall::Radiation; 6],
        er: 1.0,
        solids,
        sheets: vec![ground, patch],
        ports: Vec::new(),
        copper: None,
        lumped: vec![fem3d::Lumped {
            film: false,
            name: "Coax".into(),
            axis: 2,
            z: zc * MM,
            // From the pin's centre into the outer conductor's wall, 0.5 mm
            // wide, current along x: both ends inside the metal. (From the
            // pin's surface to the tube's, the round conductors touched the
            // straight ends at one point each: an open port, S11 0 dB.)
            lo: [fx * MM, -0.25 * MM],
            hi: [(fx + r_out + wall / 2.0) * MM, 0.25 * MM],
            dir: 0,
            r: 50.0,
        }],
    }
}

/// Hadi's 5 GHz inset-fed patch (HFSS 5ghz_inset_patch, solved: S11 -38 dB
/// at 5.00 GHz, gain 4.8 dBi): an 18.2574 by 13.6629 mm patch on 1.6 mm
/// FR4 (Er 4.4, tan d 0.02), 27.86 by 23.26 mm with its ground; a 3.059 mm
/// feed from the board's edge 4.6689 mm into the patch between two 0.5 mm
/// slots; a 50 ohm lumped port standing at the edge (y = 0) from the
/// ground to the feed; 20 mm of air round it, radiation walls. Copper as
/// perfect sheets (HFSS: 35 um copper).
pub fn patch5() -> Model {
    let (hs, wp, lp, wf, y0, g) = (1.6, 18.2574, 13.6629, 3.059, 4.6689, 0.5);
    let (ws, ls) = (wp + 6.0 * hs, lp + 6.0 * hs);
    let pad = 20.0;
    let (cx, py) = (ws / 2.0, ls / 2.0 - lp / 2.0);
    let p = |x: f64, y: f64| [x * MM, y * MM];
    // The patch with its inset: the slots either side of the feed.
    let (fx0, fx1) = (cx - wf / 2.0, cx + wf / 2.0);
    let (x0, x1) = (cx - wp / 2.0, cx + wp / 2.0);
    let top = py + lp;
    let ins = py + y0;
    let patch = Sheet {
        axis: 2,
        at: hs * MM,
        poly: vec![
            p(x0, py),
            p(fx0 - g, py),
            p(fx0 - g, ins),
            p(fx1 + g, ins),
            p(fx1 + g, py),
            p(x1, py),
            p(x1, top),
            p(x0, top),
        ],
        holes: Vec::new(),
        disc: None,
        net: 1,
    };
    Model {
        spec_ghz: None,
        lo: [-pad * MM, -pad * MM, -pad * MM],
        hi: [(ws + pad) * MM, (ls + pad) * MM, (hs + pad) * MM],
        walls: [Wall::Radiation; 6],
        er: 1.0,
        solids: vec![dbox([0.0, 0.0, 0.0], [ws, ls, hs], 4.4, 0.02)],
        sheets: vec![
            rect(0.0, 0.0, 0.0, ws, ls, 0),
            patch,
            // The feed, from the edge into the inset (overlapping it).
            rect(hs, fx0, 0.0, fx1, ins, 1),
        ],
        ports: Vec::new(),
        copper: None,
        lumped: vec![fem3d::Lumped {
            film: false,
            name: "P1".into(),
            axis: 1,
            z: 0.0,
            // (x, z): the feed's width, from the ground up to it.
            lo: [fx0 * MM, 0.0],
            hi: [fx1 * MM, hs * MM],
            dir: 1,
            r: 50.0,
        }],
    }
}

/// The 2.45 GHz inset-fed patch from the public, MIT-licensed
/// pyaedt-patch-antenna-showcase project, built as its script builds it:
/// 60x60 mm of 1.6 mm FR4, a 38x28.2 mm patch with a 9 mm inset and 1 mm
/// slots, a 3 mm feed from the board's edge, 35 mm of air on every side but
/// the feed's, where the board meets the box and a 15x9.6 mm microstrip
/// wave port drives it. HFSS: S11 -27.5 dB at 2.4725 GHz, -10 dB from
/// 2.445 to 2.5025 GHz.
pub fn patch245() -> Model {
    let (hs, ws, wp, lp, wf, lf, d, g) = (1.6, 60.0, 38.0, 28.2, 3.0, 16.0_f64, 9.0, 1.0);
    let pad = 35.0;
    let (cx, py) = (ws / 2.0, ws / 2.0 - lp / 2.0);
    let p = |x: f64, y: f64| [x * MM, y * MM];
    let (fx0, fx1) = (cx - wf / 2.0, cx + wf / 2.0);
    let (x0, x1) = (cx - wp / 2.0, cx + wp / 2.0);
    let (top, ins) = (py + lp, py + d);
    let patch = Sheet {
        axis: 2,
        at: hs * MM,
        poly: vec![
            p(x0, py),
            p(fx0 - g, py),
            p(fx0 - g, ins),
            p(fx1 + g, ins),
            p(fx1 + g, py),
            p(x1, py),
            p(x1, top),
            p(x0, top),
        ],
        holes: Vec::new(),
        disc: None,
        net: 1,
    };
    let pw = 5.0 * wf;
    Model {
        spec_ghz: None,
        lo: [-pad * MM, 0.0, -pad * MM],
        hi: [(ws + pad) * MM, (ws + pad) * MM, (hs + pad) * MM],
        walls: [Wall::Radiation; 6],
        er: 1.0,
        solids: vec![dbox([0.0, 0.0, 0.0], [ws, ws, hs], 4.4, 0.02)],
        sheets: vec![
            rect(0.0, 0.0, 0.0, ws, ws, 0),
            patch,
            // The feed, from the board's edge to the inset's end: the notch
            // above takes the patch's copper between the slots too, so the
            // feed (16 mm in HFSS, met there by that copper) runs on.
            rect(hs, fx0, 0.0, fx1, lf.max(ins), 1),
        ],
        ports: vec![Port {
            name: "P1".into(),
            axis: 1,
            high: false,
            lo: [(cx - pw / 2.0) * MM, 0.0],
            hi: [(cx + pw / 2.0) * MM, 6.0 * hs * MM],
            mode: Mode::Tem { signal: 1 },
            deembed: 0.0,
            passive: false,
        }],
        copper: None,
        lumped: Vec::new(),
    }
}

/// `patch245` with the board, its ground and the feed run `ext` mm further
/// out on the port's side, the port on that new edge and de-embedded back
/// to the old one: the same antenna seen through a longer feed, so a
/// result that moves with `ext` is the port's doing, not the patch's.
pub fn patch245_ext(ext: f64) -> Model {
    let mut m = patch245();
    let e = ext * MM;
    m.lo[1] -= e;
    for s in &mut m.solids {
        if let Shape::Box { lo, .. } = &mut s.shape {
            if lo[1] == 0.0 {
                lo[1] = -e;
            }
        }
    }
    // The ground (0) and the feed (2) start at the board's edge.
    for i in [0, 2] {
        for v in &mut m.sheets[i].poly {
            if v[1] == 0.0 {
                v[1] = -e;
            }
        }
    }
    m.ports[0].deembed = e;
    m
}

/// A 2.45 GHz inset-fed patch on FR4, built as the public HFSS project
/// fernandodeory/microstrip_patch_antenna_design_hfss builds it (no licence:
/// its files stay local): 55.89 x 47.8 mm of 1.57 mm FR4 (Er 4.4, tan d
/// 0.02), ground under it; a 37.26 x 27.8 mm patch with a 5 mm wide,
/// 3.75 mm deep notch at the feed side; a 1.5 mm feed from the board's
/// edge to the notch's end; a 50 ohm lumped port at the edge from the
/// ground to the feed; 30.6 mm of air (HFSS: PML) round it all. Copper
/// as perfect sheets (HFSS: Perfect E).
pub fn patch_fr4() -> Model {
    let (wp, lp, wf, lf, di, wi, hs) = (37.26004, 27.8, 1.5, 10.0, 7.5, 5.0, 1.57);
    let (ws, ls) = (1.5 * wp, lp + 2.0 * lf);
    let p = |x: f64, y: f64| [x * MM, y * MM];
    let (x0, x1, py, top) = (-wp / 2.0, wp / 2.0, -lp / 2.0, lp / 2.0);
    let ins = py + di / 2.0;
    let patch = Sheet {
        axis: 2,
        at: 0.0,
        poly: vec![
            p(x0, py),
            p(-wi / 2.0, py),
            p(-wi / 2.0, ins),
            p(wi / 2.0, ins),
            p(wi / 2.0, py),
            p(x1, py),
            p(x1, top),
            p(x0, top),
        ],
        holes: Vec::new(),
        disc: None,
        net: 1,
    };
    Model {
        spec_ghz: None,
        lo: [
            -58.5572748979592 * MM,
            -55.0325148979592 * MM,
            -32.1822448979592 * MM,
        ],
        hi: [
            58.5572748979592 * MM,
            55.0325148979592 * MM,
            30.6122448979592 * MM,
        ],
        walls: [Wall::Radiation; 6],
        er: 1.0,
        solids: vec![dbox(
            [-ws / 2.0, -ls / 2.0, -hs],
            [ws / 2.0, ls / 2.0, 0.0],
            4.4,
            0.02,
        )],
        sheets: vec![
            rect(-hs, -ws / 2.0, -ls / 2.0, ws / 2.0, ls / 2.0, 0),
            patch,
            rect(0.0, -wf / 2.0, -ls / 2.0, wf / 2.0, ins, 1),
        ],
        ports: Vec::new(),
        copper: None,
        lumped: vec![fem3d::Lumped {
            film: false,
            name: "P1".into(),
            axis: 1,
            z: -ls / 2.0 * MM,
            // (x, z): the feed's width, from the ground up to it.
            lo: [-wf / 2.0 * MM, -hs * MM],
            hi: [wf / 2.0 * MM, 0.0],
            dir: 1,
            r: 50.0,
        }],
    }
}

/// A 2.4 GHz wire dipole, built as the public HFSS project
/// fernandodeory/dipole-design-hfss builds it (no licence: local only): a
/// perfectly conducting rod of 0.5 mm radius and `len_mm` overall along z
/// (56.825 tuned, 62.5 the ideal half wave), a 1 mm gap at its middle fed
/// by a 50 ohm lumped port across the rod's section (the plane x = 0);
/// 31.25 mm of air (HFSS: PML) round it.
pub fn dipole(len_mm: f64) -> Model {
    let (r, gap) = (0.5, 1.0);
    let half = len_mm / 2.0;
    let pad = 31.25;
    Model {
        spec_ghz: None,
        lo: [(-r - pad) * MM, (-r - pad) * MM, (-half - pad) * MM],
        hi: [(r + pad) * MM, (r + pad) * MM, (half + pad) * MM],
        walls: [Wall::Radiation; 6],
        er: 1.0,
        solids: vec![
            via(0.0, 0.0, r, -half, -gap / 2.0, 0),
            via(0.0, 0.0, r, gap / 2.0, half, 1),
        ],
        sheets: Vec::new(),
        ports: Vec::new(),
        copper: None,
        lumped: vec![fem3d::Lumped {
            film: false,
            name: "P1".into(),
            axis: 0,
            z: 0.0,
            // (y, z): across the rod, the gap's length; current along z.
            lo: [-r * MM, -gap / 2.0 * MM],
            hi: [r * MM, gap / 2.0 * MM],
            dir: 1,
            r: 50.0,
        }],
    }
}

/// `patch_rhcp` driven as HFSS drives it: a coaxial wave port on the coax's
/// end. Trace's wave ports sit on the box, so the box's bottom moves up to
/// the coax's end (9.5 mm under the ground, HFSS had 75 mm of air there;
/// the ground shields most of it) and the port covers the coax's section
/// there; the rest of that face radiates.
pub fn patch_rhcp_waveport() -> Model {
    let mut m = patch_rhcp();
    let (fx, zc, r) = (-10.6, -9.5, 3.3);
    m.lo[2] = zc * MM;
    m.lumped.clear();
    m.ports.push(Port {
        name: "Coax".into(),
        axis: 2,
        high: false,
        lo: [(fx - r) * MM, -r * MM],
        hi: [(fx + r) * MM, r * MM],
        mode: Mode::Tem { signal: 1 },
        deembed: 0.0,
        passive: false,
    });
    // The screws' shanks reached 4 mm under the board, still above zc.
    m
}

/// Every benchmark (the crossover in a small box, so a student licence of
/// HFSS can hold it).
pub fn cases() -> Vec<Case> {
    let xo = Crossover {
        feed: 1.5,
        margin: 1.5,
        air: 1.5,
        rough_um: None,
        ..Crossover::default()
    };
    let mut out = vec![
        Case {
            name: "msline",
            about: "50 ohm microstrip, 10.2 mm, Er 3.55 (reflection floor, delay)",
            model: fem3d::line(LineKind::Microstrip, 43.3, 20.0, 3.55, 0.0027, 400.0),
            setup: setup(10.0, sweep(0.5, 10.0, 20), Some(50.0)),
        },
        Case {
            name: "stub",
            about: "open-stub notch filter, notch near 4.8 GHz",
            model: stub(),
            setup: setup(8.0, sweep(2.0, 8.0, 31), Some(50.0)),
        },
        Case {
            name: "iris",
            about: "WR-90 with an inductive iris, 8.2-12.4 GHz (port Z0 TE10)",
            model: iris(),
            setup: setup(12.4, sweep(8.2, 12.4, 22), None),
        },
        Case {
            name: "via",
            about: "microstrip to stripline through a via, two return vias",
            model: via_case(),
            setup: setup(15.0, sweep(1.0, 15.0, 15), Some(50.0)),
        },
    ];
    out.push(Case {
        name: "patch28",
        about: "28 GHz patch on air, lumped port at the edge (Hadi's solved HFSS Project1)",
        model: patch28(),
        setup: setup(28.0, sweep(14.0, 42.0, 57), Some(50.0)),
    });
    out.push(Case {
        name: "patch5",
        about: "5 GHz inset-fed patch on FR4, edge lumped port (Hadi's solved HFSS project)",
        model: patch5(),
        setup: setup(5.0, sweep(4.0, 6.0, 81), Some(50.0)),
    });
    out.push(Case {
        name: "patch245",
        about:
            "2.45 GHz inset-fed patch on FR4, microstrip wave port (public pyaedt showcase, MIT)",
        model: patch245(),
        setup: setup(2.45, sweep(2.0, 3.0, 81), Some(50.0)),
    });
    out.push(Case {
        name: "rhcp",
        about: "2.4 GHz RHCP corner-cut patch, coax probe fed (Hadi's solved HFSS project)",
        model: patch_rhcp(),
        setup: setup(2.45, sweep(2.0, 3.0, 51), Some(50.0)),
    });
    out.push(Case {
        name: "yagi",
        about: "6-element Yagi-Uda, 100-200 MHz, centre-fed (from Hadi's HFSS project)",
        model: yagi(),
        setup: setup(0.165, sweep(0.1, 0.2, 41), Some(50.0)),
    });
    if let Ok(m) = xo.model() {
        out.push(Case {
            name: "crossover",
            about: "X2AS-class SMT crossover, castellation launch",
            model: m,
            setup: setup(6.0, sweep(0.1, 6.0, 13), Some(50.0)),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_case_builds_and_exports() {
        let cs = cases();
        assert_eq!(cs.len(), 10);
        for c in &cs {
            let want = match c.name {
                "crossover" => 4,
                "yagi" | "patch28" | "rhcp" | "patch5" => 0,
                "patch245" => 1,
                _ => 2,
            };
            assert_eq!(c.model.ports.len(), want, "{}", c.name);
            let e = crate::hfss::script_with(
                &c.model,
                &c.setup,
                c.about,
                &crate::hfss::Options {
                    run: true,
                    name: format!("{}_hfss", c.name),
                    ..Default::default()
                },
            );
            assert!(e.script.contains("RUN = True"), "{}", c.name);
            assert!(
                e.script.contains(&format!("\"{}_hfss.s%dp\"", c.name)),
                "{}",
                c.name
            );
            assert!(!c.setup.sweep.is_empty());
        }
    }

    #[test]
    fn yagi_feed_sits_in_the_gap() {
        let m = yagi();
        let l = &m.lumped[0];
        // The port spans the gap between the driven halves, at their height.
        let halves: Vec<_> = m
            .solids
            .iter()
            .filter_map(|s| match (&s.shape, s.fill) {
                (Shape::Cyl { lo, hi, c, .. }, Fill::Pec { net }) if net != 0 => {
                    Some((*lo, *hi, c[1]))
                }
                _ => None,
            })
            .collect();
        assert_eq!(halves.len(), 2);
        assert!(halves.iter().any(|h| (h.1 - l.lo[0]).abs() < 1e-12));
        assert!(halves.iter().any(|h| (h.0 - l.hi[0]).abs() < 1e-12));
        assert!(halves.iter().all(|h| (h.2 - l.z).abs() < 1e-12));
        // Insulated from the boom: 30 mm up, rods 7.6 mm in radius.
        assert!(l.z - 2.0 * 0.0076 > 0.01);
    }

    #[test]
    fn via_case_holds_its_path() {
        // The top line reaches the low x face, the stripline the high one,
        // and the via joins their levels through the plane's hole.
        let m = via_case();
        let net1: Vec<&Sheet> = m.sheets.iter().filter(|s| s.net == 1).collect();
        assert!(net1.iter().any(|s| s.poly.iter().any(|p| p[0] == 0.0)));
        assert!(net1
            .iter()
            .any(|s| s.poly.iter().any(|p| (p[0] - m.hi[0]).abs() < 1e-12)));
    }
}
