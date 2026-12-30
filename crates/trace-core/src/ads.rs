//! Networks for Keysight ADS: one .bat, started by a double click, that
//! finds ADS's own Python (ADS 2023 Update 2 and later), simulates the
//! netlist, says how that compares with Trace and draws the schematic.
//!
//! The file is both a batch file and the Python program it starts: `ads.py`,
//! or `ads_pull.py` for a load pull, with `ads_head.py` in either.

use crate::amp;
use crate::loadpull::{self, Point};
use crate::matching::{Kind, Made};
use crate::reflectless::wave;
use faer::c64;
use std::fmt::Write;

/// To Python, the batch part is a string; to cmd, its first line a remark.
const BATCH: &str = r#"@echo off
rem = r"""
setlocal
set "HOME_ADS="
if defined HPEESOF_DIR if exist "%HPEESOF_DIR%\tools\python\python.exe" set "HOME_ADS=%HPEESOF_DIR%"
if defined HOME_ADS goto run
for /d %%R in ("%ProgramFiles%\Keysight" "%SystemDrive%\Keysight" "D:\Keysight" "D:\Program Files\Keysight" "%ProgramFiles%\Agilent") do (
  for /d %%D in ("%%~R\ADS*") do if exist "%%~D\tools\python\python.exe" set "HOME_ADS=%%~D"
)
if defined HOME_ADS goto run
echo No ADS with its own Python was found (it comes with ADS 2023 Update 2 and later).
pause
exit /b 1
:run
set "HPEESOF_DIR=%HOME_ADS%"
set "PATH=%HOME_ADS%\bin;%PATH%"
"%HOME_ADS%\tools\python\python.exe" -x "%~f0"
pause
exit /b
"""
"#;

struct Row {
    f: f64,
    /// S11, S21, S12, S22.
    s: [c64; 4],
    source: c64,
    load: c64,
}

/// A name ADS takes for a cell and a library.
fn plain(name: &str) -> String {
    let t: String = (name.chars())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let t = t.trim_matches('_');
    if t.starts_with(|c: char| c.is_ascii_alphabetic()) {
        t.into()
    } else {
        format!("Trace_{t}").trim_end_matches('_').into()
    }
}

/// From the source to the load, as Python lists.
fn parts(m: &Made, o: &mut String) {
    for p in m.parts.iter().rev() {
        let q = match p.kind {
            Kind::SeriesL | Kind::ShuntL => m.ask.ql,
            _ => m.ask.qc,
        };
        let _ = if p.kind.lumped() {
            writeln!(o, "    (\"{:?}\", {:.9}, {q}),", p.kind, p.v)
        } else {
            let laid = match m.laid(p) {
                Some([w, l, full]) => format!("{w:.6}, {l:.6}, {full:.6}"),
                None => "None, None, None".into(),
            };
            writeln!(o, "    (\"{:?}\", {:.6}, {:.6}, {laid}),", p.kind, p.z, p.v)
        };
    }
}

fn script(
    name: &str,
    z0: f64,
    m: &Made,
    band: [f64; 2],
    parts: &str,
    device: Option<&str>,
    rows: &[Row],
) -> String {
    let s = &m.ask.sub;
    let (a, b) = (rows[0].f, rows[rows.len() - 1].f);
    let mut d = format!(
        "NAME = \"{}\"\nZ0 = {z0}\nMIDDLE = {:.9}\nBAND = ({}, {})\nSWEEP = ({a:.9}, {b:.9}, {:.9})  # GHz, GHz, MHz\n",
        plain(name),
        m.ask.mid(),
        band[0],
        band[1],
        (b - a) * 1e3 / (rows.len() - 1).max(1) as f64,
    );
    d += &laminate(s);
    d += "# From port 1 to port 2: a coil's nH or a capacitor's pF, and quality; a line's\n\
          # ohm and degrees at MIDDLE, its width, its length and that with its open end, mm.\n";
    let _ = write!(d, "PARTS = [\n{parts}]\n");
    match device {
        Some(t) => {
            let _ = writeln!(d, "DEVICE = \"\"\"{t}\"\"\"");
        }
        None => d += "DEVICE = None\n",
    }
    d += "# GHz, then S11, S21, S12, S22, the source and the load (ohm): real, imaginary.\nTRACE = [\n";
    for r in rows {
        let _ = write!(d, "    ({:.9}", r.f);
        for v in r.s.iter().chain([&r.source, &r.load]) {
            let _ = write!(d, ", {:.7}, {:.7}", v.re, v.im);
        }
        d += "),\n";
    }
    d += "]\n";
    file(include_str!("ads.py"), &d)
}

fn file(body: &str, data: &str) -> String {
    let body =
        // (On Windows git may give the templates with CRLF.)
        (body.replace("#HEAD#", include_str!("ads_head.py").trim_end())).replace("#DATA#", data.trim_end());
    (BATCH.to_string() + &body)
        .replace("\r\n", "\n")
        .replace('\n', "\r\n")
}

fn laminate(s: &crate::filter_line::Sub) -> String {
    format!(
        "LAMINATE = {{\"strip\": {}, \"er\": {}, \"tand\": {}, \"h\": {}, \"t\": {}, \"rough\": {}}}  # mm\n",
        if s.strip { "True" } else { "False" },
        s.er,
        s.tand,
        s.h,
        s.t,
        s.rough * 1e-3,
    )
}

/// Flat copper between planes (or over one) for Momentum: its outlines, the
/// ports' places with the way out of the board in degrees, the band, and
/// Trace's S from port 1, dB.
pub struct Flat<'a> {
    pub sub: &'a crate::filter_line::Sub,
    pub z0: f64,
    pub metal: Vec<Vec<[f64; 2]>>,
    pub ports: Vec<[f64; 3]>,
    pub band: [f64; 2],
    pub seen: Vec<(f64, Vec<f64>)>,
}

/// A .bat that draws it in ADS, solves it with Momentum and compares.
pub fn momentum(a: &Flat, name: &str) -> String {
    let mut d = format!(
        "NAME = \"{}\"\nZ0 = {}  # ohm\nMIDDLE = {:.4}  # GHz\nBAND = ({}, {})  # GHz\n",
        plain(name),
        a.z0,
        (a.band[0] * a.band[1]).sqrt(),
        a.band[0],
        a.band[1],
    );
    d += &laminate(a.sub);
    d += "# Where each port is, mm, and the way out of the board, degrees.\nPORTS = [\n";
    for [x, y, way] in &a.ports {
        let _ = writeln!(d, "    ({x:.4}, {y:.4}, {way}),");
    }
    d += "]\n# The copper's outlines, mm.\nMETAL = [\n";
    for m in &a.metal {
        d += "    [";
        for (i, p) in m.iter().enumerate() {
            d += if i > 0 && i % 6 == 0 { "\n     " } else { "" };
            let _ = write!(d, "({:.4}, {:.4}), ", p[0], p[1]);
        }
        d += "],\n";
    }
    d += "]\n";
    let mut t = String::from("# What Trace has: GHz, then S11, S21... in dB.\nTRACE = [\n");
    for (f, s) in &a.seen {
        let s: Vec<String> = s.iter().map(|v| format!("{v:.3}")).collect();
        let _ = writeln!(t, "    ({f:.4}, [{}]),", s.join(", "));
    }
    t += "]\n";
    let job = include_str!("ads_em_job.py").replace("#DATA#", d.trim_end());
    let body = include_str!("ads_em.py").replace("#JOB#", job.trim_end());
    file(&body, &(d + &t))
}

/// The device's parts as an ADS netlist, between `collector`, `base` and 0.
fn device(d: &loadpull::Device) -> String {
    let place = |n: &String| match d.pins.iter().position(|p| p == n) {
        Some(0) => "collector".into(),
        Some(1) => "base".into(),
        Some(_) => "0".into(),
        None => format!("x_{}", n.trim_start_matches('_')),
    };
    let mut o = String::new();
    for p in &d.parts {
        let (a, b) = (place(&p.at[0]), place(&p.at[1]));
        let _ = writeln!(o, "{0}:X_{1} {a} {b} {0}={2:e}", p.kind, p.name, p.v);
    }
    let [c, b, e] = [0, 1, 2].map(|i| place(&d.q[i]));
    let _ = writeln!(o, "TraceBJT:Q1 {c} {b} {e} Mode=1");
    o += "model TraceBJT BJT Tnom=25";
    for (n, v) in d.bjt.told() {
        let _ = write!(o, " {n}={v:e}");
    }
    o += " NPN=1 PNP=0 RbModel=1 Tlev=0 Tlevc=0\n";
    o
}

/// The load pull and the amplifier made from it, with what Trace has for
/// `loads` (their reflections and points) and for each carrier's drives.
pub fn pull(
    m: &loadpull::Made,
    loads: &[(c64, Point)],
    swept: &[(f64, Vec<Point>)],
    name: &str,
) -> String {
    let b = &m.pulled.bench;
    let mut d = format!(
        "NAME = \"{}\"\nMIDDLE = {:.9}  # GHz\nVCC, VBB, STEADY = {}, {:.9}, {}  # V, V, ohm before the base\n\
         DRIVE = {}  # dBm\nSOURCE = complex({:.9}, {:.9})  # ohm\n",
        plain(name),
        b.f,
        b.bias.vcc,
        b.vbb,
        b.steady,
        m.pulled.drive,
        m.pulled.source.re,
        m.pulled.source.im,
    );
    d += &laminate(&m.input.ask.sub);
    let _ = write!(
        d,
        "DEVICE = None\nDEVICE_PARTS = \"\"\"\n{}\"\"\"\n",
        device(&b.device)
    );
    d += "# From port 1 to the base and from the collector to port 2: a coil's nH or a\n\
          # capacitor's pF, and quality; a line's ohm and degrees at MIDDLE, its width,\n\
          # its length and that with its open end, mm.\n";
    for (n, side) in [("INPUT", &m.input), ("OUTPUT", &m.output)] {
        let mut p = String::new();
        parts(side, &mut p);
        let _ = write!(d, "{n} = [\n{p}]\n");
    }
    let told = |p: &Point| {
        format!(
            "{:.5}, {:.5}, {:.5}, {:.5}",
            p.out,
            p.gain,
            p.pae,
            p.ic * 1e3
        )
    };
    d += "# What Trace has: a load's reflection, power out (dBm), gain (dB), efficiency\n\
          # with the drive taken off (%), collector current (mA).\nLOADS = [\n";
    for (g, p) in loads {
        let _ = writeln!(d, "    ({:.9}, {:.9}, {}),", g.re, g.im, told(p));
    }
    d += "]\n# Each carrier (GHz) and its drives (dBm), the same after each.\nSWEPT = [\n";
    for (f, all) in swept {
        let _ = writeln!(d, "    ({f:.9}, [");
        for p in all {
            let _ = writeln!(d, "        ({}, {}),", p.drive, told(p));
        }
        d += "    ]),\n";
    }
    d += "]\n";
    file(include_str!("ads_pull.py"), &d)
}

/// A matching network, between ports of `z0`. Its lines' widths take a
/// second each to find.
pub fn matching(m: &Made, name: &str, z0: f64) -> String {
    let mut p = String::new();
    parts(m, &mut p);
    let rows: Vec<Row> = (m.swept().iter())
        .map(|a| {
            let [s11, s21, s22] = m.s(a.f, z0);
            Row {
                f: a.f,
                s: [s11, s21, s21, s22],
                source: m.ask.source.z(a.f),
                load: m.ask.load.z(a.f),
            }
        })
        .collect();
    script(name, z0, m, [m.ask.lo, m.ask.hi], &p, None, &rows)
}

/// Any RF circuit: simulated, and compared with Trace at every port.
pub fn circuit(c: &crate::circuit::Circuit, name: &str) -> Result<String, String> {
    let r = c.ads_rows()?;
    let p = c.swept()?;
    let n = p.first().map_or(0, |p| p.n);
    let text = |t: &str| t.replace('\\', "\\\\");
    let mut d = format!(
        "NAME = \"{}\"\nPORTS = {n}\nSWEEP = ({:.9}, {:.9}, {:.9})  # GHz, GHz, MHz\n",
        plain(name),
        c.lo,
        c.hi,
        ((c.hi - c.lo) * 1e3 / (p.len() - 1).max(1) as f64).max(1e-3),
    );
    d += &laminate(&c.sub);
    let _ = writeln!(d, "LAID = {}", if r.laid { "True" } else { "False" });
    let _ = writeln!(d, "ROWS = r\"\"\"\n{}\n\"\"\"", r.rows.join("\n"));
    d += "FILES = {\n";
    for (n, t) in &r.files {
        let _ = writeln!(d, "    \"{n}\": \"\"\"{}\"\"\",", text(t));
    }
    let _ = writeln!(d, "}}\nTRACE = r\"\"\"\n{}\"\"\"", {
        let mut t = String::new();
        for p in &p {
            let _ = write!(t, "{:.9}", p.f);
            for v in &p.s {
                let _ = write!(t, " {:.7} {:.7}", v.re, v.im);
            }
            t.push('\n');
        }
        t
    });
    Ok(file(include_str!("ads_circuit.py"), &d))
}

/// An amplifier: both networks and the transistor's own file between them,
/// with the resistor that steadies it, if it has one, already in that.
pub fn amplifier(m: &amp::Made, name: &str) -> String {
    let z0 = m.device.z0;
    let mut p = String::new();
    parts(&m.input, &mut p);
    p += "    (\"Device\",),\n";
    parts(&m.output, &mut p);
    let end = wave(z0, 0.0);
    let rows: Vec<Row> = (m.swept().iter())
        .map(|a| Row {
            f: a.f,
            s: [a.s[0], a.s[2], a.s[1], a.s[3]],
            source: end,
            load: end,
        })
        .collect();
    let band = [m.ask.lo, m.ask.hi];
    let device = m.device.touchstone();
    script(name, z0, &m.input, band, &p, Some(&device), &rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matching::{Ask, End, Part};

    /// Like the networks that were run in ADS 2026.
    #[test]
    fn templates_of_either_line_ending() {
        let of = |body: &str| file(body, "NAME = 1\n");
        assert_eq!(of("#HEAD#\r\nX\r\n"), of("#HEAD#\nX\n"));
        assert!(of("#HEAD#\r\n").contains("NAME = 1"));
    }

    /// Every outline and port is told, in what draws it and in what starts it.
    #[test]
    fn a_coupler_for_momentum() {
        let m = crate::coupler::design(&Default::default()).unwrap();
        let t = m.momentum("1 to 18", &m.own());
        assert!(t.starts_with("@echo off\r\n") && !t.contains("#DATA#") && !t.contains("#JOB#"));
        assert_eq!(t.matches("NAME = \"Trace_1_to_18\"").count(), 2);
        let ports = t.split("PORTS = [").nth(1).unwrap();
        assert_eq!(
            ports.split(']').next().unwrap().matches(", 180),").count(),
            2
        );
        // (Its Python is within a raw string of the other's.)
        let job = t.split("JOB = r'''").nth(1).unwrap();
        assert!(job.contains("def solve(") && job.matches("'''").count() == 1);
    }

    #[test]
    fn both_a_batch_file_and_python() {
        let part = |kind, v, z| Part { kind, v, z };
        let m = Made {
            ask: Ask {
                load: End::Fixed([15.0, 10.0]),
                ..Ask::default()
            },
            // From the load to the source.
            parts: vec![
                part(Kind::ShuntC, 0.82, 0.0),
                part(Kind::Open, 54.1, 46.8),
                part(Kind::Line, 89.0, 32.5),
            ],
            wave_db: 0.1,
        };
        let t = matching(&m, "2 lines", 50.0);
        assert!(t.starts_with("@echo off\r\nrem = r\"\"\"\r\n"));
        assert!(!t.replace("\r\n", "").contains(['\r', '\n']));
        assert!(t.contains("NAME = \"Trace_2_lines\""));
        let at = |k: &str| t.find(k).unwrap_or_else(|| panic!("{k}"));
        assert!(at("(\"Line\", 32.5") < at("(\"Open\", 46.8"));
        assert!(at("(\"Open\", 46.8") < at("(\"ShuntC\", 0.82"));
        // The open stub's line is longer than its copper.
        let [_, l, full] = m.laid(&m.parts[1]).unwrap();
        assert!(full - l > 0.1 && full - l < 0.4, "{l} {full}");
        assert!(!t.contains("#DATA#") && !t.contains("NaN"));
    }
}
