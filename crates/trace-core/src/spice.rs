//! SPICE from the sheets: the project's nets and parts written as a SPICE
//! deck (resistors, capacitors, inductors, diodes, transistors, sources),
//! run in ngspice or LTspice when installed, and the results read back
//! (ngspice's ASCII raw files, LTspice's binary or ASCII ones).
//!
//! A part's element comes from its designator and value: R, C, L with
//! their value (4k7, 1R5, 100nF, 1M read as SPICE wants them) and, for C
//! and L, parasitics after it (`22uF Rser=5m Lser=1n`, `4.7uH Rser=20m`;
//! ESR, ESL and DCR are read as Rser, Lser and Rser; Rpar and Cpar too):
//! LTspice takes them on the element, ngspice gets them as their own
//! elements. D (pins named A and K, model from the value), Q (pins C, B,
//! E) and M (pins D, G, S and maybe B: three pins make LTspice's VDMOS
//! power MOSFET line, `M1 d g s Si4410DY`) take their model from the
//! value: LTspice knows its own library's parts (standard.dio, .bjt,
//! .mos), ngspice needs a library (`Options::libs`). V and I sources: the
//! value is the source (`DC 5`, `AC 1`, `PULSE(0 3.3 0 1n 1n 5n 10n)`,
//! `PWL(...)`). Any part whose description starts with `SPICE:` gives its
//! own line, with `{N}` for the node on pin N (`SPICE: X{D} {1} {2} {3}
//! LT8610` with `{D}` its designator): regulator ICs and vendor MOSFET
//! subcircuits this way, their files as libraries (`LT8610.sub` is
//! found in LTspice's own lib folder). Everything else is left out and
//! listed. Nets named GND, AGND, DGND, PGND, VSS (or starting GND) are
//! node 0.

use crate::eco::netlist_in;
use crate::hier::{self, Scope};
use crate::schematic::Drawing;
use crate::Sheet;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// The simulator a deck is written for and run in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sim {
    #[default]
    Ngspice,
    LTspice,
}

impl Sim {
    pub fn name(self) -> &'static str {
        match self {
            Sim::Ngspice => "ngspice",
            Sim::LTspice => "LTspice",
        }
    }

    /// The simulator's program: `find_ngspice` or `find_ltspice`.
    pub fn find(self) -> Option<std::path::PathBuf> {
        match self {
            Sim::Ngspice => find_ngspice(),
            Sim::LTspice => find_ltspice(),
        }
    }

    pub fn not_found(self) -> &'static str {
        match self {
            Sim::Ngspice => "ngspice not found: install it from ngspice.sourceforge.io (C:\\Spice64) or set TRACE_NGSPICE",
            Sim::LTspice => "LTspice not found: install it from analog.com/ltspice or set TRACE_LTSPICE to LTspice.exe",
        }
    }
}

/// What goes round the parts in a deck.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub sim: Sim,
    /// ngspice: a control block writes every result here as an ASCII raw
    /// file and quits (LTspice writes `<deck>.raw` itself).
    pub raw: Option<std::path::PathBuf>,
    /// Model files, each a `.lib` line (a vendor's MOSFETs, an LT
    /// regulator's `.sub`).
    pub libs: Vec<String>,
    /// Lines written before the analysis: a load step, `.meas`, `.save`.
    pub extra: Vec<String>,
    /// Breaks a loop at one pin (designator, pin number or name): that
    /// pin gets its own node `<net>_LB`, joined to the net by `V_INJ
    /// <net>_LB <net> <inject>`, for loop gain (Middlebrook's voltage
    /// injection: T = -v(net) / v(net_LB)).
    pub loop_break: Option<(String, String)>,
    /// The injection source's value: `AC 1` for an AC sweep, a SINE for a
    /// transient frequency response (empty: `AC 1`).
    pub inject: String,
    /// Values used in place of the sheets' (designator, value): one run
    /// of a sweep over corners (Vin, the load, an ESR).
    pub values: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Analysis {
    /// The DC operating point.
    Op,
    /// Transient: step and stop time, the time results start being kept
    /// and the largest step (0: the simulator's own), seconds. `startup`
    /// ramps the supplies up from zero (LTspice's `startup`; ngspice has
    /// none, give the source a PULSE or PWL there).
    Tran {
        step: f64,
        stop: f64,
        start: f64,
        max_step: f64,
        startup: bool,
    },
    /// AC sweep: points a decade, start and stop hertz.
    Ac {
        per_decade: u32,
        start: f64,
        stop: f64,
    },
}

impl Analysis {
    /// A transient run from 0 with no start or step limit.
    pub fn tran(step: f64, stop: f64) -> Analysis {
        Analysis::Tran {
            step,
            stop,
            start: 0.0,
            max_step: 0.0,
            startup: false,
        }
    }

    pub fn card(&self) -> String {
        self.card_for(Sim::Ngspice)
    }

    pub fn card_for(&self, sim: Sim) -> String {
        match self {
            Analysis::Op => ".op".into(),
            Analysis::Tran {
                step,
                stop,
                start,
                max_step,
                startup,
            } => {
                let mut c = format!(".tran {} {}", g(*step), g(*stop));
                if *start > 0.0 || *max_step > 0.0 {
                    c += &format!(" {}", g(*start));
                }
                if *max_step > 0.0 {
                    c += &format!(" {}", g(*max_step));
                }
                if *startup && sim == Sim::LTspice {
                    c += " startup";
                }
                c
            }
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
    /// Each element written from a part: its designator, SPICE name, nodes
    /// in pin order and value as a number (R, C, L).
    pub placed: Vec<Placed>,
    /// Models the parts name (D, Q, M): ngspice needs them in a library.
    pub models: Vec<String>,
    /// The loop break's nodes: (the pin's side, the net's side).
    pub loop_nodes: Option<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub designator: String,
    pub name: String,
    pub nodes: Vec<String>,
    pub value: Option<f64>,
    /// The value as written on the sheet (or the sweep's).
    pub text: String,
    /// The part's footprint name, for its thermal resistance or rating.
    pub footprint: String,
}

/// The parasitics written after a C or L value (`22uF Rser=5m Lser=1n`),
/// as LTspice names them: Rser, Lser, Rpar, Cpar (ESR, DCR as Rser, ESL as
/// Lser), each a SPICE value.
pub fn parasitics(s: &str) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    for w in s.split_whitespace().skip(1) {
        let Some((k, v)) = w.split_once('=') else {
            continue;
        };
        let key = match k.trim().to_ascii_lowercase().as_str() {
            "rser" | "esr" | "dcr" => "Rser",
            "lser" | "esl" => "Lser",
            "rpar" => "Rpar",
            "cpar" => "Cpar",
            _ => continue,
        };
        if let Some(v) = value(v) {
            out.retain(|(k, _)| *k != key);
            out.push((key, v));
        }
    }
    out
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
/// `scope` says), running `analysis` in ngspice. With `raw`, a control
/// block makes ngspice write every result there as an ASCII raw file and
/// quit.
pub fn deck(
    title: &str,
    sheets: &[&Sheet],
    names: Option<&[&str]>,
    scope: Scope,
    analysis: &Analysis,
    raw: Option<&std::path::Path>,
) -> Deck {
    let o = Options {
        raw: raw.map(|p| p.to_path_buf()),
        ..Default::default()
    };
    deck_with(title, sheets, names, scope, analysis, &o)
}

/// The deck for `sheets` as `opts` say: for ngspice or LTspice, with
/// libraries and extra lines.
pub fn deck_with(
    title: &str,
    sheets: &[&Sheet],
    names: Option<&[&str]>,
    scope: Scope,
    analysis: &Analysis,
    opts: &Options,
) -> Deck {
    let lt = opts.sim == Sim::LTspice;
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
        footprint: String,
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
                footprint: sym.map(|s| s.footprint.clone()).unwrap_or_default(),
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
        if let Some((bd, bp)) = &opts.loop_break {
            if bd.trim().eq_ignore_ascii_case(d) && out.loop_nodes.is_none() {
                let bp = bp.trim();
                for (n, node) in pins.iter_mut() {
                    let name = p.pin_names.get(n).map(|s| s.as_str()).unwrap_or("");
                    if (n.eq_ignore_ascii_case(bp) || name.eq_ignore_ascii_case(bp)) && node != "0"
                    {
                        let lb = format!("{node}_LB");
                        out.loop_nodes = Some((lb.clone(), node.clone()));
                        *node = lb;
                        break;
                    }
                }
            }
        }
        let skip = |out: &mut Deck, why: &str| out.skipped.push((d.clone(), why.to_string()));
        if let Some(line) = p.description.trim().strip_prefix("SPICE:") {
            // {V} is the part's value (or the sweep's).
            let value = opts
                .values
                .iter()
                .find(|(od, _)| od.trim().eq_ignore_ascii_case(d))
                .map_or(p.value.trim(), |(_, ov)| ov.trim());
            let line = line.replace("{V}", value);
            let line = line.as_str();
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
        let v = opts
            .values
            .iter()
            .find(|(od, _)| od.trim().eq_ignore_ascii_case(d))
            .map_or(p.value.trim(), |(_, ov)| ov.trim());
        if v.eq_ignore_ascii_case("DNI") || v.eq_ignore_ascii_case("DNP") {
            skip(&mut out, "not fitted (DNI)");
            continue;
        }
        let kind = d
            .trim_start_matches(|c: char| !c.is_ascii_alphabetic())
            .chars()
            .next();
        let prefix: String = d.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
        let extras = if matches!(prefix.as_str(), "C" | "L") {
            parasitics(v)
        } else {
            Vec::new()
        };
        let two = |out: &mut Deck, t: &mut String, letter: char, val: Option<String>| match (
            pins.as_slice(),
            val,
        ) {
            ([(_, a), (_, b)], Some(val)) => {
                let name = format!("{letter}{}", name_of(d, letter));
                out.placed.push(Placed {
                    designator: d.clone(),
                    name: name.clone(),
                    nodes: vec![a.clone(), b.clone()],
                    value: number(&val),
                    text: v.to_string(),
                    footprint: p.footprint.clone(),
                });
                if lt || extras.is_empty() {
                    let mut l = format!("{name} {a} {b} {val}");
                    for (k, x) in &extras {
                        l += &format!(" {k}={x}");
                    }
                    let _ = writeln!(t, "{l}");
                } else {
                    // ngspice: the series parts in a chain from a, the
                    // element last; the parallel ones across a and b.
                    let mut from = a.clone();
                    for (k, x) in &extras {
                        let (el, id) = match *k {
                            "Rser" => ('R', "rs"),
                            "Lser" => ('L', "ls"),
                            _ => continue,
                        };
                        let to = format!("{name}_{id}");
                        let _ = writeln!(t, "{el}{name}_{id} {from} {to} {x}");
                        from = to;
                    }
                    let _ = writeln!(t, "{name} {from} {b} {val}");
                    for (k, x) in &extras {
                        let (el, id) = match *k {
                            "Rpar" => ('R', "rp"),
                            "Cpar" => ('C', "cp"),
                            _ => continue,
                        };
                        let _ = writeln!(t, "{el}{name}_{id} {a} {b} {x}");
                    }
                }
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
                        let name = format!("{letter}{}", name_of(d, letter));
                        let _ = writeln!(t, "{name} {a} {b} {src}");
                        // A DC source's level (DC 12, 12); None for the
                        // other kinds.
                        let dc = v
                            .strip_prefix("DC")
                            .or_else(|| v.strip_prefix("dc"))
                            .unwrap_or(v)
                            .trim();
                        out.placed.push(Placed {
                            designator: d.clone(),
                            name,
                            nodes: vec![a.clone(), b.clone()],
                            value: number(dc).filter(|_| dc.split_whitespace().count() == 1),
                            text: v.to_string(),
                            footprint: p.footprint.clone(),
                        });
                        out.elements += 1;
                    }
                    _ => skip(
                        &mut out,
                        "a source needs two pins on nets and a value (DC 5, AC 1, PULSE(...))",
                    ),
                }
            }
            ("D" | "Q" | "M", _) => {
                let node = |want: &[&str]| {
                    pins.iter().find_map(|(n, node)| {
                        let name = p.pin_names.get(n).map(|s| s.as_str()).unwrap_or("");
                        want.contains(&name).then(|| node.clone())
                    })
                };
                let letter = prefix.chars().next().unwrap_or('D');
                let found: Option<Vec<String>> = match letter {
                    'D' => [node(&["A", "ANODE"]), node(&["K", "C", "CATHODE"])]
                        .into_iter()
                        .collect(),
                    'Q' => [
                        node(&["C", "COLLECTOR"]),
                        node(&["B", "BASE"]),
                        node(&["E", "EMITTER"]),
                    ]
                    .into_iter()
                    .collect(),
                    _ => [
                        node(&["D", "DRAIN"]),
                        node(&["G", "GATE"]),
                        node(&["S", "SOURCE"]),
                    ]
                    .into_iter()
                    .collect::<Option<Vec<_>>>()
                    .map(|mut n| {
                        if let Some(b) = node(&["B", "BULK", "SUB", "BODY"]) {
                            n.push(b);
                        }
                        n
                    }),
                };
                let model_word = v.split_whitespace().next().unwrap_or("");
                match found {
                    Some(nodes) if letter == 'D' || !model_word.is_empty() => {
                        let m = node_name(if model_word.is_empty() {
                            "DDEFAULT"
                        } else {
                            model_word
                        });
                        let name = format!("{letter}{}", name_of(d, letter));
                        let _ = writeln!(t, "{name} {} {m}", nodes.join(" "));
                        if letter == 'D' && (m == "DDEFAULT" || (!lt && opts.libs.is_empty())) {
                            models.insert(m.clone());
                        }
                        if m != "DDEFAULT" && !out.models.contains(&m) {
                            out.models.push(m);
                        }
                        out.placed.push(Placed {
                            designator: d.clone(),
                            name,
                            nodes,
                            value: None,
                            text: v.to_string(),
                            footprint: p.footprint.clone(),
                        });
                        out.elements += 1;
                    }
                    Some(_) => skip(&mut out, "give the transistor its model as the value"),
                    None => skip(
                        &mut out,
                        match letter {
                            'D' => "diode pins must be named A and K",
                            'Q' => "transistor pins must be named C, B and E",
                            _ => "MOSFET pins must be named D, G and S (and B)",
                        },
                    ),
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
    match (&out.loop_nodes, &opts.loop_break) {
        (Some((a, b)), _) => {
            let src = if opts.inject.trim().is_empty() {
                "AC 1"
            } else {
                opts.inject.trim()
            };
            let _ = writeln!(t, "V_INJ {a} {b} {src}");
        }
        (None, Some((d, p))) => out.skipped.push((
            d.clone(),
            format!("loop break: no pin {p} on a net (not ground) on {d}"),
        )),
        _ => {}
    }
    for l in &opts.libs {
        // A file, or a file and a section ("models.lib nom"): ngspice
        // reads a plain file with .include, a section with .lib; LTspice
        // takes .lib for both (and finds its own lib/sub files by name).
        let l = l.trim();
        if l.is_empty() {
            continue;
        }
        let (file, section) = match l.rsplit_once(char::is_whitespace) {
            Some((f, s)) if !std::path::Path::new(l).exists() => (f.trim(), Some(s)),
            _ => (l, None),
        };
        match (lt, section) {
            (_, Some(s)) => {
                let _ = writeln!(t, ".lib \"{file}\" {s}");
            }
            (true, None) => {
                let _ = writeln!(t, ".lib \"{file}\"");
            }
            (false, None) => {
                let _ = writeln!(t, ".include \"{file}\"");
            }
        }
    }
    for l in &opts.extra {
        let _ = writeln!(t, "{l}");
    }
    if !lt && matches!(analysis, Analysis::Tran { .. }) {
        // Every element's current (@r1[i]), for power and efficiency.
        let _ = writeln!(t, ".options savecurrents");
    }
    if lt {
        // Every point kept (no waveform compression) in double precision:
        // ripple and jitter are read from them.
        let _ = writeln!(t, ".options plotwinsize=0 numdgt=15");
    }
    let _ = writeln!(t, "{}", analysis.card_for(opts.sim));
    if let (Some(raw), false) = (&opts.raw, lt) {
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
    /// `.meas` results from the simulator's output (name, value).
    pub measures: Vec<(String, f64)>,
}

impl Results {
    pub fn get(&self, name: &str) -> Option<&[[f64; 2]]> {
        self.names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(name))
            .map(|i| self.values[i].as_slice())
    }

    /// A vector's real parts.
    pub fn real(&self, name: &str) -> Option<Vec<f64>> {
        self.get(name).map(|v| v.iter().map(|c| c[0]).collect())
    }

    /// The first vector (time, frequency) as numbers.
    pub fn axis(&self) -> Vec<f64> {
        self.values
            .first()
            .map(|v| v.iter().map(|c| c[0]).collect())
            .unwrap_or_default()
    }

    /// A node's voltage (`v(node)`; node 0 and ground nets read 0).
    pub fn voltage(&self, node: &str) -> Option<Vec<f64>> {
        if node == "0" || is_ground(node) {
            return Some(vec![0.0; self.axis().len()]);
        }
        self.real(&format!("v({node})"))
    }

    /// An element's current (`name` as SPICE has it: V1, L1, R3), from
    /// its first node through it to the second: LTspice's I(R3),
    /// ngspice's i(v1) or v1#branch and, with `.options savecurrents`,
    /// i(@r3[i]).
    pub fn current(&self, name: &str) -> Option<Vec<f64>> {
        let l = name.to_ascii_lowercase();
        [
            format!("i({l})"),
            // LTspice: a MOSFET's drain current.
            format!("id({l})"),
            format!("{l}#branch"),
            format!("i(@{l}[i])"),
            format!("i(@{l}[current])"),
            format!("i(@{l}[id])"),
            format!("@{l}[i]"),
            format!("@{l}[current]"),
            format!("@{l}[id]"),
        ]
        .iter()
        .find_map(|n| self.real(n))
    }
}

/// The header of a raw file: plot name, flags, variables and points.
struct Header {
    plot: String,
    flags: String,
    names: Vec<String>,
    points: usize,
}

fn header(s: &str) -> Result<Header, String> {
    let mut h = Header {
        plot: String::new(),
        flags: String::new(),
        names: Vec::new(),
        points: 0,
    };
    let mut nvars = 0;
    let mut lines = s.lines();
    for l in lines.by_ref() {
        let l = l.trim_end();
        if let Some(x) = l.strip_prefix("Plotname:") {
            h.plot = x.trim().to_string();
        } else if let Some(x) = l.strip_prefix("Flags:") {
            h.flags = x.trim().to_ascii_lowercase();
        } else if let Some(x) = l.strip_prefix("No. Variables:") {
            nvars = x.trim().parse().map_err(|_| "raw: bad variable count")?;
        } else if let Some(x) = l.strip_prefix("No. Points:") {
            h.points = x.trim().parse().map_err(|_| "raw: bad point count")?;
        } else if l.starts_with("Variables:") {
            break;
        }
    }
    for _ in 0..nvars {
        let l = lines.next().ok_or("raw: variables cut short")?;
        let w: Vec<&str> = l.split_whitespace().collect();
        h.names
            .push(w.get(1).ok_or("raw: bad variable line")?.to_string());
    }
    Ok(h)
}

/// Reads a raw file as either simulator writes it: ngspice's ASCII,
/// LTspice's UTF-16 header with binary values (the axis in doubles, the
/// rest in floats unless the flags say double; complex in doubles) or
/// ASCII values.
pub fn read_raw_bytes(b: &[u8]) -> Result<Results, String> {
    let utf16 = b.len() > 1 && b[1] == 0 && b[0] != 0;
    let find = |marker: &str| -> Option<usize> {
        let m: Vec<u8> = if utf16 {
            marker
                .encode_utf16()
                .flat_map(|u| u.to_le_bytes())
                .collect()
        } else {
            marker.as_bytes().to_vec()
        };
        b.windows(m.len())
            .position(|w| w == m.as_slice())
            .map(|i| i + m.len())
    };
    let text = |bytes: &[u8]| -> String {
        if utf16 {
            let u: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&u)
        } else {
            String::from_utf8_lossy(bytes).into_owned()
        }
    };
    let Some(at) = find("Binary:\n") else {
        return read_raw(&text(b));
    };
    let h = header(&text(&b[..at]))?;
    let data = &b[at..];
    let n = h.names.len();
    if n == 0 || h.points == 0 {
        return Err("raw: no data".into());
    }
    let complex = h.flags.contains("complex");
    let per = data.len() / h.points;
    // Bytes of each variable at a point.
    let widths: Vec<usize> = if complex {
        vec![16; n]
    } else if h.flags.contains("double") || per == 8 * n {
        vec![8; n]
    } else if per == 4 * n {
        vec![4; n]
    } else {
        std::iter::once(8)
            .chain(std::iter::repeat_n(4, n - 1))
            .collect()
    };
    let need: usize = widths.iter().sum();
    if need * h.points > data.len() {
        return Err(format!(
            "raw: {} bytes of values, {} wanted",
            data.len(),
            need * h.points
        ));
    }
    let transient = h.plot.to_ascii_lowercase().contains("transient");
    let mut values = vec![Vec::with_capacity(h.points); n];
    let mut k = 0;
    let f8 = |s: &[u8]| f64::from_le_bytes(s.try_into().unwrap_or([0; 8]));
    for _ in 0..h.points {
        for (v, &w) in widths.iter().enumerate() {
            let s = &data[k..k + w];
            k += w;
            let mut c = match w {
                16 => [f8(&s[..8]), f8(&s[8..])],
                8 => [f8(s), 0.0],
                _ => [
                    f32::from_le_bytes(s.try_into().unwrap_or([0; 4])) as f64,
                    0.0,
                ],
            };
            // LTspice marks some time points by their sign.
            if v == 0 && transient {
                c[0] = c[0].abs();
            }
            values[v].push(c);
        }
    }
    Ok(Results {
        plot: h.plot,
        complex,
        names: h.names,
        values,
        measures: Vec::new(),
    })
}

/// `.meas` results in a simulator's output: LTspice's log
/// (`vavg: AVG(v(out))=3.30012 FROM 0.001 TO 0.002`) and ngspice's
/// (`vavg = 3.300120e+00 from= ...`).
pub fn measures(log: &str) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    for l in log.lines() {
        // The name ends at ':' (LTspice) or '=' (ngspice); the value
        // follows the first '='.
        let Some(eq) = l.find('=') else {
            continue;
        };
        let head = &l[..eq];
        let name = head.split(':').next().unwrap_or("").trim();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let w = l[eq + 1..].split_whitespace().next().unwrap_or("");
        let w = w.trim_start_matches('(').split(',').next().unwrap_or(w);
        if let Ok(x) = w.parse::<f64>() {
            out.push((name.to_string(), x));
        }
    }
    out
}

/// Reads an ASCII raw file (ngspice's, or LTspice's with ASCII values):
/// its first plot.
pub fn read_raw(s: &str) -> Result<Results, String> {
    let h = header(s)?;
    let mut r = Results {
        plot: h.plot,
        complex: h.flags.contains("complex"),
        names: h.names,
        ..Default::default()
    };
    let (nvars, npts) = (r.names.len(), h.points);
    let Some(at) = s.find("\nValues:") else {
        return Err("raw: no values".into());
    };
    let mut lines = s[at + 1..].lines();
    lines.next();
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

/// Finds LTspice: TRACE_LTSPICE, then the PATH, then its usual Windows
/// install folders (LTspice 24 per user or for all, LTspice XVII).
pub fn find_ltspice() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("TRACE_LTSPICE").filter(|p| !p.is_empty()) {
        return Some(p.into());
    }
    let names = ["LTspice.exe", "XVIIx64.exe", "LTspice"];
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for e in names {
                let p = dir.join(e);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(l) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(std::path::Path::new(&l).join(r"Programs\ADI\LTspice"));
    }
    for d in [
        r"C:\Program Files\ADI\LTspice",
        r"C:\Program Files\LTC\LTspiceXVII",
        r"C:\Program Files (x86)\LTC\LTspiceXVII",
    ] {
        dirs.push(d.into());
    }
    dirs.iter()
        .flat_map(|d| names.iter().map(move |e| d.join(e)))
        .find(|p| p.is_file())
}

/// Writes the deck (made with `opts.raw` = `dir/out.raw` for ngspice) to
/// `dir`, runs `sim` (`exe`) in batch on it and reads its results, with
/// the deck's `.meas` results. Gives the results and the simulator's own
/// output (LTspice's log).
pub fn run_with(
    sim: Sim,
    exe: &std::path::Path,
    deck: &str,
    dir: &std::path::Path,
) -> Result<(Results, String), String> {
    let (mut r, log) = match sim {
        Sim::Ngspice => run(exe, deck, dir)?,
        Sim::LTspice => {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            let net = dir.join("deck.net");
            let raw = dir.join("deck.raw");
            let _ = std::fs::remove_file(&raw);
            std::fs::write(&net, deck).map_err(|e| e.to_string())?;
            let o = std::process::Command::new(exe)
                .arg("-b")
                .arg(&net)
                .current_dir(dir)
                .output()
                .map_err(|e| format!("{}: {e}", exe.display()))?;
            let log = std::fs::read(dir.join("deck.log"))
                .ok()
                .map(|b| {
                    if b.len() > 1 && b[1] == 0 {
                        let u: Vec<u16> = b
                            .chunks_exact(2)
                            .map(|c| u16::from_le_bytes([c[0], c[1]]))
                            .collect();
                        String::from_utf16_lossy(&u)
                    } else {
                        String::from_utf8_lossy(&b).into_owned()
                    }
                })
                .unwrap_or_else(|| {
                    format!(
                        "{}{}",
                        String::from_utf8_lossy(&o.stdout),
                        String::from_utf8_lossy(&o.stderr)
                    )
                });
            let b = std::fs::read(&raw)
                .map_err(|_| format!("LTspice wrote no results:\n{}", log.trim()))?;
            (read_raw_bytes(&b)?, log)
        }
    };
    // Only the deck's own .meas names (logs hold other name = value lines).
    let names: Vec<String> = deck
        .lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            (w.first().is_some_and(|x| {
                x.eq_ignore_ascii_case(".meas") || x.eq_ignore_ascii_case(".measure")
            }) && w.len() > 2)
                .then(|| w[2].to_ascii_lowercase())
        })
        .collect();
    r.measures = measures(&log)
        .into_iter()
        .filter(|(n, _)| names.contains(&n.to_ascii_lowercase()))
        .collect();
    Ok((r, log))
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

    /// A sheet of parts: (designator, value, description, pins as
    /// (number, name, net)).
    /// A test part: designator, value, description, pins.
    type TestPart<'a> = (&'a str, &'a str, &'a str, &'a [(&'a str, &'a str, &'a str)]);

    fn sheet_of(parts: &[TestPart]) -> Sheet {
        use crate::schematic::{NetTag, SchPart, SchPin, Symbol, TagKind};
        let mut sh = Sheet::default();
        for (k, (d, v, desc, pins)) in parts.iter().enumerate() {
            sh.symbols.push(Symbol {
                designator: d.to_string(),
                value: Some(v.to_string()),
                description: desc.to_string(),
                ..Default::default()
            });
            sh.drawing.parts.push(SchPart {
                designator: d.to_string(),
                symbol: k,
                ..Default::default()
            });
            for (j, (num, name, net)) in pins.iter().enumerate() {
                let at = [1000.0 * k as f64, 1000.0 * j as f64];
                sh.drawing.pins.push(SchPin {
                    at,
                    base: at,
                    part: k as u32,
                    name: name.to_string(),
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

    /// A 12 V to 3.3 V buck at 500 kHz: a switch driven by a PWM source,
    /// a catch diode, 22 µH with 50 mΩ, 47 µF with 10 mΩ ESR, 3.3 Ω.
    fn buck() -> Sheet {
        sheet_of(&[
            ("V1", "DC 12", "", &[("1", "1", "VIN"), ("2", "2", "GND")]),
            (
                "V2",
                "PULSE(0 5 0 10n 10n 0.57u 2u)",
                "",
                &[("1", "1", "PWM"), ("2", "2", "GND")],
            ),
            (
                "S1",
                "",
                "SPICE: S{D} {1} {2} {3} 0 SWMOD",
                &[("1", "1", "VIN"), ("2", "2", "SW"), ("3", "3", "PWM")],
            ),
            ("D1", "DSCH", "", &[("1", "A", "GND"), ("2", "K", "SW")]),
            (
                "L1",
                "22uH Rser=50m",
                "",
                &[("1", "1", "SW"), ("2", "2", "OUT")],
            ),
            (
                "C1",
                "47uF ESR=10m",
                "",
                &[("1", "1", "OUT"), ("2", "2", "GND")],
            ),
            ("R1", "3.3", "", &[("1", "1", "OUT"), ("2", "2", "GND")]),
            (
                "M1",
                "Si4410DY",
                "",
                &[("1", "D", "OUT"), ("2", "G", "GND"), ("3", "S", "GND")],
            ),
        ])
    }

    #[test]
    fn a_buck_for_both_simulators() {
        let sh = buck();
        let a = Analysis::Tran {
            step: 10e-9,
            stop: 1e-3,
            start: 0.0,
            max_step: 10e-9,
            startup: true,
        };
        let lt = Options {
            sim: Sim::LTspice,
            ..Default::default()
        };
        let d = deck_with("buck", &[&sh], None, Scope::Automatic, &a, &lt);
        assert!(d.text.contains("L1 SW OUT 22u Rser=50m"), "{}", d.text);
        assert!(d.text.contains("C1 OUT 0 47u Rser=10m"), "{}", d.text);
        assert!(d.text.contains("M1 OUT 0 0 Si4410DY"), "{}", d.text);
        assert!(d.text.contains("D1 0 SW DSCH"), "{}", d.text);
        // LTspice knows DSCH-like names from its own library: no .model.
        assert!(!d.text.contains(".model DSCH"), "{}", d.text);
        assert!(d.text.contains(".options plotwinsize=0"), "{}", d.text);
        assert!(
            d.text.contains(".tran 1e-8 1e-3 0e0 1e-8 startup"),
            "{}",
            d.text
        );
        assert!(!d.text.contains(".control"), "{}", d.text);
        assert_eq!(d.models, ["DSCH", "Si4410DY"]);
        // ngspice: the parasitics as their own elements.
        let ng = Options {
            extra: vec![".model SWMOD SW(Ron=10m Roff=1meg Vt=2.5 Vh=0.1)".into()],
            ..Default::default()
        };
        let d = deck_with("buck", &[&sh], None, Scope::Automatic, &a, &ng);
        assert!(d.text.contains("RL1_rs SW L1_rs 50m"), "{}", d.text);
        assert!(d.text.contains("L1 L1_rs OUT 22u"), "{}", d.text);
        assert!(d.text.contains("RC1_rs OUT C1_rs 10m"), "{}", d.text);
        assert!(d.text.contains("C1 C1_rs 0 47u"), "{}", d.text);
        assert!(d.text.contains(".model DSCH D"), "{}", d.text);
        assert!(d.text.contains(".tran 1e-8 1e-3 0e0 1e-8\n"), "{}", d.text);
    }

    /// Writes the buck and the two-pole loop as Trace schematics to
    /// $TRACE_BUCK_OUT and $TRACE_LOOP_OUT (for trying the CLI and the
    /// window on them).
    #[test]
    #[ignore]
    fn write_buck_example() {
        for (var, sheet) in [
            ("TRACE_BUCK_OUT", buck()),
            ("TRACE_LOOP_OUT", two_pole_loop()),
            ("TRACE_VMBUCK_OUT", vm_buck()),
        ] {
            let Some(p) = std::env::var_os(var) else {
                continue;
            };
            let f = crate::schematic::SchFile {
                version: env!("CARGO_PKG_VERSION").into(),
                sheets: vec![crate::schematic::SavedSheet {
                    file: "sheet.SchDoc".into(),
                    sheet,
                    ..Default::default()
                }],
                ..Default::default()
            };
            f.save(std::path::Path::new(&p)).unwrap();
        }
    }

    #[test]
    fn buck_measured_in_ngspice() {
        use crate::spice_meas::{power_report, PowerSetup};
        let Some(exe) = find_ngspice() else {
            return;
        };
        // Without the MOSFET (no model for it in ngspice).
        let mut sh = buck();
        sh.drawing.parts.pop();
        sh.drawing.pins.retain(|p| p.part != 7);
        sh.drawing.tags.truncate(sh.drawing.tags.len() - 3);
        sh.drawing.connect();
        let dir = std::env::temp_dir().join(format!("trace_buck_{}", std::process::id()));
        let a = Analysis::Tran {
            step: 10e-9,
            stop: 1.2e-3,
            start: 0.0,
            max_step: 10e-9,
            startup: false,
        };
        let o = Options {
            raw: Some(dir.join("out.raw")),
            extra: vec![
                ".model SWMOD SW(Ron=10m Roff=1meg Vt=2.5 Vh=0.1)".into(),
                crate::spice_meas::load_step_line("OUT", 0.0, 0.5, 0.9e-3, 1e-6, 0.0),
                ".meas tran vend AVG v(out) FROM=0.7m TO=0.9m".into(),
            ],
            ..Default::default()
        };
        let d = deck_with("buck", &[&sh], None, Scope::Automatic, &a, &o);
        let (r, log) = run_with(Sim::Ngspice, &exe, &d.text, &dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let ps = PowerSetup {
            out: "OUT".into(),
            input: Some("V1".into()),
            loads: vec!["R1".into(), "I_LSTEP".into()],
            sw: Some("SW".into()),
            inductor: Some("L1".into()),
            tol: 0.01,
            step_at: Some(0.9e-3),
            ..Default::default()
        };
        let rows = power_report(&r, &d, &ps).unwrap();
        let get = |k: &str| {
            rows.iter()
                .find(|r| r.0 == k)
                .map(|r| r.1.clone())
                .unwrap_or_else(|| panic!("{k} missing: {rows:?}\n{log}"))
        };
        eprintln!("{rows:#?}");
        // 12 V at 28.5% duty, less the diode and the copper: about 3.1 V.
        let vout: f64 = get("Vout average")
            .split(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(vout > 2.7 && vout < 3.5, "{vout}");
        assert!(get("Switching").starts_with("500"), "{rows:?}");
        let eff = get("Efficiency");
        let e: f64 = eff.split('%').next().unwrap().parse().unwrap();
        assert!(e > 70.0 && e < 98.0, "{eff}");
        assert!(
            rows.iter().any(|r| r.0 == "Load step: recovery"),
            "{rows:?}"
        );
        // The catch diode loses most, then L1's 50 mΩ.
        let lost = get("Losses by part");
        assert!(lost.starts_with("D1 "), "{lost}");
        assert!(lost.contains("L1 "), "{lost}");
        let m = r.measures.iter().find(|m| m.0 == "vend").expect(&log);
        assert!((m.1 - vout).abs() < 0.2, "{m:?} {vout}");
    }

    /// An LTspice raw file: UTF-16 header, binary values.
    fn ltspice_raw(plot: &str, flags: &str, names: &[&str], data: &[u8], points: usize) -> Vec<u8> {
        let mut h = format!(
            "Title: * deck.net\nDate: Thu Dec 11 2026\nPlotname: {plot}\nFlags: {flags}\nNo. Variables: {}\nNo. Points: {points}\nOffset:   0.0000000000000000e+000\nCommand: Linear Technology Corporation LTspice\nVariables:\n",
            names.len()
        );
        for (i, n) in names.iter().enumerate() {
            let kind = if i == 0 { "time" } else { "voltage" };
            h += &format!("\t{i}\t{n}\t{kind}\n");
        }
        h += "Binary:\n";
        let mut b: Vec<u8> = h.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        b.extend_from_slice(data);
        b
    }

    #[test]
    fn reads_ltspice_binary_raw_and_log() {
        // Transient, compressed: time in doubles (one negative), the
        // rest in floats.
        let mut data = Vec::new();
        for (t, v, i) in [
            (0.0f64, 0.0f32, 0.0f32),
            (-1e-6, 1.5, 0.25),
            (2e-6, 3.3, 0.5),
        ] {
            data.extend_from_slice(&t.to_le_bytes());
            data.extend_from_slice(&v.to_le_bytes());
            data.extend_from_slice(&i.to_le_bytes());
        }
        let b = ltspice_raw(
            "Transient Analysis",
            "real forward",
            &["time", "V(out)", "I(L1)"],
            &data,
            3,
        );
        let r = read_raw_bytes(&b).unwrap();
        assert_eq!(r.names, ["time", "V(out)", "I(L1)"]);
        assert_eq!(r.axis(), [0.0, 1e-6, 2e-6]);
        assert_eq!(r.voltage("OUT").unwrap()[2] as f32, 3.3);
        assert_eq!(r.current("L1").unwrap()[1], 0.25);
        // numdgt over 6: all doubles.
        let mut data = Vec::new();
        for x in [0.0f64, 1.0, 1e-6, 2.0] {
            data.extend_from_slice(&x.to_le_bytes());
        }
        let b = ltspice_raw(
            "Transient Analysis",
            "real forward double",
            &["time", "V(a)"],
            &data,
            2,
        );
        let r = read_raw_bytes(&b).unwrap();
        assert_eq!(r.real("v(a)").unwrap(), [1.0, 2.0]);
        // AC: complex doubles throughout.
        let mut data = Vec::new();
        for x in [10.0f64, 0.0, 1.0, -0.5, 100.0, 0.0, 0.5, -0.25] {
            data.extend_from_slice(&x.to_le_bytes());
        }
        let b = ltspice_raw(
            "AC Analysis",
            "complex forward log",
            &["frequency", "V(out)"],
            &data,
            2,
        );
        let r = read_raw_bytes(&b).unwrap();
        assert!(r.complex);
        assert_eq!(r.get("V(OUT)").unwrap()[1], [0.5, -0.25]);
        assert_eq!(r.axis(), [10.0, 100.0]);
        // The log's measures, and ngspice's.
        let log = "Circuit: * deck.net\n\nvavg: AVG(v(out))=3.30012 FROM 0.0007 TO 0.0009\nvpp: PP(v(out))=0.0481 FROM 0.0007 TO 0.0009\ntnom = 27\nTotal elapsed time: 1.2 seconds.\n";
        let m = measures(log);
        assert!(m.contains(&("vavg".into(), 3.30012)), "{m:?}");
        assert!(m.contains(&("vpp".into(), 0.0481)), "{m:?}");
        let m =
            measures("vend                =  2.848121e+00 from=  7.000000e-04 to=  9.000000e-04\n");
        assert_eq!(m, [("vend".to_string(), 2.848121)]);
    }

    /// A two-pole feedback loop: an amplifier of gain 100 (E1) driving
    /// RC poles at 159 Hz and 15.9 kHz (E2 buffers between), the output
    /// halved back to its inverting input.
    fn two_pole_loop() -> Sheet {
        sheet_of(&[
            ("V1", "DC 1", "", &[("1", "1", "VREF"), ("2", "2", "GND")]),
            (
                "E1",
                "",
                "SPICE: E{D} {1} 0 {2} {3} 100",
                &[("1", "1", "A"), ("2", "2", "VREF"), ("3", "3", "FB")],
            ),
            ("R3", "1k", "", &[("1", "1", "A"), ("2", "2", "P1")]),
            ("C3", "1u", "", &[("1", "1", "P1"), ("2", "2", "GND")]),
            (
                "E2",
                "",
                "SPICE: E{D} {1} 0 {2} 0 1",
                &[("1", "1", "B"), ("2", "2", "P1")],
            ),
            ("R4", "1k", "", &[("1", "1", "B"), ("2", "2", "OUT")]),
            ("C4", "10n", "", &[("1", "1", "OUT"), ("2", "2", "GND")]),
            ("R1", "10k", "", &[("1", "1", "OUT"), ("2", "2", "FB")]),
            ("R2", "10k", "", &[("1", "1", "FB"), ("2", "2", "GND")]),
        ])
    }

    /// A closed-loop voltage-mode buck, 12 V to 3.3 V at 200 kHz: a
    /// transconductance error amplifier (G1, 1 mS, 10 MΩ) with type II
    /// compensation to ground (9.1k + 5.1n, 180p) and clamps (0 to
    /// 2.3 V), a 23k/10k divider to 1 V, a switch closed while the error
    /// voltage is above a 0-2 V ramp, a catch diode, 22 µH and 100 µF
    /// with 150 mΩ (its zero near the crossover), 3.3 Ω.
    fn vm_buck() -> Sheet {
        sheet_of(&[
            ("V1", "DC 12", "", &[("1", "1", "VIN"), ("2", "2", "GND")]),
            ("V2", "DC 1", "", &[("1", "1", "VREF"), ("2", "2", "GND")]),
            (
                "V3",
                "PULSE(0 2 0 4.8u 100n 50n 5u)",
                "",
                &[("1", "1", "RAMP"), ("2", "2", "GND")],
            ),
            ("V4", "DC 2.3", "", &[("1", "1", "VCL"), ("2", "2", "GND")]),
            (
                "G1",
                "",
                "SPICE: G{D} 0 {1} {2} {3} 1m",
                &[("1", "1", "EA"), ("2", "2", "VREF"), ("3", "3", "FB")],
            ),
            ("R6", "10meg", "", &[("1", "1", "EA"), ("2", "2", "GND")]),
            ("R3", "9.1k", "", &[("1", "1", "EA"), ("2", "2", "CMP")]),
            ("C3", "5.1n", "", &[("1", "1", "CMP"), ("2", "2", "GND")]),
            ("C4", "180p", "", &[("1", "1", "EA"), ("2", "2", "GND")]),
            ("D2", "DSCH", "", &[("1", "A", "EA"), ("2", "K", "VCL")]),
            ("D3", "DSCH", "", &[("1", "A", "GND"), ("2", "K", "EA")]),
            (
                "S1",
                "",
                "SPICE: S{D} {1} {2} {3} {4} SWMOD",
                &[
                    ("1", "1", "VIN"),
                    ("2", "2", "SW"),
                    ("3", "3", "EA"),
                    ("4", "4", "RAMP"),
                ],
            ),
            ("D1", "DSCH", "", &[("1", "A", "GND"), ("2", "K", "SW")]),
            (
                "L1",
                "22uH Rser=30m",
                "",
                &[("1", "1", "SW"), ("2", "2", "OUT")],
            ),
            (
                "C1",
                "100uF ESR=150m",
                "",
                &[("1", "1", "OUT"), ("2", "2", "GND")],
            ),
            ("R5", "3.3", "", &[("1", "1", "OUT"), ("2", "2", "GND")]),
            ("R1", "23k", "", &[("1", "1", "OUT"), ("2", "2", "FB")]),
            ("R2", "10k", "", &[("1", "1", "FB"), ("2", "2", "GND")]),
        ])
    }

    #[test]
    fn loop_gain_by_ac_and_by_transient() {
        use crate::spice_loop::{db, fra, from_ac, log_freqs, margins};
        let sh = two_pole_loop();
        let mut o = Options {
            loop_break: Some(("R1".into(), "1".into())),
            ..Default::default()
        };
        let a = Analysis::Ac {
            per_decade: 50,
            start: 10.0,
            stop: 1e6,
        };
        let d = deck_with("loop", &[&sh], None, Scope::Automatic, &a, &o);
        assert_eq!(d.loop_nodes, Some(("OUT_LB".into(), "OUT".into())));
        assert!(d.text.contains("R1 OUT_LB FB 10k"), "{}", d.text);
        assert!(d.text.contains("V_INJ OUT_LB OUT AC 1"), "{}", d.text);
        let Some(exe) = find_ngspice() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("trace_loop_{}", std::process::id()));
        o.raw = Some(dir.join("out.raw"));
        let d = deck_with("loop", &[&sh], None, Scope::Automatic, &a, &o);
        let (r, log) = run_with(Sim::Ngspice, &exe, &d.text, &dir).unwrap();
        let t = from_ac(&r, "OUT_LB", "OUT").unwrap_or_else(|| panic!("{}\n{log}", d.text));
        let m = margins(&t);
        // By hand (the divider loads the second pole a little): 50 at DC,
        // crossover near 7 kHz, phase margin near 68°.
        assert!((m.dc_gain - 20.0 * 50f64.log10()).abs() < 0.5, "{m:?}");
        let fc = m.crossover.unwrap();
        assert!(fc > 6e3 && fc < 8e3, "{m:?}");
        assert!((m.phase_margin.unwrap() - 68.0).abs() < 4.0, "{m:?}");
        // The same loop by injecting sines in transient runs.
        let freqs = log_freqs(1e3, 3e4, 3);
        let ft = fra(
            Sim::Ngspice,
            &exe,
            &dir,
            &freqs,
            0.01,
            0.02,
            10.0,
            0.0,
            |inj, an| {
                let o = Options {
                    loop_break: Some(("R1".into(), "1".into())),
                    inject: inj.into(),
                    raw: Some(dir.join("out.raw")),
                    ..Default::default()
                };
                deck_with("loop", &[&sh], None, Scope::Automatic, an, &o)
            },
            |_, _| true,
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        for (f, tt) in &ft {
            // The AC value at the nearest point (50 a decade).
            let (_, ta) = t
                .iter()
                .min_by(|x, y| (x.0 / f).ln().abs().total_cmp(&(y.0 / f).ln().abs()))
                .unwrap();
            let fa = t.iter().find(|x| x.1 == *ta).unwrap().0;
            // Close in frequency only to 2.3%: compare loosely.
            assert!(
                (db(*tt) - db(*ta)).abs() < 0.5 + 40.0 * (fa / f).ln().abs(),
                "{f}: {tt:?} vs {ta:?}"
            );
            let dp = crate::spice_loop::deg(*tt) - crate::spice_loop::deg(*ta);
            assert!(
                dp.abs() < 3.0 + 200.0 * (fa / f).ln().abs(),
                "{f}: {tt:?} vs {ta:?}"
            );
        }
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
