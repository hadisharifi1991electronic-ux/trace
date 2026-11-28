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
        lo: [-1.0, -0.1525, -1.0],
        hi: [1.0, 2.8475, 1.0],
        walls: [Wall::Radiation; 6],
        er: 1.0,
        solids,
        sheets: Vec::new(),
        ports: Vec::new(),
        copper: None,
        lumped: vec![fem3d::Lumped {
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
            name: "Probe".into(),
            axis: 2,
            z: 0.0,
            lo: [m(x + 0.13), m(y - 0.13)],
            hi: [m(x + 0.45), m(y + 0.13)],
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
        assert_eq!(cs.len(), 7);
        for c in &cs {
            let want = match c.name {
                "crossover" => 4,
                "yagi" | "patch28" => 0,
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
