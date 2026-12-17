//! Crosstalk between parallel tracks, for the simulator.
//!
//! Two tracks of different nets running side by side on one layer form a
//! coupled pair of lines; so do two running over each other on adjacent
//! signal layers with no plane between (broadside, solved by
//! `crate::field::broadside`). Their even and odd modes (Garg and Bahl's
//! capacitances for microstrip, Cohn's formulas for stripline) give the
//! mutual inductance and capacitance ratios, and from those the backward
//! (near-end) coupling Kb and forward (far-end) coupling Kf. The
//! aggressor's waves are taken as not disturbed by the victim (weak
//! coupling), and its noise enters the victim's lines as extra incoming
//! waves at their ends.
//!
//! Vias of two nets side by side couple over the barrel length they
//! share (`vias`): round wires returning on the nearest plane-net via, one
//! medium, so backward coupling only.

use crate::impedance::{microstrip, microstrip_eeff, LayerGeometry};
use crate::{Board, LayerRef};
use std::f64::consts::PI;

const E0: f64 = 8.854e-12;
const C0: f64 = 2.998e8;

/// K(k') / K(k), Hilberg's approximation.
fn kk(k: f64) -> f64 {
    let k = k.clamp(1e-12, 1.0 - 1e-12);
    let kp = (1.0 - k * k).sqrt();
    if k <= std::f64::consts::FRAC_1_SQRT_2 {
        (2.0 * (1.0 + kp.sqrt()) / (1.0 - kp.sqrt())).ln() / PI
    } else {
        PI / (2.0 * (1.0 + k.sqrt()) / (1.0 - k.sqrt())).ln()
    }
}

/// Even and odd mode impedances and effective permittivities of two
/// tracks `w` wide with edge gap `s` (mil) on layer `g`.
pub fn modes(g: &LayerGeometry, w: f64, s: f64) -> Option<(f64, f64, f64, f64)> {
    if w <= 0.0 || s <= 0.0 {
        return None;
    }
    match (g.above, g.below) {
        (Some(h1), Some(h2)) => {
            // Cohn, edge-coupled stripline between planes b apart.
            let b = h1 + h2 + g.t;
            let a = (PI * w / (2.0 * b)).tanh();
            let c = (PI * (w + s) / (2.0 * b)).tanh();
            let k = 30.0 * PI / g.er.sqrt();
            Some((k * kk(a * c), k * kk(a / c), g.er, g.er))
        }
        (None, Some(h)) | (Some(h), None) => {
            // Garg and Bahl, coupled microstrip.
            let caps = |er: f64| -> (f64, f64) {
                let z0 = microstrip(w, 0.0, h, er);
                let ee = microstrip_eeff(w, h, er);
                let cp = E0 * er * w / h;
                let cf = ee.sqrt() / (2.0 * C0 * z0) - cp / 2.0;
                let a = (-0.1 * (2.33 - 2.53 * w / h).exp()).exp();
                let cf2 = cf / (1.0 + a * (h / s) * (8.0 * s / h).tanh()) * (er / ee).sqrt();
                let k = (s / h) / (s / h + 2.0 * w / h);
                let cga = E0 * kk(k);
                let coth = 1.0 / (PI * s / (4.0 * h)).tanh();
                let cgd = E0 * er / PI * coth.ln()
                    + 0.65 * cf * (0.02 * er.sqrt() / (s / h) + 1.0 - 1.0 / (er * er));
                (cp + cf + cf2, cp + cf + cga + cgd)
            };
            let (ce, co) = caps(g.er);
            let (cea, coa) = caps(1.0);
            let z = |c: f64, ca: f64| 1.0 / (C0 * (c * ca).sqrt());
            Some((z(ce, cea), z(co, coa), ce / cea, co / coa))
        }
        (None, None) => None,
    }
}

/// Backward and forward coupling of two lines from their modes:
/// Kb = (Lm/L + Cm/C) / 4 and Kf = (Cm/C − Lm/L) / 2.
pub fn coefficients(ze: f64, zo: f64, ee: f64, eo: f64) -> (f64, f64) {
    let (ve, vo) = (C0 / ee.sqrt(), C0 / eo.sqrt());
    let (le, lo) = (ze / ve, zo / vo);
    let (ce, co) = (1.0 / (ze * ve), 1.0 / (zo * vo));
    let lm = (le - lo) / (le + lo);
    let cm = (co - ce) / (co + ce);
    ((lm + cm) / 4.0, (cm - lm) / 2.0)
}

/// A stretch where a victim track runs beside an aggressor track.
#[derive(Clone, Debug)]
pub struct Raw {
    pub victim: u32,
    pub vtrack: usize,
    /// Where the stretch starts and ends along the victim track (0 at its
    /// start, 1 at its end).
    pub x: (f64, f64),
    pub aggressor: u32,
    pub atrack: usize,
    /// The same two points along the aggressor track.
    pub r: (f64, f64),
    pub kb: f64,
    pub kf: f64,
    /// Length of the stretch, mil.
    pub len: f64,
    /// The aggressor is on another layer (broadside).
    pub broadside: bool,
}

/// Kb and Kf of two tracks `w` wide `s` apart on layer `g`, from the
/// field solver: solved at a few gaps from 0.1 to 6 dielectric heights
/// (kept for the next call) and interpolated on the log of the gap.
pub fn field_coupling(g: &LayerGeometry, w: f64, s: f64) -> Option<(f64, f64)> {
    let h = match (g.above, g.below) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) | (None, Some(a)) => a,
        _ => return None,
    };
    let w = (w * 20.0).round().max(1.0) / 20.0;
    let gaps: Vec<f64> = (0..8)
        .map(|i| 0.1 * h * 60f64.powf(i as f64 / 7.0))
        .collect();
    let s = s.clamp(gaps[0], gaps[7]);
    let k = gaps.iter().position(|&x| x >= s).unwrap_or(7).max(1);
    let (a, b) = (
        crate::field::pair(g, w, gaps[k - 1])?,
        crate::field::pair(g, w, gaps[k])?,
    );
    let f = (s / gaps[k - 1]).ln() / (gaps[k] / gaps[k - 1]).ln();
    // Kb falls about as a power of the gap: interpolate its log.
    let kb = if a.kb > 0.0 && b.kb > 0.0 {
        (a.kb.ln() * (1.0 - f) + b.kb.ln() * f).exp()
    } else {
        a.kb * (1.0 - f) + b.kb * f
    };
    Some((kb, a.kf * (1.0 - f) + b.kf * f))
}

/// Every stretch where tracks of `victims` run parallel to tracks of
/// other nets within reach (four dielectric heights, at most 50 mil edge
/// to edge), on the same layer or on the next signal layer with no plane
/// between (broadside: always from the field solver). Nets with copper
/// areas (planes) are left out. With `field`, the coupling on one layer
/// comes from the field solver.
pub fn find(board: &Board, victims: &[u32], field: bool) -> Vec<Raw> {
    let geo = board.layer_geometry();
    let g = &board.geometry;
    let planes: std::collections::HashSet<u32> = g.polygons.iter().filter_map(|p| p.net).collect();
    let plane_layers: Vec<bool> = {
        let p = crate::drc::si::Planes::new(board);
        (0..geo.len()).map(|l| p.is_plane(l)).collect()
    };
    // Copper layers a track on `l` couples to: its own, and the next
    // layer up or down when neither is a plane.
    let reach_layers = |l: u8| -> Vec<u8> {
        let mut v = vec![l];
        let ok = |k: usize| k < geo.len() && !plane_layers[k];
        if ok(l as usize) {
            if l > 0 && ok(l as usize - 1) {
                v.push(l - 1);
            }
            if ok(l as usize + 1) {
                v.push(l + 1);
            }
        }
        v
    };
    let pt = |p: crate::Point| [p.x.mil(), p.y.mil()];
    let mut out = Vec::new();
    for (vi, v) in g.tracks.iter().enumerate() {
        let (Some(vn), &LayerRef::Copper(l)) = (v.net, &v.layer) else {
            continue;
        };
        if v.text || !victims.contains(&vn) {
            continue;
        }
        let Some(lg) = geo.get(l as usize) else {
            continue;
        };
        let h = match (lg.above, lg.below) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) | (None, Some(a)) => a,
            _ => continue,
        };
        let reach = (4.0 * h).min(50.0);
        let near = reach_layers(l);
        let (a, b) = (pt(v.start), pt(v.end));
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        if len < 5.0 {
            continue;
        }
        let u = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
        let wv = v.width.mil();
        let (minx, maxx) = (a[0].min(b[0]) - reach - wv, a[0].max(b[0]) + reach + wv);
        let (miny, maxy) = (a[1].min(b[1]) - reach - wv, a[1].max(b[1]) + reach + wv);
        for (oi, o) in g.tracks.iter().enumerate() {
            let Some(on) = o.net else { continue };
            let LayerRef::Copper(ol) = o.layer else {
                continue;
            };
            if !near.contains(&ol) || o.text || victims.contains(&on) || planes.contains(&on) {
                continue;
            }
            let broad = ol != l;
            let (p, q) = (pt(o.start), pt(o.end));
            if p[0].max(q[0]) < minx
                || p[0].min(q[0]) > maxx
                || p[1].max(q[1]) < miny
                || p[1].min(q[1]) > maxy
            {
                continue;
            }
            let olen = (q[0] - p[0]).hypot(q[1] - p[1]);
            if olen < 5.0 {
                continue;
            }
            let uo = [(q[0] - p[0]) / olen, (q[1] - p[1]) / olen];
            if (u[0] * uo[1] - u[1] * uo[0]).abs() > 0.1 {
                continue;
            }
            let along = |x: [f64; 2]| (x[0] - a[0]) * u[0] + (x[1] - a[1]) * u[1];
            let across = |x: [f64; 2]| u[0] * (x[1] - a[1]) - u[1] * (x[0] - a[0]);
            let (p1, p2) = (along(p), along(q));
            let (d1, d2) = (across(p), across(q));
            if !broad && d1.signum() != d2.signum() {
                continue;
            }
            let lo = p1.min(p2).max(0.0);
            let hi = p1.max(p2).min(len);
            if hi - lo < 5.0 {
                continue;
            }
            let w = (wv + o.width.mil()) / 2.0;
            let (kb, kf) = if broad {
                // Over each other: any offset, as far as edge to edge
                // within reach.
                let off = (d1 + d2) / 2.0;
                if (d1 - d2).abs() > 2.0 || off.abs() - w > reach {
                    continue;
                }
                let Some(k) = crate::field::broadside(
                    &geo,
                    &plane_layers,
                    l as usize,
                    wv,
                    ol as usize,
                    o.width.mil(),
                    off,
                ) else {
                    continue;
                };
                if k.0 < 1e-3 {
                    continue;
                }
                k
            } else {
                let gap = (d1.abs() + d2.abs()) / 2.0 - w;
                if gap <= 0.1 || gap > reach {
                    continue;
                }
                let Some((ze, zo, ee, eo)) = modes(lg, w, gap) else {
                    continue;
                };
                if !(ze.is_finite() && zo.is_finite() && ze > zo) {
                    continue;
                }
                match field.then(|| field_coupling(lg, w, gap)).flatten() {
                    Some(k) => k,
                    None => coefficients(ze, zo, ee, eo),
                }
            };
            let r = |x: f64| (x - p1) / (p2 - p1);
            out.push(Raw {
                victim: vn,
                vtrack: vi,
                x: (lo / len, hi / len),
                aggressor: on,
                atrack: oi,
                r: (r(lo), r(hi)),
                kb,
                kf,
                len: hi - lo,
                broadside: broad,
            });
        }
    }
    out
}

/// Two signal vias of different nets side by side: their barrels run
/// together through the board where their layer spans overlap.
#[derive(Clone, Debug)]
pub struct ViaRaw {
    pub victim: u32,
    pub vvia: usize,
    pub aggressor: u32,
    pub avia: usize,
    /// Backward coupling; the dielectric round a via is one medium, so
    /// there is no forward coupling (Kf 0).
    pub kb: f64,
    /// Barrel length they share, mil, and its mean permittivity.
    pub len: f64,
    pub er: f64,
    /// Centre to centre, mil.
    pub gap: f64,
    /// The return via (a plane net's) taken, or None when none is within
    /// `VIA_RETURN` mil (then a return that far off is assumed).
    pub ret: Option<usize>,
}

/// Farthest a via's return via is looked for, mil.
pub const VIA_RETURN: f64 = 200.0;

/// Backward coupling of two parallel round wires (radii `ra`, `rv`, mil)
/// `s` apart whose current returns on a third (radius `rg`) `dag` and
/// `dvg` away: mutual over self inductance (per length, one medium, so
/// the capacitive ratio is the same) halved.
pub fn wire_kb(ra: f64, rv: f64, s: f64, rg: f64, dag: f64, dvg: f64) -> f64 {
    let laa = (dag * dag / (ra * rg)).ln();
    let lvv = (dvg * dvg / (rv * rg)).ln();
    let lav = (dag * dvg / (s * rg)).ln();
    if !(laa > 0.0 && lvv > 0.0 && lav > 0.0) {
        return 0.0;
    }
    (lav / (laa * lvv).sqrt()).min(1.0) / 2.0
}

/// Every pair of a victim net's via and another signal net's via within
/// `reach` mil centre to centre whose spans overlap, with their coupling
/// (`kb` at least 0.002). Each via's current returns on the plane-net via
/// nearest the two (vias of nets with copper areas are returns, never
/// aggressors).
pub fn vias(board: &Board, victims: &[u32], reach: f64) -> Vec<ViaRaw> {
    let geo = board.layer_geometry();
    let g = &board.geometry;
    let planes: std::collections::HashSet<u32> = g.polygons.iter().filter_map(|p| p.net).collect();
    let n = geo.len().max(1);
    let span = |v: &crate::Via| {
        let (a, b) = (
            v.from_layer.min(v.to_layer) as usize,
            v.from_layer.max(v.to_layer) as usize,
        );
        (a.min(n - 1), b.min(n - 1))
    };
    // Each gap from copper l to l + 1: length and permittivity.
    let gaps: Vec<(f64, f64)> = geo
        .iter()
        .map(|lg| {
            let h = lg.below.unwrap_or(0.0);
            let er = if lg.slabs_below.is_empty() {
                lg.er
            } else {
                let t: f64 = lg.slabs_below.iter().map(|s| s[0]).sum();
                if t > 0.0 {
                    lg.slabs_below.iter().map(|s| s[0] * s[1]).sum::<f64>() / t
                } else {
                    lg.er
                }
            };
            (h + lg.t, er)
        })
        .collect();
    let radius = |v: &crate::Via| v.hole.mil().max(v.diameter.mil() * 0.5).max(1.0) / 2.0;
    let pt = |v: &crate::Via| [v.at.x.mil(), v.at.y.mil()];
    let dist = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let returns: Vec<usize> = (0..g.vias.len())
        .filter(|&i| g.vias[i].net.is_some_and(|n| planes.contains(&n)))
        .collect();
    let mut out = Vec::new();
    for (vi, v) in g.vias.iter().enumerate() {
        let Some(vn) = v.net else { continue };
        if !victims.contains(&vn) {
            continue;
        }
        let (pv, (v0, v1)) = (pt(v), span(v));
        for (ai, a) in g.vias.iter().enumerate() {
            let Some(an) = a.net else { continue };
            if victims.contains(&an) || planes.contains(&an) {
                continue;
            }
            let pa = pt(a);
            let s = dist(pa, pv);
            let (ra, rv) = (radius(a), radius(v));
            if s > reach || s <= ra + rv {
                continue;
            }
            let (a0, a1) = span(a);
            let (lo, hi) = (a0.max(v0), a1.min(v1));
            if hi <= lo {
                continue;
            }
            let len: f64 = gaps[lo..hi].iter().map(|x| x.0).sum();
            if len <= 0.0 {
                continue;
            }
            let er = gaps[lo..hi].iter().map(|x| x.0 * x.1).sum::<f64>() / len;
            let mid = [(pa[0] + pv[0]) / 2.0, (pa[1] + pv[1]) / 2.0];
            let ret = returns
                .iter()
                .copied()
                .filter(|&r| {
                    let (r0, r1) = span(&g.vias[r]);
                    r0 <= lo && r1 >= hi && dist(pt(&g.vias[r]), mid) <= VIA_RETURN
                })
                .min_by(|&x, &y| dist(pt(&g.vias[x]), mid).total_cmp(&dist(pt(&g.vias[y]), mid)));
            let (rg, dag, dvg) = match ret {
                Some(r) => {
                    let pr = pt(&g.vias[r]);
                    (radius(&g.vias[r]), dist(pa, pr), dist(pv, pr))
                }
                None => ((ra + rv) / 2.0, VIA_RETURN, VIA_RETURN),
            };
            let kb = wire_kb(ra, rv, s, rg, dag, dvg);
            if kb < 0.002 {
                continue;
            }
            out.push(ViaRaw {
                victim: vn,
                vvia: vi,
                aggressor: an,
                avia: ai,
                kb,
                len,
                er,
                gap: s,
                ret,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(above: Option<f64>, below: Option<f64>) -> LayerGeometry {
        LayerGeometry {
            copper: 1,
            name: "L".into(),
            t: 0.0,
            above,
            below,
            er: 4.2,
            tan_d: None,
            rough_um: None,
            slabs_above: Vec::new(),
            slabs_below: Vec::new(),
            mask: None,
            etch_factor: None,
            spec_ghz: None,
        }
    }

    /// Planes on 0 and 3, signal layers 1 and 2 between: 8 mil to each
    /// plane, 6 mil between the signals, er 4 throughout.
    fn dual_stripline() -> (Vec<LayerGeometry>, Vec<bool>) {
        let mut v = Vec::new();
        for (i, (a, b)) in [
            (None, Some(8.0)),
            (Some(8.0), Some(6.0)),
            (Some(6.0), Some(8.0)),
            (Some(8.0), None),
        ]
        .into_iter()
        .enumerate()
        {
            let mut g = layer(a, b);
            g.copper = i as u8;
            g.er = 4.0;
            g.t = 0.6;
            v.push(g);
        }
        (v, vec![true, false, false, true])
    }

    #[test]
    fn broadside_coupling_falls_with_offset_and_has_no_far_end_in_one_dielectric() {
        let (geo, planes) = dual_stripline();
        let (kb0, kf0) = crate::field::broadside(&geo, &planes, 1, 5.0, 2, 5.0, 0.0).unwrap();
        let (kb1, _) = crate::field::broadside(&geo, &planes, 1, 5.0, 2, 5.0, 10.0).unwrap();
        let (kb2, _) = crate::field::broadside(&geo, &planes, 1, 5.0, 2, 5.0, 30.0).unwrap();
        assert!(kb0 > 0.05 && kb0 < 0.35, "{kb0}");
        assert!(kb1 < kb0 && kb2 < kb1, "{kb0} {kb1} {kb2}");
        assert!(kf0.abs() < 0.01 * kb0.max(0.01) + 2e-3, "{kf0}");
        // The same seen from the other track.
        let (kb3, _) = crate::field::broadside(&geo, &planes, 2, 5.0, 1, 5.0, -10.0).unwrap();
        assert!((kb3 - kb1).abs() < 0.02 * kb1, "{kb1} {kb3}");
        // A plane between: nothing.
        assert!(crate::field::broadside(&geo, &planes, 1, 5.0, 3, 5.0, 0.0).is_none());
    }

    #[test]
    fn modes_split_close_and_meet_far_apart() {
        for g in [layer(None, Some(4.0)), layer(Some(5.0), Some(5.0))] {
            let z0 = g.z0(5.0);
            let (ze, zo, _, _) = modes(&g, 5.0, 5.0).unwrap();
            assert!(zo < z0 && z0 < ze, "{zo} {z0} {ze}");
            // Zdiff against the IPC-2141 estimate, within 15 %.
            let zd = g.zdiff(5.0, 5.0);
            assert!((2.0 * zo - zd).abs() < 0.15 * zd, "{} {zd}", 2.0 * zo);
            let (ze, zo, _, _) = modes(&g, 5.0, 80.0).unwrap();
            assert!((ze - zo) / z0 < 0.03, "{ze} {zo}");
        }
    }

    #[test]
    fn stripline_has_no_far_end_crosstalk_and_microstrip_has_negative() {
        let (ze, zo, ee, eo) = modes(&layer(Some(5.0), Some(5.0)), 5.0, 5.0).unwrap();
        let (kb, kf) = coefficients(ze, zo, ee, eo);
        assert!(kb > 0.01 && kb < 0.1, "{kb}");
        assert!(kf.abs() < 1e-9);
        let (ze, zo, ee, eo) = modes(&layer(None, Some(4.0)), 5.0, 5.0).unwrap();
        let (kb, kf) = coefficients(ze, zo, ee, eo);
        assert!(kb > 0.01 && kb < 0.15, "{kb}");
        assert!(kf < 0.0, "{kf}");
    }

    /// Six layers, 8 mil gaps, planes on 1 and 4 (GND); two signal vias
    /// through all of it and, where asked, a ground via.
    fn via_board(s: f64, ground: Option<[f64; 2]>) -> Board {
        use crate::*;
        let mut b = Board::default();
        for i in 0..6 {
            if i > 0 {
                b.stackup.layers.push(StackLayer {
                    name: format!("D{i}"),
                    altium_id: None,
                    kind: LayerKind::Dielectric,
                    thickness: Length::from_mil(8.0),
                    dielectric_constant: Some(4.0),
                    loss_tangent: Some(0.0),
                    roughness_um: None,
                    material: None,
                    spec_ghz: None,
                    etch_factor: None,
                });
            }
            b.stackup.layers.push(StackLayer {
                name: format!("L{i}"),
                altium_id: None,
                kind: LayerKind::Copper,
                thickness: Length::from_mil(1.4),
                dielectric_constant: None,
                loss_tangent: None,
                roughness_um: None,
                material: None,
                spec_ghz: None,
                etch_factor: None,
            });
        }
        for n in ["A", "V", "GND"] {
            b.nets.push(Net {
                name: n.into(),
                ..Default::default()
            });
        }
        b.geometry.polygons.push(Polygon {
            teardrop: false,
            layer: LayerRef::Copper(1),
            net: Some(2),
            outline: vec![
                Point::mil(-500.0, -500.0),
                Point::mil(500.0, -500.0),
                Point::mil(500.0, 500.0),
                Point::mil(-500.0, 500.0),
            ],
            holes: Vec::new(),
            pour: None,
            component: None,
        });
        let via = |net: u32, x: f64, y: f64| Via {
            net: Some(net),
            from_layer: 0,
            to_layer: 5,
            at: Point::mil(x, y),
            diameter: Length::from_mil(20.0),
            hole: Length::from_mil(10.0),
            rings: Vec::new(),
            fab: Default::default(),
        };
        b.geometry.vias.push(via(0, 0.0, 0.0));
        b.geometry.vias.push(via(1, s, 0.0));
        if let Some(p) = ground {
            b.geometry.vias.push(via(2, p[0], p[1]));
        }
        b
    }

    #[test]
    fn via_coupling_falls_with_gap_and_with_a_return_via_near() {
        let kb = |s: f64, g: Option<[f64; 2]>| {
            let b = via_board(s, g);
            let r = vias(&b, &[1], 100.0);
            assert_eq!(r.len(), 1);
            assert!((r[0].len - 5.0 * 9.4).abs() < 0.1, "{}", r[0].len);
            r[0].kb
        };
        let (near, far) = (kb(30.0, None), kb(60.0, None));
        assert!(near > far && far > 0.0, "{near} {far}");
        // A ground via between them takes most of it.
        let shielded = kb(30.0, Some([15.0, 15.0]));
        assert!(shielded < near * 0.7, "{shielded} {near}");
        // Out of reach: nothing.
        assert!(vias(&via_board(150.0, None), &[1], 100.0).is_empty());
    }
}
