//! SPICE from the sheets: the project's nets and parts written as a SPICE
//! deck (resistors, capacitors, inductors, diodes, sources), run in
//! ngspice when it is installed, and its results read back.
//!
//! A part's element comes from its designator and value: R, C, L with
//! their value (4k7, 1R5, 100nF, 1M read as SPICE wants them), D (pins
//! named A and K, model from the value), V and I sources (the value is
//! the source: `DC 5`, `AC 1`, `PULSE(0 3.3 0 1n 1n 5n 10n)`). Any part
//! whose description starts with `SPICE:` gives its own line, with `{N}`
//! for the node on pin N (`SPICE: X{D} {1} {2} {3} LM358` with `{D}` its
//! designator). Everything else is left out and listed. Nets named GND,
//! AGND, DGND, PGND, VSS (or starting GND) are node 0.

use crate::eco::netlist_in;
use crate::hier::{self, Scope};
use crate::schematic::Drawing;
use crate::Sheet;
use std::collections::BTreeMap;
use std::fmt::Write as _;

#[derive(Clone, Debug, PartialEq)]
pub enum Analysis {
    /// The DC operating point.
    Op,
    /// Transient: step and stop time, seconds.
    Tran { step: f64, stop: f64 },
    /// AC sweep: points a decade, start and stop hertz.
    Ac {
        per_decade: u32,
        start: f64,
        stop: f64,
    },
}

impl Analysis {
    pub fn card(&self) -> String {
        match self {
            Analysis::Op => ".op".into(),
            Analysis::Tran { step, stop } => format!(".tran {} {}", g(*step), g(*stop)),
            Analysis::Ac {
                per_decade,
                start,
                stop,
            } => format!(".ac dec {per_decade} {} {}", g(*start), g(*stop)),
        }
    }
}

fn g(v: f64) -> String {
    format!("{v:e}")
}

/// A deck and what went into it.
#[derive(Clone, Debug, Default)]
pub struct Deck {
    pub text: String,
    /// Elements written.
    pub elements: usize,
    /// Parts left out, with why.
    pub skipped: Vec<(String, String)>,
    /// Node names written (not ground), for picking what to plot.
    pub nodes: Vec<String>,
}

/// A value as SPICE reads it: the first word, 4k7 as 4.7k, 1R5 as 1.5,
/// M (mega to engineers, milli to SPICE) as meg, µ as u, a unit after the
/// scale left on (SPICE ignores it). None when it is not a number.
pub fn value(s: &str) -> Option<String> {
    let w = s
        .split(|c: char| c.is_whitespace() || c == '/' || c == ',' || c == ';')
        .find(|w| !w.is_empty())?;
    let w = w.replace(['µ', 'μ'], "u").replace('Ω', "R");
    let c: Vec<char> = w.chars().collect();
    let lead = c
        .iter()
        .take_while(|c| c.is_ascii_digit() || **c == '.')
        .count();
    if lead == 0 || c[..lead].iter().all(|c| *c == '.') {
        return None;
    }
    let mut mant: String = c[..lead].iter().collect();
    let rest = &c[lead..];
    let scale = |ch: char, more: &[char]| -> Option<&'static str> {
        Some(match ch {
            'R' | 'r' => "",
            'k' | 'K' => "k",
            'M' if !more.starts_with(&['e', 'g']) && !more.starts_with(&['E', 'G']) => "meg",
            'm' => "m",
            'G' | 'g' => "g",
            'T' | 't' => "t",
            'u' | 'U' => "u",
            'n' | 'N' => "n",
            'p' | 'P' => "p",
            'f' | 'F' => "f",
            _ => return None,
        })
    };
    let Some(&first) = rest.first() else {
        return Some(mant);
    };
    // "Meg" spelled out.
    if rest.len() >= 3
        && rest[..3]
            .iter()
            .collect::<String>()
            .eq_ignore_ascii_case("meg")
    {
        return Some(format!("{mant}meg"));
    }
    let Some(sc) = scale(first, &rest[1..]) else {
        return Some(mant);
    };
    // 4k7, 1R5, 2n2: digits after the letter are the fraction.
    let frac: String = rest[1..]
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if !frac.is_empty() && !mant.contains('.') {
        mant = format!("{mant}.{frac}");
    }
    Some(format!("{mant}{sc}"))
}

/// A value with a SPICE scale (10k, 1meg, 4k7, 2.5n) as a number.
pub fn number(s: &str) -> Option<f64> {
    let v = value(s)?;
    let n = v.trim_end_matches(char::is_alphabetic).len();
    let (m, k) = v.split_at(n);
    let f = match k {
        "" => 1.0,
        "f" => 1e-15,
        "p" => 1e-12,
        "n" => 1e-9,
        "u" => 1e-6,
        "m" => 1e-3,
        "k" => 1e3,
        "meg" => 1e6,
        "g" => 1e9,
        "t" => 1e12,
        _ => return None,
    };
    m.parse::<f64>().ok().map(|x| x * f)
}

/// Whether a net is SPICE's ground.
pub fn is_ground(name: &str) -> bool {
    let n = name.trim().to_ascii_uppercase();
    matches!(
        n.as_str(),
        "0" | "GND" | "AGND" | "DGND" | "PGND" | "VSS" | "GNDA" | "GNDD"
    ) || n.starts_with("GND")
}

/// A net name SPICE can read: + and - spelled P and N (a pair's halves
/// stay apart), anything else not a letter, digit or _ as _.
fn node_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| match c {
            '+' => 'P',
            '-' => 'N',
            c if c.is_ascii_alphanumeric() || c == '_' => c,
            _ => '_',
        })
        .collect();
    if s.starts_with(|c: char| c.is_ascii_digit()) {
        format!("N{s}")
    } else {
        s
    }
}

/// The deck for `sheets` (named `names` for the hierarchy, joined as
/// `scope` says), running `analysis`. With `raw`, a control block makes
/// ngspice write every result there as an ASCII raw file and quit.
pub fn deck(
    title: &str,
    sheets: &[&Sheet],
    names: Option<&[&str]>,
    scope: Scope,
    analysis: &Analysis,
    raw: Option<&std::path::Path>,
) -> Deck {
    let drawings: Vec<&Drawing> = sheets.iter().map(|s| &s.drawing).collect();
    let nets = netlist_in(&drawings, names, scope);
    // Each pin's node.
    let mut pin_node: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut nodes = Vec::new();
    let mut unnamed = 0;
    let mut taken = std::collections::HashSet::new();
    for n in &nets {
        if n.pins.is_empty() {
            continue;
        }
        let mut node = match &n.name {
            Some(x) if is_ground(x) => "0".to_string(),
            Some(x) => node_name(x),
            None => {
                unnamed += 1;
                format!("N{unnamed:03}")
            }
        };
        if node != "0" {
            // Two nets that read the same once spelled for SPICE stay two.
            if taken.contains(&node.to_ascii_uppercase()) {
                let mut k = 2;
                while taken.contains(&format!("{node}_{k}").to_ascii_uppercase()) {
                    k += 1;
                }
                node = format!("{node}_{k}");
            }
            taken.insert(node.to_ascii_uppercase());
            nodes.push(node.clone());
        }
        for p in &n.pins {
            pin_node.insert(p.clone(), node.clone());
        }
    }
    // Parts once each: (designator) -> (value, description, pin names).
    struct Part {
        value: String,
        description: String,
        pin_names: BTreeMap<String, String>,
    }
    let mut parts: BTreeMap<String, Part> = BTreeMap::new();
    let j = hier::join(&drawings, names, scope);
    for inst in &j.instances {
        let sheet = sheets[inst.sheet];
        for (pi, p) in sheet.drawing.parts.iter().enumerate() {
            let d = inst.designator(p.designator.trim()).to_ascii_uppercase();
            if d.is_empty() || d.starts_with('#') {
                continue;
            }
            let sym = sheet.symbols.get(p.symbol);
            let e = parts.entry(d).or_insert_with(|| Part {
                value: sym.and_then(|s| s.value.clone()).unwrap_or_default(),
                description: sym.map(|s| s.description.clone()).unwrap_or_default(),
                pin_names: BTreeMap::new(),
            });
            for pin in sheet.drawing.pins.iter().filter(|q| q.part as usize == pi) {
                e.pin_names.insert(
                    pin.number.trim().to_ascii_uppercase(),
                    pin.name.trim().to_ascii_uppercase(),
                );
            }
        }
    }
    let mut out = Deck {
        nodes,
        ..Default::default()
    };
    let mut t = String::new();
    let _ = writeln!(
        t,
        "* {title}: written by Trace {}",
        env!("CARGO_PKG_VERSION")
    );
    let mut models = std::collections::BTreeSet::new();
    for (d, p) in &parts {
        // This part's pins and nodes, in pin number order.
        let mut pins: Vec<(String, String)> = pin_node
            .iter()
            .filter(|((pd, _), _)| pd == d)
            .map(|((_, n), node)| (n.clone(), node.clone()))
            .collect();
        pins.sort_by(|a, b| crate::variant::natural(&a.0, &b.0));
        let skip = |out: &mut Deck, why: &str| out.skipped.push((d.clone(), why.to_string()));
        if let Some(line) = p.description.trim().strip_prefix("SPICE:") {
            let mut l = line.trim().replace("{D}", d);
            for (n, node) in &pins {
                l = l.replace(&format!("{{{n}}}"), node);
            }
            if l.contains('{') {
                skip(&mut out, "its SPICE: line names a pin with no net");
            } else {
                let _ = writeln!(t, "{l}");
                out.elements += 1;
            }
            continue;
        }
        let v = p.value.trim();
        if v.eq_ignore_ascii_case("DNI") || v.eq_ignore_ascii_case("DNP") {
            skip(&mut out, "not fitted (DNI)");
            continue;
        }
        let kind = d
            .trim_start_matches(|c: char| !c.is_ascii_alphabetic())
            .chars()
            .next();
        let prefix: String = d.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
        let two = |out: &mut Deck, t: &mut String, letter: char, val: Option<String>| match (
            pins.as_slice(),
            val,
        ) {
            ([(_, a), (_, b)], Some(val)) => {
                let _ = writeln!(t, "{letter}{} {a} {b} {val}", name_of(d, letter));
                out.elements += 1;
            }
            (_, None) => out
                .skipped
                .push((d.clone(), format!("value {v:?} is not a number"))),
            _ => out.skipped.push((
                d.clone(),
                format!("{} pins on nets (two wanted)", pins.len()),
            )),
        };
        match (prefix.as_str(), kind) {
            ("R", _) => {
                // 0 ohm links: a micro-ohm, SPICE dislikes zero.
                let val = value(v).map(|x| {
                    if x.parse::<f64>() == Ok(0.0) {
                        "1u".into()
                    } else {
                        x
                    }
                });
                two(&mut out, &mut t, 'R', val)
            }
            ("C", _) => two(&mut out, &mut t, 'C', value(v)),
            ("L", _) => two(&mut out, &mut t, 'L', value(v)),
            ("V" | "I", _) => {
                let letter = prefix.chars().next().unwrap_or('V');
                match pins.as_slice() {
                    [(_, a), (_, b)] if !v.is_empty() => {
                        let src = if value(v).is_some() {
                            format!("DC {v}")
                        } else {
                            v.to_string()
                        };
                        let _ = writeln!(t, "{letter}{} {a} {b} {src}", name_of(d, letter));
                        out.elements += 1;
                    }
                    _ => skip(
                        &mut out,
                        "a source needs two pins on nets and a value (DC 5, AC 1, PULSE(...))",
                    ),
                }
            }
            ("D", _) => {
                let node = |want: &[&str]| {
                    pins.iter().find_map(|(n, node)| {
                        let name = p.pin_names.get(n).map(|s| s.as_str()).unwrap_or("");
                        want.contains(&name).then(|| node.clone())
                    })
                };
                match (node(&["A", "ANODE"]), node(&["K", "C", "CATHODE"])) {
                    (Some(a), Some(k)) => {
                        let m = node_name(if v.is_empty() { "DDEFAULT" } else { v });
                        let _ = writeln!(t, "D{} {a} {k} {m}", name_of(d, 'D'));
                        models.insert(m);
                        out.elements += 1;
                    }
                    _ => skip(&mut out, "diode pins must be named A and K"),
                }
            }
            _ => skip(
                &mut out,
                "no SPICE model (give it a description starting SPICE:)",
            ),
        }
    }
    for m in &models {
        let _ = writeln!(t, ".model {m} D");
    }
    let _ = writeln!(t, "{}", analysis.card());
    if let Some(raw) = raw {
        let _ = writeln!(
            t,
            ".control\nset filetype=ascii\nrun\nwrite {}\nquit\n.endc",
            raw.display()
        );
    }
    t.push_str(".end\n");
    out.text = t;
    out
}

/// The element's name after its letter: R12 stays R12, a designator not
/// starting with the letter keeps all of itself.
fn name_of(d: &str, letter: char) -> String {
    d.strip_prefix(letter).unwrap_or(d).to_string()
}

/// One simulation's results: each vector's name and values (real, or
/// re and im for an AC sweep). The first vector is time, frequency or
/// the operating point's index.
#[derive(Clone, Debug, Default)]
pub struct Results {
    pub plot: String,
    pub complex: bool,
    pub names: Vec<String>,
    pub values: Vec<Vec<[f64; 2]>>,
}

impl Results {
    pub fn get(&self, name: &str) -> Option<&[[f64; 2]]> {
        self.names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(name))
            .map(|i| self.values[i].as_slice())
    }
}

/// Reads an ngspice ASCII raw file (its first plot).
pub fn read_raw(s: &str) -> Result<Results, String> {
    let mut r = Results::default();
    let mut lines = s.lines();
    let mut nvars = 0;
    let mut npts = 0;
    for l in lines.by_ref() {
        let l = l.trim_end();
        if let Some(x) = l.strip_prefix("Plotname:") {
            r.plot = x.trim().to_string();
        } else if let Some(x) = l.strip_prefix("Flags:") {
            r.complex = x.contains("complex");
        } else if let Some(x) = l.strip_prefix("No. Variables:") {
            nvars = x.trim().parse().map_err(|_| "raw: bad variable count")?;
        } else if let Some(x) = l.strip_prefix("No. Points:") {
            npts = x.trim().parse().map_err(|_| "raw: bad point count")?;
        } else if l.starts_with("Variables:") {
            break;
        }
    }
    for _ in 0..nvars {
        let l = lines.next().ok_or("raw: variables cut short")?;
        let w: Vec<&str> = l.split_whitespace().collect();
        r.names
            .push(w.get(1).ok_or("raw: bad variable line")?.to_string());
    }
    if !lines.next().is_some_and(|l| l.starts_with("Values:")) {
        return Err("raw: no values".into());
    }
    r.values = vec![Vec::with_capacity(npts); nvars];
    let num = |w: &str| -> Result<[f64; 2], String> {
        let mut it = w.split(',');
        let re: f64 = it
            .next()
            .unwrap_or("")
            .trim()
            .parse()
            .map_err(|_| format!("raw: bad number {w}"))?;
        let im: f64 = it
            .next()
            .map_or(Ok(0.0), |x| x.trim().parse())
            .map_err(|_| format!("raw: bad number {w}"))?;
        Ok([re, im])
    };
    let mut words = lines.flat_map(|l| l.split_whitespace());
    for _ in 0..npts {
        let _index = words.next().ok_or("raw: values cut short")?;
        for v in 0..nvars {
            let w = words.next().ok_or("raw: values cut short")?;
            r.values[v].push(num(w)?);
        }
    }
    Ok(r)
}

/// Finds ngspice: TRACE_NGSPICE, then the PATH, then the usual Windows
/// install folders.
pub fn find_ngspice() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("TRACE_NGSPICE").filter(|p| !p.is_empty()) {
        return Some(p.into());
    }
    let exe = if cfg!(windows) {
        "ngspice_con.exe"
    } else {
        "ngspice"
    };
    let alt = if cfg!(windows) {
        "ngspice.exe"
    } else {
        "ngspice"
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for e in [exe, alt] {
                let p = dir.join(e);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    for dir in [
        r"C:\Spice64\bin",
        r"C:\Program Files\Spice64\bin",
        r"C:\ngspice\bin",
    ] {
        let p = std::path::Path::new(dir).join(exe);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Writes the deck to a folder, runs ngspice (`exe`) in batch on it and
/// reads its results. The deck must have been made with `raw` =
/// `dir/out.raw`. Gives the results and ngspice's own output.
pub fn run(
    exe: &std::path::Path,
    deck: &str,
    dir: &std::path::Path,
) -> Result<(Results, String), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let cir = dir.join("deck.cir");
    let raw = dir.join("out.raw");
    let _ = std::fs::remove_file(&raw);
    std::fs::write(&cir, deck).map_err(|e| e.to_string())?;
    let o = std::process::Command::new(exe)
        .arg("-b")
        .arg(&cir)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("{}: {e}", exe.display()))?;
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let s = std::fs::read_to_string(&raw)
        .map_err(|_| format!("ngspice wrote no results:\n{}", log.trim()))?;
    Ok((read_raw(&s)?, log))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_as_spice_reads_them() {
        let v = |s: &str| value(s);
        assert_eq!(v("4k7").as_deref(), Some("4.7k"));
        assert_eq!(v("1R5").as_deref(), Some("1.5"));
        assert_eq!(v("10k 1%").as_deref(), Some("10k"));
        assert_eq!(v("100nF/50V").as_deref(), Some("100n"));
        assert_eq!(v("1M").as_deref(), Some("1meg"));
        assert_eq!(v("2Meg").as_deref(), Some("2meg"));
        assert_eq!(v("4.7µH").as_deref(), Some("4.7u"));
        assert_eq!(v("2n2").as_deref(), Some("2.2n"));
        assert_eq!(v("49.9").as_deref(), Some("49.9"));
        assert_eq!(v("0R").as_deref(), Some("0"));
        assert_eq!(v("DNI"), None);
        assert_eq!(number("4k7"), Some(4700.0));
        assert_eq!(number("1meg"), Some(1e6));
        assert!((number("10u").unwrap() - 1e-5).abs() < 1e-18);
        assert_eq!(node_name("CLK+"), "CLKP");
        assert_eq!(node_name("+3V3"), "P3V3");
        assert!(is_ground("GND") && is_ground("AGND") && is_ground("GND_RF") && !is_ground("VCC"));
    }

    /// An RC low-pass on a sheet: V1 (AC 1) into IN, R1 1k to OUT, C1
    /// 159n to GND, a 1 kHz corner; U1 with no model is listed.
    fn rc_sheet() -> Sheet {
        use crate::schematic::{NetTag, SchPart, SchPin, Symbol, TagKind};
        let mut sh = Sheet::default();
        let parts = [
            ("V1", "AC 1", [("1", "IN"), ("2", "GND")]),
            ("R1", "1k", [("1", "IN"), ("2", "OUT")]),
            ("C1", "159nF", [("1", "OUT"), ("2", "GND")]),
            ("U1", "LM358", [("1", "OUT"), ("2", "GND")]),
        ];
        for (k, (d, v, pins)) in parts.iter().enumerate() {
            sh.symbols.push(Symbol {
                designator: d.to_string(),
                value: Some(v.to_string()),
                ..Default::default()
            });
            sh.drawing.parts.push(SchPart {
                designator: d.to_string(),
                symbol: k,
                ..Default::default()
            });
            for (j, (num, net)) in pins.iter().enumerate() {
                let at = [1000.0 * k as f64, 1000.0 * j as f64];
                sh.drawing.pins.push(SchPin {
                    at,
                    base: at,
                    part: k as u32,
                    name: num.to_string(),
                    number: num.to_string(),
                    kind: Default::default(),
                });
                sh.drawing.tags.push(NetTag {
                    at: vec![at],
                    text: net.to_string(),
                    kind: TagKind::Label,
                    graphic: None,
                    params: Vec::new(),
                });
            }
        }
        sh.drawing.connect();
        sh
    }

    #[test]
    fn an_rc_low_pass_as_a_deck_and_in_ngspice() {
        let sh = rc_sheet();
        let a = Analysis::Ac {
            per_decade: 10,
            start: 10.0,
            stop: 1e5,
        };
        let d = deck("rc", &[&sh], None, Scope::Automatic, &a, None);
        assert!(d.text.contains("V1 IN 0 AC 1"), "{}", d.text);
        assert!(d.text.contains("R1 IN OUT 1k"), "{}", d.text);
        assert!(d.text.contains("C1 OUT 0 159n"), "{}", d.text);
        assert!(d.text.contains(".ac dec 10 1e1 1e5"), "{}", d.text);
        assert_eq!(d.elements, 3);
        assert_eq!(d.skipped.len(), 1);
        assert_eq!(d.skipped[0].0, "U1");
        // Run it where ngspice is installed: -3 dB near 1 kHz.
        let Some(exe) = find_ngspice() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("trace_spice_{}", std::process::id()));
        let raw = dir.join("out.raw");
        let d = deck("rc", &[&sh], None, Scope::Automatic, &a, Some(&raw));
        let (r, log) = run(&exe, &d.text, &dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let f = r.get("frequency").unwrap();
        let out = r.get("v(out)").expect(&log);
        let db = |c: [f64; 2]| 20.0 * c[0].hypot(c[1]).log10();
        let at = |hz: f64| {
            let i = f
                .iter()
                .position(|x| (x[0] - hz).abs() / hz < 1e-6)
                .unwrap();
            db(out[i])
        };
        assert!(at(10.0).abs() < 0.01);
        assert!((at(1000.0) + 3.0).abs() < 0.1, "{}", at(1000.0));
        assert!((at(1e5) + 40.0).abs() < 0.2, "{}", at(1e5));
    }

    #[test]
    fn reads_an_ascii_raw_file() {
        let s = "Title: t\nDate: x\nPlotname: AC Analysis\nFlags: complex\nNo. Variables: 2\nNo. Points: 2\nVariables:\n\t0\tfrequency\tfrequency grid=3\n\t1\tv(out)\tvoltage\nValues:\n 0\t1.000000e+00,0.000000e+00\n\t1.000000e+00,-1.000000e-03\n\n 1\t1.000000e+01,0.000000e+00\n\t9.990000e-01,-1.000000e-02\n";
        let r = read_raw(s).unwrap();
        assert!(r.complex);
        assert_eq!(r.names, ["frequency", "v(out)"]);
        assert_eq!(r.get("V(OUT)").unwrap()[1], [0.999, -0.01]);
    }
}
