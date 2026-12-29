//! Networks for Keysight ADS: one .bat, started by a double click, that
//! finds ADS's own Python (ADS 2023 Update 2 and later), simulates the
//! netlist, says how that compares with Trace and draws the schematic.
//!
//! The file is both a batch file and the Python program (`ads.py`) it starts.

use crate::amp;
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
    let _ = writeln!(
        d,
        "LAMINATE = {{\"strip\": {}, \"er\": {}, \"tand\": {}, \"h\": {}, \"t\": {}, \"rough\": {}}}  # mm",
        if s.strip { "True" } else { "False" },
        s.er,
        s.tand,
        s.h,
        s.t,
        s.rough * 1e-3,
    );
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
    let body = include_str!("ads.py").replace("#DATA#", d.trim_end());
    (BATCH.to_string() + &body)
        .replace("\r\n", "\n")
        .replace('\n', "\r\n")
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
