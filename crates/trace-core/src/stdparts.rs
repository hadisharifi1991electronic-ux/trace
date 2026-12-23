//! The parts every design starts with, built in: symbols drawn here, with
//! footprints for the packages they come in. Pin numbers follow the
//! common pinouts (SOT-23 transistors: base or gate 1, emitter or source
//! 2, collector or drain 3; diodes: cathode 1).

use crate::footprint::Footprint;
use crate::fpwizard::{finish, make, smd, ChipKind, Density, Made, Package, Tol};
use crate::sch_build::{ic_box, two_pin, Build};
use crate::schematic::{LibSymbol, PinKind, Pt, SchGeom, SymbolLib};
use crate::{LayerRef, Length, Pad, PadShape};
use std::f64::consts::FRAC_1_SQRT_2;

/// The library's name in lists.
pub const NAME: &str = "Trace standard parts";

const BLACK: [u8; 3] = [35, 35, 35];
const INK: [u8; 3] = [0, 0, 0];
const PASSIVE: PinKind = PinKind::Passive;

/// (code, length, width, terminal, height), mm, with their tolerances.
type Size = (&'static str, [f64; 2], [f64; 2], [f64; 2], f64);

const RES: [Size; 4] = [
    ("0402", [1.0, 0.05], [0.5, 0.05], [0.25, 0.1], 0.35),
    ("0603", [1.6, 0.1], [0.8, 0.1], [0.3, 0.15], 0.45),
    ("0805", [2.0, 0.1], [1.25, 0.1], [0.4, 0.2], 0.5),
    ("1206", [3.1, 0.1], [1.6, 0.1], [0.5, 0.2], 0.55),
];
const CAP: [Size; 5] = [
    ("0402", [1.0, 0.05], [0.5, 0.05], [0.25, 0.1], 0.5),
    ("0603", [1.6, 0.1], [0.8, 0.1], [0.35, 0.15], 0.8),
    ("0805", [2.0, 0.2], [1.25, 0.2], [0.5, 0.25], 1.25),
    ("1206", [3.2, 0.2], [1.6, 0.2], [0.5, 0.25], 1.6),
    ("1210", [3.2, 0.2], [2.5, 0.2], [0.5, 0.25], 2.5),
];

fn chip(kind: ChipKind, s: &Size) -> Footprint {
    let (code, l, w, t, h) = *s;
    let tol = |v: [f64; 2]| Tol::pm(v[0], v[1]);
    let pkg = Package::Chip {
        kind,
        l: tol(l),
        w: tol(w),
        t: tol(t),
        h,
    };
    let letter = match kind {
        ChipKind::Resistor => 'R',
        ChipKind::Capacitor => 'C',
        ChipKind::Inductor => 'L',
    };
    let mut f = make(&pkg, Density::Nominal).unwrap_or_default();
    f.name = format!("{letter}{code}");
    f
}

/// A footprint of surface pads `(name, x, y, w, h)` in mm.
fn pads(
    name: &str,
    what: &str,
    list: &[(&str, f64, f64, f64, f64)],
    body: [f64; 2],
    h: f64,
) -> Footprint {
    let made = Made {
        name: name.into(),
        description: what.into(),
        pads: list
            .iter()
            .map(|&(n, x, y, w, h)| smd(n.into(), x, y, w, h))
            .collect(),
        body: [body[0] / 2.0, body[1] / 2.0],
        h,
        color: BLACK,
        bga: false,
        dot: true,
    };
    finish(made, Density::Nominal)
}

/// A 2.54 mm pin header of `rows` columns of pins, numbered along each
/// row for one, across the rows for two.
fn header(n: usize, rows: usize) -> Footprint {
    let mut list: Vec<Pad> = Vec::new();
    let per = n / rows;
    for i in 0..n {
        let (row, k) = (i % rows, i / rows);
        let x = (row as f64 - (rows as f64 - 1.0) / 2.0) * 2.54;
        let y = ((per as f64 - 1.0) / 2.0 - k as f64) * 2.54;
        let mut p = smd((i + 1).to_string(), x, y, 1.7, 1.7);
        p.layer = LayerRef::AllCopper;
        p.hole = Length::from_mm(1.0);
        if i > 0 {
            p.shape = PadShape::Round;
        }
        list.push(p);
    }
    let made = Made {
        name: format!("HDR-{rows}x{per}-2.54"),
        description: format!("Pin header, {rows} x {per}, 2.54 mm pitch"),
        pads: list,
        body: [1.27 * rows as f64, 1.27 * per as f64],
        h: 2.54,
        color: BLACK,
        bga: false,
        dot: true,
    };
    finish(made, Density::Nominal)
}

fn gull(name: &str, pins: u32, pitch: f64, span: Tol, b: Tol, t: Tol, body: [f64; 3]) -> Footprint {
    let [d, e, h] = body;
    let pkg = Package::GullWing {
        pins,
        four_sides: false,
        pitch,
        span,
        span2: span,
        b,
        t,
        d,
        e,
        h,
    };
    let mut f = make(&pkg, Density::Nominal).unwrap_or_default();
    f.name = name.into();
    f
}

fn soic(n: u32, d: f64) -> Footprint {
    let (b, t) = (Tol::new(0.31, 0.51), Tol::new(0.4, 1.27));
    let span = Tol::new(5.8, 6.2);
    gull(&format!("SOIC-{n}"), n, 1.27, span, b, t, [d, 3.9, 1.75])
}

fn tssop(n: u32, d: f64) -> Footprint {
    let (b, t) = (Tol::new(0.19, 0.3), Tol::new(0.45, 0.75));
    let span = Tol::new(6.2, 6.6);
    gull(&format!("TSSOP-{n}"), n, 0.65, span, b, t, [d, 4.4, 1.2])
}

/// The footprints.
pub fn footprints() -> Vec<Footprint> {
    let mut v = Vec::new();
    v.extend(RES.iter().map(|s| chip(ChipKind::Resistor, s)));
    v.extend(CAP.iter().map(|s| chip(ChipKind::Capacitor, s)));
    v.extend(CAP[1..4].iter().map(|s| chip(ChipKind::Inductor, s)));
    let mut led = chip(ChipKind::Inductor, &CAP[1]);
    led.name = "LED0603".into();
    led.description = "LED chip 1.6 x 0.8 mm, cathode is pad 1".into();
    v.push(led);
    v.push(pads(
        "CP-3528",
        "Tantalum capacitor, EIA 3528-21, positive is pad 1",
        &[("1", -1.54, 0.0, 1.47, 2.35), ("2", 1.54, 0.0, 1.47, 2.35)],
        [3.5, 2.8],
        2.1,
    ));
    v.push(pads(
        "SOD-123",
        "Diode, cathode is pad 1",
        &[("1", -1.65, 0.0, 0.9, 1.2), ("2", 1.65, 0.0, 0.9, 1.2)],
        [2.7, 1.6],
        1.35,
    ));
    let (x, w, h) = (0.94, 1.47, 0.6);
    v.push(pads(
        "SOT-23",
        "SOT-23, 3 pins",
        &[
            ("1", -x, 0.95, w, h),
            ("2", -x, -0.95, w, h),
            ("3", x, 0.0, w, h),
        ],
        [1.3, 2.9],
        1.1,
    ));
    let (x, w) = (1.14, 1.32);
    let six = [
        ("1", -x, 0.95, w, h),
        ("2", -x, 0.0, w, h),
        ("3", -x, -0.95, w, h),
        ("4", x, -0.95, w, h),
        ("5", x, 0.0, w, h),
        ("6", x, 0.95, w, h),
    ];
    let mut five = six;
    five[4].2 = 0.95;
    v.push(pads(
        "SOT-23-5",
        "SOT-23, 5 pins",
        &five[..5],
        [1.6, 2.9],
        1.45,
    ));
    v.push(pads("SOT-23-6", "SOT-23, 6 pins", &six, [1.6, 2.9], 1.45));
    v.push(pads(
        "SOT-223",
        "SOT-223, the tab is pad 4",
        &[
            ("1", -3.15, 2.3, 2.0, 1.5),
            ("2", -3.15, 0.0, 2.0, 1.5),
            ("3", -3.15, -2.3, 2.0, 1.5),
            ("4", 3.15, 0.0, 2.0, 3.8),
        ],
        [3.5, 6.5],
        1.8,
    ));
    v.push(pads(
        "XTAL-3225",
        "Crystal 3.2 x 2.5 mm, 4 pads, case on 2 and 4",
        &[
            ("1", -1.1, -0.85, 1.4, 1.2),
            ("2", 1.1, -0.85, 1.4, 1.2),
            ("3", 1.1, 0.85, 1.4, 1.2),
            ("4", -1.1, 0.85, 1.4, 1.2),
        ],
        [3.2, 2.5],
        0.8,
    ));
    let mut tp = pads(
        "TP-1.0",
        "Test point, 1 mm",
        &[("1", 0.0, 0.0, 1.0, 1.0)],
        [1.0, 1.0],
        0.0,
    );
    tp.pads[0].shape = PadShape::Round;
    tp.bodies.clear();
    v.push(tp);
    v.extend([soic(8, 4.9), soic(14, 8.65), soic(16, 9.9)]);
    v.extend([tssop(14, 5.0), tssop(16, 5.0), tssop(20, 6.5)]);
    v.extend((1..=10).map(|n| header(n, 1)));
    v.extend([4, 6, 8, 10, 14, 20].map(|n| header(n, 2)));
    v
}

/// A symbol named and given its designator letters, value and footprint.
fn named(
    mut s: LibSymbol,
    letters: &str,
    name: &str,
    value: &str,
    footprint: &str,
    what: &str,
) -> LibSymbol {
    let old = std::mem::replace(&mut s.symbol.designator, format!("{letters}?"));
    for t in s.drawing.texts.iter_mut().filter(|t| t.text == old) {
        t.text = format!("{letters}?");
    }
    s.drawing.parts[0].designator = format!("{letters}?");
    s.name = name.into();
    s.symbol.library_ref = name.into();
    s.symbol.value = Some(value.to_string()).filter(|v| !v.is_empty());
    s.symbol.footprint = footprint.into();
    s.symbol.description = what.into();
    s
}

fn circle(b: &mut Build, c: Pt, r: f64) {
    let g = SchGeom::Arc {
        c,
        r: [r, r],
        start: 0.0,
        end: 360.0,
    };
    b.shape(g, false);
}

/// A filled arrow head at `tip`, pointing along `dir` (a unit vector).
fn arrow(b: &mut Build, tip: Pt, dir: Pt) {
    let at = |a: f64, s: f64| {
        [
            tip[0] - a * dir[0] - s * dir[1],
            tip[1] - a * dir[1] + s * dir[0],
        ]
    };
    b.line(&[at(30.0, 15.0), tip, at(30.0, -15.0), at(30.0, 15.0)]);
}

/// Adds to the diode drawn by `two_pin` what makes it another kind.
fn diode(kind: &str, value: &str) -> LibSymbol {
    let mut s = two_pin('D', 0, value);
    let mut b = Build::new(0);
    match kind {
        "LED" => {
            for x in [-10.0, 30.0] {
                let (a, e) = ([x, 50.0], [x + 40.0, 90.0]);
                b.line(&[a, e]);
                arrow(&mut b, e, [FRAC_1_SQRT_2; 2]);
            }
            // The designator above the arrows.
            s.drawing.texts[0].at[1] += 50.0;
        }
        "Zener" => {
            b.line(&[[40.0, 40.0], [60.0, 50.0]]);
            b.line(&[[40.0, -40.0], [20.0, -50.0]]);
        }
        "Schottky" => {
            b.line(&[[40.0, 40.0], [60.0, 40.0], [60.0, 25.0]]);
            b.line(&[[40.0, -40.0], [20.0, -40.0], [20.0, -25.0]]);
        }
        _ => {}
    }
    s.drawing.shapes.append(&mut b.d.shapes);
    s
}

fn bjt(npn: bool, value: &str) -> LibSymbol {
    let mut b = Build::new(0);
    circle(&mut b, [20.0, 0.0], 100.0);
    b.line(&[[-100.0, 0.0], [-30.0, 0.0]]);
    b.line(&[[-30.0, -60.0], [-30.0, 60.0]]);
    b.line(&[[-30.0, 25.0], [100.0, 100.0]]);
    b.line(&[[-30.0, -25.0], [100.0, -100.0]]);
    // The arrow is on the emitter: out of an NPN, into a PNP.
    let u = [0.866, -0.5];
    if npn {
        arrow(&mut b, [48.0, -70.0], u);
    } else {
        arrow(&mut b, [-4.0, -40.0], [-u[0], -u[1]]);
    }
    b.pin("1", "B", PASSIVE, [-100.0, 0.0], [-200.0, 0.0]);
    b.pin("2", "E", PASSIVE, [100.0, -100.0], [100.0, -200.0]);
    b.pin("3", "C", PASSIVE, [100.0, 100.0], [100.0, 200.0]);
    let mut s = b.finish("Q", "", value);
    // Clear of the circle.
    for t in &mut s.drawing.texts {
        t.at[0] += 20.0;
    }
    s
}

fn mosfet(n: bool, value: &str) -> LibSymbol {
    let mut b = Build::new(0);
    b.line(&[[-100.0, 0.0], [-50.0, 0.0]]);
    b.line(&[[-50.0, -60.0], [-50.0, 60.0]]);
    for y in [-60.0, 0.0, 60.0] {
        b.line(&[[-25.0, y - 20.0], [-25.0, y + 20.0]]);
    }
    b.line(&[[-25.0, 60.0], [100.0, 60.0], [100.0, 100.0]]);
    b.line(&[[-25.0, -60.0], [100.0, -60.0], [100.0, -100.0]]);
    b.line(&[[-25.0, 0.0], [100.0, 0.0], [100.0, -60.0]]);
    // The body's arrow points into the channel of an N device.
    if n {
        arrow(&mut b, [-20.0, 0.0], [-1.0, 0.0]);
    } else {
        arrow(&mut b, [40.0, 0.0], [1.0, 0.0]);
    }
    b.pin("1", "G", PASSIVE, [-100.0, 0.0], [-200.0, 0.0]);
    b.pin("2", "S", PASSIVE, [100.0, -100.0], [100.0, -200.0]);
    b.pin("3", "D", PASSIVE, [100.0, 100.0], [100.0, 200.0]);
    b.finish("Q", "", value)
}

fn opamp(value: &str) -> LibSymbol {
    let mut b = Build::new(0);
    let g = SchGeom::Poly(vec![[-200.0, 200.0], [-200.0, -200.0], [200.0, 0.0]]);
    b.shape(g, true);
    for (n, name, kind, base, at) in [
        ("1", "OUT", PinKind::Output, [200.0, 0.0], [400.0, 0.0]),
        ("2", "V-", PinKind::Power, [0.0, -100.0], [0.0, -300.0]),
        ("3", "+", PinKind::Input, [-200.0, -100.0], [-400.0, -100.0]),
        ("4", "-", PinKind::Input, [-200.0, 100.0], [-400.0, 100.0]),
        ("5", "V+", PinKind::Power, [0.0, 100.0], [0.0, 300.0]),
    ] {
        b.pin(n, name, kind, base, at);
        let vertical = base[0] == at[0];
        let mid = [(base[0] + at[0]) / 2.0, (base[1] + at[1]) / 2.0];
        if vertical {
            b.text([mid[0] + 10.0, mid[1]], n, 40.0, INK, 3);
        } else {
            b.text([mid[0], mid[1] + 10.0], n, 40.0, INK, 1);
        }
        if kind == PinKind::Input {
            b.text([base[0] + 25.0, base[1]], name, 60.0, INK, 3);
        }
    }
    b.finish("U", "", value)
}

fn crystal(value: &str) -> LibSymbol {
    let mut b = Build::new(0);
    let case = SchGeom::Rect {
        min: [-100.0, -100.0],
        max: [100.0, 100.0],
        r: [0.0, 0.0],
    };
    b.shape(case, true);
    b.line(&[[-100.0, 0.0], [-40.0, 0.0]]);
    b.line(&[[40.0, 0.0], [100.0, 0.0]]);
    for x in [-40.0, 40.0] {
        b.line(&[[x, -50.0], [x, 50.0]]);
    }
    let quartz = SchGeom::Rect {
        min: [-20.0, -60.0],
        max: [20.0, 60.0],
        r: [0.0, 0.0],
    };
    b.shape(quartz, false);
    b.pin("1", "X1", PASSIVE, [-100.0, 0.0], [-200.0, 0.0]);
    b.pin("3", "X2", PASSIVE, [100.0, 0.0], [200.0, 0.0]);
    b.pin("2", "GND", PASSIVE, [-100.0, -100.0], [-100.0, -200.0]);
    b.pin("4", "GND", PASSIVE, [100.0, -100.0], [100.0, -200.0]);
    b.finish("Y", "", value)
}

fn test_point() -> LibSymbol {
    let mut b = Build::new(0);
    circle(&mut b, [0.0, 30.0], 30.0);
    b.pin("1", "TP", PASSIVE, [0.0, 0.0], [0.0, -100.0]);
    b.finish("TP", "", "")
}

/// A box of `n` pins named by their numbers: down the left and up the
/// right as the package has them, or all on the left for one row.
fn numbered(n: usize, one_row: bool) -> Option<LibSymbol> {
    let left = if one_row { n } else { n.div_ceil(2) };
    let pin = |k: usize, side: char| format!("{k}:{k}:{side}:passive");
    let mut v: Vec<String> = (1..=left).map(|k| pin(k, 'L')).collect();
    v.extend((left + 1..=n).rev().map(|k| pin(k, 'R')));
    ic_box(&v.join(","), 0, "").ok()
}

/// The two-row header's box: odd pins left, even pins right.
fn zigzag(n: usize) -> Option<LibSymbol> {
    let v: Vec<String> = (1..=n)
        .map(|k| {
            let side = if k % 2 == 1 { 'L' } else { 'R' };
            format!("{k}:{k}:{side}:passive")
        })
        .collect();
    ic_box(&v.join(","), 0, "").ok()
}

/// The symbols, each with a footprint of [`footprints`].
pub fn symbols() -> SymbolLib {
    let mut v = Vec::new();
    for (code, ..) in RES {
        let (name, fp) = (format!("Resistor {code}"), format!("R{code}"));
        v.push(named(
            two_pin('R', 0, "10k"),
            "R",
            &name,
            "10k",
            &fp,
            "Resistor",
        ));
    }
    for (code, ..) in CAP {
        let (name, fp) = (format!("Capacitor {code}"), format!("C{code}"));
        v.push(named(
            two_pin('C', 0, "100n"),
            "C",
            &name,
            "100n",
            &fp,
            "Capacitor",
        ));
    }
    let mut polar = two_pin('C', 0, "10u");
    let mut b = Build::new(0);
    b.line(&[[-60.0, 40.0], [-30.0, 40.0]]);
    b.line(&[[-45.0, 25.0], [-45.0, 55.0]]);
    polar.drawing.shapes.append(&mut b.d.shapes);
    v.push(named(
        polar,
        "C",
        "Capacitor, tantalum",
        "10u",
        "CP-3528",
        "Polarised capacitor, + is pin 1",
    ));
    for (code, ..) in &CAP[1..4] {
        let (name, fp) = (format!("Inductor {code}"), format!("L{code}"));
        v.push(named(
            two_pin('L', 0, "10u"),
            "L",
            &name,
            "10u",
            &fp,
            "Inductor",
        ));
    }
    v.push(named(
        two_pin('L', 0, "600R"),
        "FB",
        "Ferrite bead 0603",
        "600R",
        "L0603",
        "Ferrite bead",
    ));
    for (kind, value, fp) in [
        ("Diode", "1N4148W", "SOD-123"),
        ("Schottky", "B5819W", "SOD-123"),
        ("Zener", "BZT52C3V3", "SOD-123"),
        ("LED", "Green", "LED0603"),
    ] {
        let what = format!("{kind}, cathode is pin 1");
        v.push(named(diode(kind, value), "D", kind, value, fp, &what));
    }
    for (s, name, value) in [
        (bjt(true, "MMBT3904"), "NPN", "MMBT3904"),
        (bjt(false, "MMBT3906"), "PNP", "MMBT3906"),
        (mosfet(true, "2N7002"), "N-MOSFET", "2N7002"),
        (mosfet(false, "BSS84"), "P-MOSFET", "BSS84"),
    ] {
        let what = format!("{name} transistor, SOT-23");
        v.push(named(s, "Q", name, value, "SOT-23", &what));
    }
    v.push(named(
        opamp("LMV321"),
        "U",
        "Op amp",
        "LMV321",
        "SOT-23-5",
        "Single op amp; check the pinout, makers differ",
    ));
    // The names differ from the IC box's own only in their pins.
    let ldo = "3:VIN:L:pwr,1:GND:B:pwr,2:VOUT:R:pwr,4:VOUT:R:pwr";
    if let Ok(s) = ic_box(ldo, 0, "AMS1117-3.3") {
        v.push(named(
            s,
            "U",
            "Regulator SOT-223",
            "AMS1117-3.3",
            "SOT-223",
            "Linear regulator, ground 1, output 2 and tab, input 3",
        ));
    }
    let ldo = "1:VIN:L:pwr,3:EN:L:in,2:GND:B:pwr,5:VOUT:R:pwr,4:NC:R:passive";
    if let Ok(s) = ic_box(ldo, 0, "TLV70033") {
        v.push(named(
            s,
            "U",
            "Regulator SOT-23-5",
            "TLV70033",
            "SOT-23-5",
            "Linear regulator with enable",
        ));
    }
    v.push(named(
        crystal("25MHz"),
        "Y",
        "Crystal 3225",
        "25MHz",
        "XTAL-3225",
        "Crystal, case on pins 2 and 4",
    ));
    v.push(named(
        test_point(),
        "TP",
        "Test point",
        "",
        "TP-1.0",
        "Test point, 1 mm",
    ));
    for n in 1..=10 {
        if let Some(s) = numbered(n, true) {
            let (name, fp) = (format!("Header 1x{n}"), format!("HDR-1x{n}-2.54"));
            v.push(named(s, "J", &name, "", &fp, "Pin header, 2.54 mm"));
        }
    }
    for n in [4, 6, 8, 10, 14, 20] {
        if let Some(s) = zigzag(n) {
            let per = n / 2;
            let (name, fp) = (format!("Header 2x{per}"), format!("HDR-2x{per}-2.54"));
            v.push(named(s, "J", &name, "", &fp, "Pin header, 2.54 mm"));
        }
    }
    for (n, fp) in [
        (6, "SOT-23-6"),
        (8, "SOIC-8"),
        (14, "SOIC-14"),
        (16, "SOIC-16"),
        (14, "TSSOP-14"),
        (16, "TSSOP-16"),
        (20, "TSSOP-20"),
    ] {
        if let Some(s) = numbered(n, false) {
            let what = "An IC with its pins by number, to wire up";
            v.push(named(s, "U", &format!("IC {fp}"), "", fp, what));
        }
    }
    SymbolLib {
        name: NAME.into(),
        symbols: v,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeSet, HashSet};

    /// Every symbol has its footprint, and the pads are the pins.
    #[test]
    fn pins_and_pads_agree() {
        let (lib, fps) = (symbols(), footprints());
        let names: HashSet<&str> = lib.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names.len(), lib.symbols.len());
        let names: HashSet<&str> = fps.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names.len(), fps.len());
        for s in &lib.symbols {
            let f = fps
                .iter()
                .find(|f| f.name == s.symbol.footprint)
                .unwrap_or_else(|| panic!("{}: no {}", s.name, s.symbol.footprint));
            let pins: BTreeSet<&str> = (s.drawing.pins.iter().map(|p| p.number.as_str())).collect();
            let pads: BTreeSet<&str> = f.pads.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(pins, pads, "{}", s.name);
            // Pin ends on the 100 mil grid, so wires meet them.
            for p in &s.drawing.pins {
                assert!(
                    p.at.iter().all(|v| v % 100.0 == 0.0),
                    "{} {:?}",
                    s.name,
                    p.at
                );
            }
            let des = &s.symbol.designator;
            assert!(s.drawing.texts.iter().any(|t| &t.text == des), "{}", s.name);
        }
    }

    /// The pads of a footprint do not touch each other.
    #[test]
    fn pads_keep_apart() {
        for f in footprints() {
            assert!(!f.pads.is_empty(), "{}", f.name);
            for (i, a) in f.pads.iter().enumerate() {
                for b in &f.pads[i + 1..] {
                    let gap = |p: Length, q: Length, s: Length, t: Length| {
                        (p.mm() - q.mm()).abs() - (s.mm() + t.mm()) / 2.0
                    };
                    let x = gap(a.at.x, b.at.x, a.size_x, b.size_x);
                    let y = gap(a.at.y, b.at.y, a.size_y, b.size_y);
                    assert!(x.max(y) > 0.14, "{} {} {}", f.name, a.name, b.name);
                }
            }
        }
    }
}
