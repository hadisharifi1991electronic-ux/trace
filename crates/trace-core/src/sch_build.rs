//! Building sheets by script: the commands `trace schedit` and the app's
//! Run Script `[sch]` section add to `sch_script` for drawing a circuit
//! from nothing. Positions in mil, y up; SHEET is a sheet's file name.
//!
//! - `part REF SHEET X Y [r90|r180|r270] | KIND [VALUE]`: a new part
//!   centred at X, Y. KIND is `R`, `C`, `L` or `D` (drawn here: two pins,
//!   1 left and 2 right before turning; a diode's 1 is the cathode), a
//!   designator already on the sheets (its symbol is copied), or
//!   `box N:NAME[:SIDE[:TYPE]],...` (an IC box: SIDE L, R, T or B, TYPE
//!   in, out, io, pwr, oc, passive...).
//! - `wire SHEET X1 Y1 X2 Y2 [X3 Y3 ...]`: a wire.
//! - `label SHEET X Y | NET`: a net label.
//! - `net NET REF.PIN...`: a short wire out of each pin (by number or
//!   name) ending in a label NET, so the pins join by name.

use crate::schematic::{
    Drawing, LibSymbol, PinKind, Pt, SchGeom, SchPart, SchPin, SchShape, SchText, Symbol,
};
use crate::{SchFile, Sheet};

const BODY: [u8; 3] = [128, 0, 0];
const FILL: [u8; 3] = [255, 255, 176];
const INK: [u8; 3] = [0, 0, 0];
const NAVY: [u8; 3] = [0, 0, 128];

fn num(s: &str) -> Result<f64, String> {
    s.parse::<f64>().map_err(|_| format!("not a number: {s}"))
}

/// `p` turned `q` quarter turns counter-clockwise about the origin.
fn turn(p: Pt, q: u8) -> Pt {
    match q % 4 {
        0 => p,
        1 => [-p[1], p[0]],
        2 => [-p[0], -p[1]],
        _ => [p[1], -p[0]],
    }
}

/// Builds a one-part symbol drawn in its own frame and turned `q`.
pub(crate) struct Build {
    pub d: Drawing,
    q: u8,
}

impl Build {
    pub fn new(q: u8) -> Build {
        Build {
            d: Drawing::default(),
            q,
        }
    }
    pub fn shape(&mut self, geom: SchGeom, fill: bool) {
        let q = self.q;
        let geom = match geom {
            SchGeom::Line(v) => SchGeom::Line(v.into_iter().map(|p| turn(p, q)).collect()),
            SchGeom::Poly(v) => SchGeom::Poly(v.into_iter().map(|p| turn(p, q)).collect()),
            SchGeom::Rect { min, max, r } => {
                let (a, b) = (turn(min, q), turn(max, q));
                SchGeom::Rect {
                    min: [a[0].min(b[0]), a[1].min(b[1])],
                    max: [a[0].max(b[0]), a[1].max(b[1])],
                    r,
                }
            }
            SchGeom::Arc { c, r, start, end } => SchGeom::Arc {
                c: turn(c, q),
                r: if q % 2 == 1 { [r[1], r[0]] } else { r },
                start: start + 90.0 * q as f64,
                end: end + 90.0 * q as f64,
            },
        };
        self.d.shapes.push(SchShape {
            geom,
            width: 0.0,
            stroke: Some(if fill { BODY } else { INK }),
            fill: fill.then_some(FILL),
            dashed: false,
            part: Some(0),
            wire: None,
            tag: None,
        });
    }
    pub fn line(&mut self, pts: &[Pt]) {
        self.shape(SchGeom::Line(pts.to_vec()), false);
    }
    /// A text at `at` (in the turned frame, not turned itself).
    pub fn text(&mut self, at: Pt, text: &str, size: f64, color: [u8; 3], just: u8) {
        self.d.texts.push(SchText {
            at,
            text: text.to_string(),
            size,
            color,
            rot: 0,
            just,
            bold: false,
            italic: false,
            wrap: None,
            part: Some(0),
        });
    }
    /// A pin from `base` on the body out to `at`, drawn as a line.
    pub fn pin(&mut self, number: &str, name: &str, kind: PinKind, base: Pt, at: Pt) {
        self.line(&[base, at]);
        let (base, at) = (turn(base, self.q), turn(at, self.q));
        self.d.pins.push(SchPin {
            at,
            base,
            part: 0,
            name: name.to_string(),
            number: number.to_string(),
            kind,
        });
    }
    pub fn finish(mut self, prefix: &str, lib: &str, value: &str) -> LibSymbol {
        let mut lo = [f64::MAX; 2];
        let mut hi = [f64::MIN; 2];
        for p in &self.d.pins {
            for q in [p.at, p.base] {
                lo = [lo[0].min(q[0]), lo[1].min(q[1])];
                hi = [hi[0].max(q[0]), hi[1].max(q[1])];
            }
        }
        // A box reaches past its pins.
        for s in &self.d.shapes {
            if let SchGeom::Rect { min, max, .. } = &s.geom {
                lo = [lo[0].min(min[0]), lo[1].min(min[1])];
                hi = [hi[0].max(max[0]), hi[1].max(max[1])];
            }
        }
        let des = format!("{prefix}?");
        // Designator and value beside the body, on its long side.
        let (a, b, just) = if hi[0] - lo[0] >= hi[1] - lo[1] {
            (
                [0.0, hi[1].max(40.0) + 20.0],
                [0.0, lo[1].min(-40.0) - 20.0],
                (1, 7),
            )
        } else {
            (
                [hi[0].max(40.0) + 20.0, 20.0],
                [hi[0].max(40.0) + 20.0, -20.0],
                (0, 6),
            )
        };
        self.text(a, &des, 60.0, NAVY, just.0);
        if !value.is_empty() {
            self.text(b, value, 60.0, NAVY, just.1);
        }
        self.d.parts.push(SchPart {
            designator: des.clone(),
            symbol: 0,
            min: lo,
            max: hi,
            gate: 0,
        });
        LibSymbol {
            name: lib.to_string(),
            part: 1,
            parts: 1,
            symbol: Symbol {
                designator: des,
                library_ref: lib.to_string(),
                description: String::new(),
                value: Some(value.to_string()).filter(|v| !v.is_empty()),
                pins: self.d.pins.len(),
                footprint: String::new(),
            },
            drawing: self.d,
        }
    }
}

/// A resistor, capacitor, inductor or diode, 400 mil pin to pin.
pub(crate) fn two_pin(kind: char, q: u8, value: &str) -> LibSymbol {
    let mut b = Build::new(q);
    let (l, r) = ([-100.0, 0.0], [100.0, 0.0]);
    match kind {
        'R' => b.shape(
            SchGeom::Rect {
                min: [-100.0, -30.0],
                max: [100.0, 30.0],
                r: [0.0, 0.0],
            },
            true,
        ),
        'C' => {
            b.line(&[l, [-15.0, 0.0]]);
            b.line(&[[15.0, 0.0], r]);
            b.line(&[[-15.0, -60.0], [-15.0, 60.0]]);
            b.line(&[[15.0, -60.0], [15.0, 60.0]]);
        }
        'L' => {
            for k in 0..4 {
                b.shape(
                    SchGeom::Arc {
                        c: [-75.0 + 50.0 * k as f64, 0.0],
                        r: [25.0, 25.0],
                        start: 0.0,
                        end: 180.0,
                    },
                    false,
                );
            }
        }
        _ => {
            b.line(&[l, [-40.0, 0.0]]);
            b.line(&[[40.0, 0.0], r]);
            b.shape(
                SchGeom::Poly(vec![[-40.0, -40.0], [-40.0, 40.0], [40.0, 0.0]]),
                false,
            );
            b.line(&[[40.0, -40.0], [40.0, 40.0]]);
        }
    }
    let (lib, n1, n2) = match kind {
        'R' => ("Resistor", "1", "2"),
        'C' => ("Capacitor", "1", "2"),
        'L' => ("Inductor", "1", "2"),
        _ => ("Diode", "K", "A"),
    };
    // A diode's cathode (pin 1) is on the bar's side, the right.
    let (left, right) = if kind == 'D' {
        (("2", n2), ("1", n1))
    } else {
        (("1", n1), ("2", n2))
    };
    fn name(n: &str) -> &str {
        if n.parse::<u32>().is_ok() {
            ""
        } else {
            n
        }
    }
    b.pin(left.0, name(left.1), PinKind::Passive, l, [-200.0, 0.0]);
    b.pin(right.0, name(right.1), PinKind::Passive, r, [200.0, 0.0]);
    let prefix = &kind.to_string();
    b.finish(prefix, lib, value)
}

/// An IC box from `N:NAME[:SIDE[:TYPE]],...`.
pub(crate) fn ic_box(list: &str, q: u8, value: &str) -> Result<LibSymbol, String> {
    let mut pins = Vec::new();
    for item in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let f: Vec<&str> = item.split(':').collect();
        let (n, name) = (f[0], f.get(1).copied().unwrap_or(f[0]));
        let kind = f
            .get(3)
            .map(|t| crate::symbol::pin_kind_from(t).ok_or(format!("pin type {t}?")))
            .transpose()?
            .unwrap_or(PinKind::Passive);
        let side = match f.get(2).map(|s| s.to_ascii_uppercase()) {
            Some(s) if ["L", "R", "T", "B"].contains(&s.as_str()) => s.chars().next().unwrap(),
            Some(s) => return Err(format!("side {s}? (L, R, T or B)")),
            None if matches!(kind, PinKind::Input | PinKind::Power) => 'L',
            None if pins.len() % 2 == 0 => 'L',
            None => 'R',
        };
        pins.push((n.to_string(), name.to_string(), side, kind));
    }
    if pins.is_empty() {
        return Err("box: no pins".into());
    }
    let count = |c: char| pins.iter().filter(|p| p.2 == c).count() as f64;
    let longest = |c: char| {
        pins.iter()
            .filter(|p| p.2 == c)
            .map(|p| p.1.len())
            .max()
            .unwrap_or(0) as f64
    };
    // Body: names 40 mil a letter on each side, a pin each 100 mil.
    let w = ((longest('L') + longest('R')) * 40.0 + 200.0)
        .max(count('T').max(count('B')) * 100.0 + 200.0);
    let w = (w / 200.0).ceil() * 200.0;
    let h = (count('L').max(count('R')) * 100.0 + 100.0).max(200.0);
    let h = (h / 200.0).ceil() * 200.0;
    let (x0, y0) = (-w / 2.0, h / 2.0);
    let mut b = Build::new(q);
    b.shape(
        SchGeom::Rect {
            min: [-w / 2.0, -h / 2.0],
            max: [w / 2.0, h / 2.0],
            r: [0.0, 0.0],
        },
        true,
    );
    let mut k = [0.0f64; 4];
    for (n, name, side, kind) in &pins {
        let i = "LRTB".find(*side).unwrap();
        k[i] += 1.0;
        let (base, at, inner, just) = match side {
            'L' => {
                let y = y0 - 100.0 * k[i];
                ([x0, y], [x0 - 200.0, y], [x0 + 20.0, y], 3)
            }
            'R' => {
                let y = y0 - 100.0 * k[i];
                ([-x0, y], [-x0 + 200.0, y], [-x0 - 20.0, y], 5)
            }
            'T' => {
                let x = x0 + 100.0 * k[i];
                ([x, y0], [x, y0 + 200.0], [x, y0 - 20.0], 7)
            }
            _ => {
                let x = x0 + 100.0 * k[i];
                ([x, -y0], [x, -y0 - 200.0], [x, -y0 + 20.0], 1)
            }
        };
        b.pin(n, name, *kind, base, at);
        // Name inside the body, number on the pin.
        let (inner, mid) = (
            turn(inner, q),
            turn([(base[0] + at[0]) / 2.0, (base[1] + at[1]) / 2.0 + 10.0], q),
        );
        let just = if q.is_multiple_of(2) { just } else { 4 };
        b.text(inner, name, 50.0, INK, just);
        b.text(mid, n, 40.0, INK, 1);
    }
    Ok(b.finish("U", "IC", value))
}

fn sheet_mut<'a>(file: &'a mut SchFile, name: &str) -> Result<&'a mut Sheet, String> {
    file.sheets
        .iter_mut()
        .find(|s| {
            s.file.eq_ignore_ascii_case(name)
                || s.file
                    .rsplit_once('.')
                    .is_some_and(|(a, _)| a.eq_ignore_ascii_case(name))
        })
        .map(|s| &mut s.sheet)
        .ok_or_else(|| format!("no sheet {name}"))
}

/// Part `des`'s drawn symbol, copied from any sheet, centred on 0,0.
fn copied(file: &SchFile, des: &str) -> Option<LibSymbol> {
    for sv in &file.sheets {
        let s = &sv.sheet;
        let Some(i) = s.drawing.parts.iter().position(|p| p.designator == des) else {
            continue;
        };
        let p = &s.drawing.parts[i];
        let c = [(p.min[0] + p.max[0]) / 2.0, (p.min[1] + p.max[1]) / 2.0];
        let mut d = Drawing::default();
        d.paste_part(&s.drawing, i, [-c[0], -c[1]], des)?;
        let mut symbol = s.symbols.get(p.symbol).cloned().unwrap_or_default();
        symbol.designator = des.to_string();
        return Some(LibSymbol {
            name: symbol.library_ref.clone(),
            part: 1,
            parts: 1,
            symbol,
            drawing: d,
        });
    }
    None
}

/// Runs one of the commands above; `None` when `cmd` is not one.
pub fn command(file: &mut SchFile, cmd: &str, line: &str) -> Option<Result<String, String>> {
    let (head, tail) = match line.split_once('|') {
        Some((h, t)) => (h, Some(t.trim())),
        None => (line, None),
    };
    let a: Vec<&str> = head.split_whitespace().skip(1).collect();
    Some(match cmd {
        "part" => part(file, &a, tail),
        "wire" => wire(file, &a),
        "label" => (|| {
            let net = tail
                .filter(|t| !t.is_empty())
                .ok_or("label SHEET X Y | NET")?;
            let [s, x, y] = a[..] else {
                return Err("label SHEET X Y | NET".into());
            };
            let at = [num(x)?, num(y)?];
            sheet_mut(file, s)?.drawing.add_label(at, net);
            Ok(format!("label {net} at {x}, {y}"))
        })(),
        "net" => net(file, &a),
        _ => return None,
    })
}

fn part(file: &mut SchFile, a: &[&str], tail: Option<&str>) -> Result<String, String> {
    let usage = "part REF SHEET X Y [r90|r180|r270] | KIND [VALUE]";
    let &[des, sheet, x, y] = a.first_chunk::<4>().ok_or(usage)?;
    let rest = &a[4..];
    let q = match rest.first().copied() {
        None | Some("r0") => 0,
        Some("r90") => 1,
        Some("r180") => 2,
        Some("r270") => 3,
        Some(o) => return Err(format!("turn {o}? (r90, r180 or r270)")),
    };
    let tail = tail.filter(|t| !t.is_empty()).ok_or(usage)?;
    let (kind, value) = tail.split_once(char::is_whitespace).unwrap_or((tail, ""));
    let value = value.trim();
    if file
        .sheets
        .iter()
        .any(|s| s.sheet.drawing.parts.iter().any(|p| p.designator == des))
    {
        return Err(format!("{des} is already on the sheets"));
    }
    let lib = if let Some(list) = kind.strip_prefix("box") {
        let list = if list.is_empty() { value } else { list };
        ic_box(list.trim(), q, "")?
    } else if let Some(l) = copied(file, kind) {
        if q != 0 {
            return Err("a copied symbol can't be turned yet".into());
        }
        l
    } else {
        match kind.to_ascii_uppercase().as_str() {
            k @ ("R" | "C" | "L" | "D") => two_pin(k.chars().next().unwrap(), q, value),
            _ => {
                return Err(format!(
                    "no part or kind {kind} (R, C, L, D, box or a designator)"
                ))
            }
        }
    };
    let at = [num(x)?, num(y)?];
    let s = sheet_mut(file, sheet)?;
    let i = s.place_symbol(&lib, at, des).ok_or("could not place")?;
    if !kind.starts_with("box") && !value.is_empty() && copied_kind(kind) {
        s.set_value(i, value);
    }
    Ok(format!("{des} ({}) on {sheet} at {x}, {y}", lib.name))
}

/// Whether KIND names a part to copy (its value is set after placing).
fn copied_kind(kind: &str) -> bool {
    !matches!(kind.to_ascii_uppercase().as_str(), "R" | "C" | "L" | "D")
}

fn wire(file: &mut SchFile, a: &[&str]) -> Result<String, String> {
    let usage = "wire SHEET X1 Y1 X2 Y2 [X3 Y3 ...]";
    let (sheet, xy) = a.split_first().ok_or(usage)?;
    if xy.len() < 4 || xy.len() % 2 == 1 {
        return Err(usage.into());
    }
    let pts = xy
        .chunks(2)
        .map(|c| Ok([num(c[0])?, num(c[1])?]))
        .collect::<Result<Vec<Pt>, String>>()?;
    let n = pts.len();
    sheet_mut(file, sheet)?
        .drawing
        .add_wire(pts)
        .ok_or("wire: points all in one place")?;
    Ok(format!("wire on {sheet}, {n} points"))
}

fn net(file: &mut SchFile, a: &[&str]) -> Result<String, String> {
    let usage = "net NET REF.PIN...";
    let (name, pins) = a.split_first().ok_or(usage)?;
    if pins.is_empty() {
        return Err(usage.into());
    }
    for rp in pins {
        let (des, pin) = rp.rsplit_once('.').ok_or(format!("{rp}: REF.PIN"))?;
        let mut hit = false;
        for sv in file.sheets.iter_mut() {
            let d = &mut sv.sheet.drawing;
            let Some(i) = d.parts.iter().position(|p| p.designator == des) else {
                continue;
            };
            let Some(p) = d
                .pins
                .iter()
                .find(|p| p.part == i as u32 && p.number == pin)
                .or_else(|| {
                    d.pins
                        .iter()
                        .find(|p| p.part == i as u32 && p.name.eq_ignore_ascii_case(pin))
                })
            else {
                continue;
            };
            let (dx, dy) = (p.at[0] - p.base[0], p.at[1] - p.base[1]);
            let l = dx.hypot(dy).max(1e-9);
            let end = [p.at[0] + 100.0 * dx / l, p.at[1] + 100.0 * dy / l];
            let at = p.at;
            d.add_wire(vec![at, end]);
            d.add_label(end, name);
            hit = true;
            break;
        }
        if !hit {
            return Err(format!("no pin {rp}"));
        }
    }
    Ok(format!("net {name}: {} pins", pins.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::SavedSheet;

    #[test]
    fn builds_a_divider() {
        let mut f = SchFile {
            sheets: vec![SavedSheet {
                file: "main.SchDoc".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let script = "part R1 main 1000 1000 | R 10k\n\
                      part R2 main 1000 600 r90 | R 4k7\n\
                      part U1 main 2000 1000 | box 1:VIN:L:pwr,2:GND:B,3:OUT:R:out\n\
                      net VIN R1.1 U1.VIN\n\
                      net MID R1.2 R2.2\n\
                      net GND R2.1 U1.2\n\
                      wire main 0 0 100 0\n\
                      label main 100 0 | VIN";
        let log = crate::sch_script::run(&mut f, script).unwrap();
        assert_eq!(log.len(), 8, "{log:?}");
        let d = &f.sheets[0].sheet.drawing;
        assert_eq!(d.parts.len(), 3);
        assert_eq!(f.sheets[0].sheet.symbols.len(), 3);
        let net_of = |des: &str, pin: &str| {
            let i = d.parts.iter().position(|p| p.designator == des).unwrap();
            let k = d
                .pins
                .iter()
                .position(|p| p.part == i as u32 && p.number == pin)
                .unwrap();
            d.nets
                .iter()
                .find(|n| n.pins.contains(&(k as u32)))
                .and_then(|n| n.name.clone())
        };
        assert_eq!(net_of("R1", "1").as_deref(), Some("VIN"));
        assert_eq!(net_of("U1", "1").as_deref(), Some("VIN"));
        assert_eq!(net_of("R2", "2").as_deref(), Some("MID"));
        assert_eq!(net_of("U1", "2").as_deref(), Some("GND"));
        // R2 turned: pins one above the other.
        let i = d.parts.iter().position(|p| p.designator == "R2").unwrap();
        let p: Vec<_> = d.pins.iter().filter(|p| p.part == i as u32).collect();
        assert!((p[0].at[0] - p[1].at[0]).abs() < 1e-9);
        // The value shows.
        assert!(d.texts.iter().any(|t| t.text == "4k7"));
        assert!(d.texts.iter().any(|t| t.text == "U1"));
        assert!(crate::sch_script::run(&mut f, "part R1 main 0 0 | R").is_err());
    }
}
