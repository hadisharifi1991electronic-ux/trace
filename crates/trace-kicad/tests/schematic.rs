//! A small project of two sheets, the second used twice.

use trace_core::schematic::TagKind;

const PARTS: &str = r##"(lib_symbols
  (symbol "Device:R" (pin_numbers (hide yes)) (pin_names (offset 0)) (in_bom yes) (on_board yes)
    (property "Reference" "R" (at 2.032 0 90) (effects (font (size 1.27 1.27))))
    (property "Value" "R" (at 0 0 90) (effects (font (size 1.27 1.27))))
    (symbol "R_0_1" (rectangle (start -1.016 -2.54) (end 1.016 2.54) (stroke (width 0.254) (type default)) (fill (type none))))
    (symbol "R_1_1"
      (pin passive line (at 0 3.81 270) (length 1.27) (name "~" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
      (pin passive line (at 0 -3.81 90) (length 1.27) (name "~" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27)))))))
  (symbol "power:GND" (power) (pin_names (offset 0)) (in_bom yes) (on_board yes)
    (property "Reference" "#PWR" (at 0 -6.35 0) (effects (font (size 1.27 1.27)) (hide yes)))
    (property "Value" "GND" (at 0 -3.81 0) (effects (font (size 1.27 1.27))))
    (symbol "GND_0_1" (polyline (pts (xy 0 0) (xy 0 -1.27) (xy 1.27 -1.27) (xy 0 -2.54) (xy -1.27 -1.27) (xy 0 -1.27)) (stroke (width 0) (type default)) (fill (type none))))
    (symbol "GND_1_1" (pin power_in line (at 0 0 270) (length 0) (name "~" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27))))))))"##;

fn resistor(at: &str, id: &str, value: &str, paths: &[(&str, &str)]) -> String {
    let mut inst = String::new();
    for (p, r) in paths {
        inst += &format!("(path \"{p}\" (reference \"{r}\") (unit 1))");
    }
    format!(
        r##"(symbol (lib_id "Device:R") (at {at}) (unit 1) (uuid "{id}")
  (property "Reference" "R?" (at 0 0 0) (effects (font (size 1.27 1.27))))
  (property "Value" "{value}" (at 0 0 0) (effects (font (size 1.27 1.27))))
  (property "Footprint" "Resistor_SMD:R_0402" (at 0 0 0) (hide yes) (effects (font (size 1.27 1.27))))
  (instances (project "x" {inst})))"##
    )
}

fn project() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("trace-kicad-sch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sheet = |id: &str, name: &str, y: f64| {
        format!(
            r##"(sheet (at 150 {y}) (size 30 20) (uuid "{id}")
  (property "Sheetname" "{name}" (at 0 0 0) (effects (font (size 1.27 1.27))))
  (property "Sheetfile" "sub.kicad_sch" (at 0 0 0) (effects (font (size 1.27 1.27))))
  (pin "D[0..1]" input (at 150 {} 180) (uuid "p{id}")))"##,
            y + 10.0
        )
    };
    // R1 pin 2 (100, 53.81) to D0 on a bus into sheet A; its pin 1 to GND.
    let top = format!(
        r##"(kicad_sch (version 20250114) (generator "eeschema") (uuid "top") (paper "A4") {PARTS}
  {r1}
  (symbol (lib_id "power:GND") (at 100 40 180) (unit 1) (uuid "g") (property "Reference" "#PWR01" (at 0 0 0)) (property "Value" "GND" (at 0 0 0)))
  (wire (pts (xy 100 40) (xy 100 46.19)))
  (wire (pts (xy 100 53.81) (xy 100 60)))
  (wire (pts (xy 100 60) (xy 120 60)))
  (label "BUS0" (at 105 60 0) (effects (font (size 1.27 1.27)) (justify left bottom)))
  (bus_entry (at 120 60) (size 2.54 2.54))
  (bus (pts (xy 122.54 62.54) (xy 122.54 30)))
  (bus (pts (xy 122.54 30) (xy 150 30)))
  (label "BUS[0..1]" (at 125 30 0) (effects (font (size 1.27 1.27)) (justify left bottom)))
  {a} {b})"##,
        r1 = resistor("100 50 0", "r1", "10k", &[("/top", "R1")]),
        a = sheet("sa", "A", 20.0),
        b = sheet("sb", "B", 60.0),
    );
    let sub = format!(
        r##"(kicad_sch (version 20250114) (generator "eeschema") (uuid "sub") (paper "A4") {PARTS}
  {r}
  (hierarchical_label "D[0..1]" (shape input) (at 50 50 180) (effects (font (size 1.27 1.27)) (justify right)))
  (bus (pts (xy 50 50) (xy 80 50)))
  (wire (pts (xy 90 50) (xy 96.19 50)))
  (label "D0" (at 90 50 0) (effects (font (size 1.27 1.27)) (justify left bottom))))"##,
        r = resistor(
            "100 50 90",
            "r2",
            "1k",
            &[("/top/sa", "R2"), ("/top/sb", "R3")]
        ),
    );
    std::fs::write(dir.join("top.kicad_sch"), top).unwrap();
    std::fs::write(dir.join("sub.kicad_sch"), sub).unwrap();
    dir
}

#[test]
fn a_sheet_used_twice_and_a_bus_that_changes_name() {
    let dir = project();
    let f = trace_kicad::read_schematic(dir.join("top.kicad_sch")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let names: Vec<&str> = f.sheets.iter().map(|s| s.file.as_str()).collect();
    assert_eq!(names, ["top.SchDoc", "sub.SchDoc", "sub_B.SchDoc"]);
    let ds: Vec<_> = f.sheets.iter().map(|s| &s.sheet.drawing).collect();
    let parts: Vec<&str> = ds
        .iter()
        .flat_map(|d| d.parts.iter().map(|p| p.designator.as_str()))
        .collect();
    assert_eq!(parts, ["R1", "R2", "R3"]);
    let r1 = &f.sheets[0].sheet.symbols[0];
    assert_eq!(r1.value.as_deref(), Some("10k"));
    assert_eq!(r1.footprint, "R_0402");

    let j = trace_core::hier::join(&ds, Some(&names), f.scope);
    assert!(j.missing.is_empty() && j.lone_entries.is_empty() && j.lone_ports.is_empty());
    // The project net each pin is on.
    let net = |part: &str, number: &str| {
        for (ii, inst) in j.instances.iter().enumerate() {
            let d = ds[inst.sheet];
            for (ni, n) in d.nets.iter().enumerate() {
                for &p in &n.pins {
                    let p = &d.pins[p as usize];
                    if d.parts[p.part as usize].designator == part && p.number == number {
                        return j.of[ii][ni];
                    }
                }
            }
        }
        panic!("no pin {part}.{number}")
    };
    // BUS0 is D0 in sheet A, and not in sheet B, whose bus is its own.
    assert_eq!(net("R1", "2"), net("R2", "1"));
    assert_ne!(net("R1", "2"), net("R3", "1"));
    assert_ne!(net("R2", "2"), net("R2", "1"));
    let all = trace_core::hier::net_names(&ds, &j);
    assert_eq!(all[net("R1", "1")].as_deref(), Some("GND"));
    let gnd = ds[0].tags.iter().find(|t| t.kind == TagKind::Power);
    assert_eq!(gnd.map(|t| t.text.as_str()), Some("GND"));
}

#[test]
fn an_old_schematic_says_so() {
    let p = std::env::temp_dir().join(format!("trace-old-{}.kicad_sch", std::process::id()));
    std::fs::write(&p, "EESchema Schematic File Version 4\n").unwrap();
    let e = trace_kicad::read_schematic(&p).unwrap_err().to_string();
    std::fs::remove_file(&p).unwrap();
    assert!(e.contains("KiCad 5"), "{e}");
}
