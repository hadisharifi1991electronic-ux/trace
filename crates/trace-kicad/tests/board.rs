//! Small KiCad boards, read, checked and written back.

use trace_core::geometry::LayerRef;
use trace_core::{drc, Board};
use trace_kicad::{read_mod_text, read_pcb_text};

/// Two layers, 20 x 10 mm with a round corner, a resistor turned a
/// quarter, a track, an arc, a via, a filled zone with a keepout in it.
const NEW: &str = r##"(kicad_pcb (version 20241229) (generator "pcbnew")
  (general (thickness 1.6))
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user "F.Silkscreen") (25 "Edge.Cuts" user))
  (setup (stackup
      (layer "F.SilkS" (type "Top Silk Screen"))
      (layer "F.Cu" (type "copper") (thickness 0.035))
      (layer "dielectric 1" (type "core") (thickness 1.51) (material "FR4") (epsilon_r 4.5) (loss_tangent 0.02))
      (layer "B.Cu" (type "copper") (thickness 0.035)))
    (aux_axis_origin 100 110))
  (net 0 "") (net 1 "GND") (net 2 "/SIG")
  (footprint "Resistor_SMD:R_0402" (layer "F.Cu") (uuid "a") (at 110 105 90)
    (property "Reference" "R1" (at 0 -1.5 90) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15))))
    (property "Value" "49.9" (at 0 1.5 90) (layer "F.Fab") (effects (font (size 1 1) (thickness 0.15))))
    (fp_line (start -0.2 -0.4) (end 0.2 -0.4) (stroke (width 0.12) (type solid)) (layer "F.SilkS"))
    (pad "1" smd roundrect (at -0.5 0 90) (size 0.5 0.6) (layers "F.Cu" "F.Mask" "F.Paste") (roundrect_rratio 0.25) (net 2 "/SIG"))
    (pad "2" smd roundrect (at 0.5 0 90) (size 0.5 0.6) (layers "F.Cu" "F.Mask" "F.Paste") (roundrect_rratio 0.25) (net 1 "GND")))
  (gr_line (start 100 110) (end 120 110) (stroke (width 0.05) (type default)) (layer "Edge.Cuts"))
  (gr_line (start 120 110) (end 120 102) (stroke (width 0.05) (type default)) (layer "Edge.Cuts"))
  (gr_arc (start 120 102) (mid 119.414214 100.585786) (end 118 100) (stroke (width 0.05) (type default)) (layer "Edge.Cuts"))
  (gr_line (start 118 100) (end 100 100) (stroke (width 0.05) (type default)) (layer "Edge.Cuts"))
  (gr_line (start 100 100) (end 100 110) (stroke (width 0.05) (type default)) (layer "Edge.Cuts"))
  (segment (start 110 105.5) (end 113 105.5) (width 0.2) (layer "F.Cu") (net 2))
  (arc (start 113 105.5) (mid 113.707107 105.792893) (end 114 106.5) (width 0.2) (layer "F.Cu") (net 2))
  (via (at 114 106.5) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 2))
  (zone (net 1) (net_name "GND") (layer "B.Cu") (hatch edge 0.5) (priority 3)
    (connect_pads (clearance 0.2)) (min_thickness 0.25)
    (fill yes (thermal_gap 0.3) (thermal_bridge_width 0.4))
    (polygon (pts (xy 101 101) (xy 109 101) (xy 109 109) (xy 101 109)))
    (filled_polygon (layer "B.Cu")
      (pts (xy 101 101) (xy 109 101) (xy 109 109) (xy 101 109) (xy 101 104)
        (xy 103 104) (xy 103 106) (xy 105 106) (xy 105 104) (xy 101 104))))
  (zone (net 0) (net_name "") (layers "F.Cu" "B.Cu") (hatch edge 0.5)
    (connect_pads (clearance 0)) (min_thickness 0.25)
    (keepout (tracks not_allowed) (vias not_allowed) (pads allowed) (copperpour not_allowed) (footprints allowed))
    (polygon (pts (xy 103 104) (xy 105 104) (xy 105 106) (xy 103 106)))))"##;

const PROJECT: &str = r#"{"board":{"design_settings":{"rules":{"min_clearance":0.1,"min_track_width":0.15,"min_through_hole_diameter":0.2}}},
  "net_settings":{"classes":[
    {"name":"Default","clearance":0.2,"track_width":0.25,"via_diameter":0.6,"via_drill":0.3},
    {"name":"Fast","clearance":0.3,"track_width":0.2,"via_diameter":0.5,"via_drill":0.25}],
   "netclass_patterns":[{"netclass":"Fast","pattern":"/S*"}]}}"#;

fn mm(v: f64) -> f64 {
    v / 0.0254
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.02
}

#[test]
fn a_board_comes_with_its_copper_parts_and_rules() {
    let b = read_pcb_text(NEW, Some(PROJECT)).unwrap();
    let g = &b.geometry;
    assert_eq!(b.stackup.layers.len(), 3);
    assert_eq!(
        b.nets.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(),
        ["GND", "/SIG"]
    );
    // The origin is the drill origin, y up.
    let c = &b.components[0];
    assert_eq!(
        (c.designator.as_str(), c.footprint.as_str()),
        ("R1", "R_0402")
    );
    assert_eq!(c.param(&["Comment", "Value"]), Some("49.9"));
    assert!(near(c.x.mil(), mm(10.0)) && near(c.y.mil(), mm(5.0)));
    // Pad 1 is left of the part, so below it once turned 90 degrees.
    let p = g.pads.iter().find(|p| p.name == "1").unwrap();
    assert!(
        near(p.at.x.mil(), mm(10.0)) && near(p.at.y.mil(), mm(4.5)),
        "{p:?}"
    );
    let sig = b.nets.iter().position(|n| n.name == "/SIG").unwrap() as u32;
    assert_eq!(p.net, Some(sig));
    // The arc runs round its centre through the middle point.
    let a = &g.arcs.iter().find(|a| a.net == Some(sig)).unwrap();
    assert!(near(a.radius.mil(), mm(1.0)));
    assert!(near(a.center.x.mil(), mm(13.0)) && near(a.center.y.mil(), mm(3.5)));
    assert_eq!((g.vias[0].from_layer, g.vias[0].to_layer), (0, 1));
    // The fill's slit becomes a hole or an indent; the keepout is empty.
    let fill = g
        .polygons
        .iter()
        .find(|p| p.layer == LayerRef::Copper(1))
        .unwrap();
    assert_eq!(fill.net, Some(0));
    assert_eq!(g.pours.len(), 1);
    assert!(near(b.net_classes.len() as f64, 1.0) && b.net_classes[0].members == ["/SIG"]);
    let v = drc::check(&b, 100);
    let bad: Vec<_> = v
        .iter()
        .filter(|v| !matches!(v.kind, drc::Kind::Unrouted | drc::Kind::ReturnPath))
        .map(|v| drc::describe(&b, v))
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn a_board_written_for_kicad_reads_back_the_same() {
    let a = read_pcb_text(NEW, Some(PROJECT)).unwrap();
    let b = read_pcb_text(&trace_export::to_kicad(&a), None).unwrap();
    let count = |b: &Board| {
        let g = &b.geometry;
        let copper = |l: &LayerRef| matches!(l, LayerRef::Copper(_) | LayerRef::AllCopper);
        (
            b.components.len(),
            b.nets.len(),
            g.pads.len(),
            g.vias.len(),
            g.tracks.iter().filter(|t| copper(&t.layer)).count(),
            g.arcs.iter().filter(|t| copper(&t.layer)).count(),
            g.polygons.iter().filter(|t| copper(&t.layer)).count(),
        )
    };
    assert_eq!(count(&a), count(&b));
    // Up to where the origin lies.
    let from = |b: &Board| {
        let o = &b.geometry.vias[0].at;
        let mut v: Vec<(String, i64, i64)> = (b.geometry.pads.iter())
            .map(|p| {
                let at = |v: f64| (v * 10.0).round() as i64;
                (
                    p.name.clone(),
                    at(p.at.x.mil() - o.x.mil()),
                    at(p.at.y.mil() - o.y.mil()),
                )
            })
            .collect();
        v.sort();
        v
    };
    assert_eq!(from(&a), from(&b));
}

#[test]
fn a_kicad_5_board_has_its_classes_in_the_file() {
    let text = r#"(kicad_pcb (version 20171130) (host pcbnew "(5.1.5)-3")
      (layers (0 F.Cu signal) (31 B.Cu signal) (44 Edge.Cuts user))
      (net 0 "") (net 1 GND) (net 2 "Net-(R1-Pad1)")
      (net_class Default "the usual" (clearance 0.2) (trace_width 0.25) (via_dia 0.8) (via_drill 0.4) (add_net "Net-(R1-Pad1)"))
      (net_class Power "" (clearance 0.3) (trace_width 0.5) (via_dia 1) (via_drill 0.5) (add_net GND))
      (module R_THT (layer B.Cu) (tedit 5AE50CC6) (at 10 10)
        (fp_text reference R1 (at 0 -2) (layer B.SilkS) (effects (font (size 1 1) (thickness 0.15)) (justify mirror)))
        (fp_text value 1k (at 0 2) (layer B.Fab) (effects (font (size 1 1) (thickness 0.15)) (justify mirror)))
        (pad 1 thru_hole circle (at 0 0) (size 1.6 1.6) (drill 0.8) (layers *.Cu *.Mask) (net 2 "Net-(R1-Pad1)"))
        (pad 2 thru_hole oval (at 5.08 0) (size 1.6 1.6) (drill 0.8) (layers *.Cu *.Mask) (net 1 GND)))
      (gr_line (start 0 0) (end 30 0) (layer Edge.Cuts) (width 0.1))
      (gr_line (start 30 0) (end 30 20) (layer Edge.Cuts) (width 0.1))
      (gr_line (start 30 20) (end 0 20) (layer Edge.Cuts) (width 0.1))
      (gr_line (start 0 20) (end 0 0) (layer Edge.Cuts) (width 0.1))
      (gr_arc (start 20 10) (end 21 10) (angle 90) (layer Dwgs.User) (width 0.1))
      (segment (start 10 10) (end 10 15) (width 0.25) (layer B.Cu) (net 2)))"#;
    let b = read_pcb_text(text, None).unwrap();
    assert_eq!(b.components.len(), 1);
    assert_eq!(b.components[0].designator, "R1");
    assert!(b
        .net_classes
        .iter()
        .any(|c| c.name == "Power" && c.members == ["GND"]));
    let p = &b.geometry.pads[1];
    assert!(near(p.at.x.mil(), mm(15.08)) && near(p.hole.mil(), mm(0.8)));
    // The old arcs give a centre, a start and an angle.
    let a = &b.geometry.arcs[0];
    assert!(near(a.radius.mil(), mm(1.0)) && near(a.center.x.mil(), mm(20.0)));
}

#[test]
fn a_footprint_file_becomes_a_library_part() {
    let f = read_mod_text(
        r#"(footprint "SOT" (version 20240108) (generator "x") (layer "F.Cu")
          (descr "three legs") (attr smd)
          (fp_line (start -1 -1) (end 1 -1) (stroke (width 0.1) (type solid)) (layer "F.SilkS"))
          (pad "1" smd rect (at -1 0.95) (size 1 0.6) (layers "F.Cu" "F.Mask" "F.Paste"))
          (pad "2" smd rect (at -1 -0.95) (size 1 0.6) (layers "F.Cu" "F.Mask" "F.Paste"))
          (pad "3" smd rect (at 1 0) (size 1 0.6) (layers "F.Cu" "F.Mask" "F.Paste")))"#,
    )
    .unwrap();
    assert_eq!((f.name.as_str(), f.pads.len()), ("SOT", 3));
    assert_eq!(f.description, "three legs");
    assert!(read_mod_text("(kicad_pcb)").is_err());
    assert!(read_mod_text("(footprint \"x\" (pad").is_err());
}

/// An area with rules of its own, a part with a clearance of its own and a
/// check the project has switched off.
#[test]
fn custom_rules_local_clearances_and_ignored_checks() {
    let dir = std::env::temp_dir().join(format!("trace-kicad-dru-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pad = |n: u32, x: f64, net: u32, name: &str| {
        format!(
            r#"(pad "{n}" smd rect (at {x} 0) (size 0.3 0.3) (layers "F.Cu") (net {net} "{name}"))"#
        )
    };
    let via = |x: f64, y: f64, net: u32| {
        format!(r#"(via (at {x} {y}) (size 0.4) (drill 0.2) (layers "F.Cu" "B.Cu") (net {net}))"#)
    };
    let track = |y: f64, w: f64, layer: &str| {
        format!(r#"(segment (start 2 {y}) (end 8 {y}) (width {w}) (layer "{layer}") (net 1))"#)
    };
    let board = format!(
        r#"(kicad_pcb (version 20240108) (generator "pcbnew")
(general (thickness 1.6))
(layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
(net 0 "") (net 1 "A") (net 2 "B")
(gr_rect (start 0 0) (end 40 30) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))
(footprint "x:two" (layer "F.Cu") (at 10 20) (clearance 0.1)
(property "Reference" "U1" (at 0 0) (layer "F.SilkS"))
{} {})
(zone (net 0) (net_name "") (layers "F.Cu" "B.Cu") (name "dense") (hatch edge 0.5)
(keepout (tracks allowed) (vias allowed) (pads allowed) (copperpour allowed) (footprints allowed))
(polygon (pts (xy 20 5) (xy 30 5) (xy 30 15) (xy 20 15))))
{} {} {} {} {})
"#,
        pad(1, 0.0, 1, "A"),
        pad(2, 0.45, 2, "B"),
        via(25.0, 10.0, 1),
        via(25.55, 10.0, 2),
        via(35.0, 10.0, 1),
        track(3.0, 0.2, "F.Cu"),
        track(3.0, 0.2, "B.Cu"),
    );
    let project = r#"{"board":{"design_settings":{
"rule_severities":{"courtyards_overlap":"ignore"},
"rules":{"min_clearance":0.0,"min_track_width":0.1,"min_via_diameter":0.6,"min_through_hole_diameter":0.3}}},
"net_settings":{"classes":[{"name":"Default","clearance":0.2,"track_width":0.25,"via_diameter":0.6,"via_drill":0.3}]}}"#;
    let custom = r#"(version 1)
(rule "dense" (condition "A.intersectsArea('dense')")
  (constraint clearance (min 0.1mm)) (constraint via_diameter (min 0.4mm)) (constraint hole_size (min 0.2mm)))
(rule "bottom" (layer "B.Cu") (constraint track_width (min 0.3mm)))"#;
    let file = dir.join("b.kicad_pcb");
    std::fs::write(&file, board).unwrap();
    std::fs::write(dir.join("b.kicad_pro"), project).unwrap();
    std::fs::write(dir.join("b.kicad_dru"), custom).unwrap();
    let b = trace_kicad::read_pcb(&file).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let mut parts = b.rules.iter().filter(|r| r.kind == "ComponentClearance");
    assert!(parts.all(|r| !r.enabled));
    let found = trace_core::drc::check(&b, 1000);
    let kinds = |k: trace_core::drc::Kind| found.iter().filter(|v| v.kind == k).collect::<Vec<_>>();
    use trace_core::drc::Kind;
    assert!(kinds(Kind::Clearance).is_empty(), "{found:?}");
    // Only the via outside the area is too small.
    let v = kinds(Kind::ViaStyle);
    assert_eq!(v.len(), 1);
    assert!(near(v[0].at[0], 35.0 / 0.0254), "{:?}", v[0].at);
    assert_eq!(kinds(Kind::HoleSize).len(), 1);
    let w = kinds(Kind::Width);
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!((w[0].layer, w[0].rule.as_str()), (Some(1), "bottom"));
}

#[test]
fn zones_keep_what_pads_and_zones_say_of_joining() {
    let pad = |n: u32, more: &str| {
        format!(
            r#"(pad "{n}" smd rect (at {n} 0) (size 0.5 0.5) (layers "F.Cu") (net 1 "A") {more})"#
        )
    };
    let text = format!(
        r#"(kicad_pcb (version 20240108) (generator "pcbnew")
(general (thickness 1.6))
(layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
(net 0 "") (net 1 "A")
(footprint "x:y" (layer "F.Cu") (at 10 20) (zone_connect 2)
{} {} {})
(zone (net 1) (net_name "A") (layer "F.Cu") (hatch edge 0.5)
(connect_pads (clearance 0.2)) (min_thickness 0.25)
(fill yes (thermal_gap 0.3) (thermal_bridge_width 0.3) (island_removal_mode 0))
(polygon (pts (xy 5 5) (xy 30 5) (xy 30 30) (xy 5 30)))))
"#,
        pad(1, ""),
        pad(2, "(zone_connect 0)"),
        pad(3, "(zone_connect 1) (thermal_gap 0.254)"),
    );
    let file = std::env::temp_dir().join(format!("trace-zj-{}.kicad_pcb", std::process::id()));
    std::fs::write(&file, text).unwrap();
    let b = trace_kicad::read_pcb(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    use trace_core::Join;
    let joins: Vec<_> = b.geometry.pads.iter().map(|p| p.fab.join).collect();
    assert_eq!(joins[0], Some(Join::Direct));
    assert_eq!(joins[1], Some(Join::None { gap: 0.0 }));
    let Some(Join::Relief { gap, width, .. }) = joins[2] else {
        panic!("{joins:?}")
    };
    assert!(near(gap, 10.0) && width == 0.0);
    let z = &b.geometry.pours[0];
    assert!(z.kicad && z.remove_dead && near(z.min_width, 0.25 / 0.0254));
}
