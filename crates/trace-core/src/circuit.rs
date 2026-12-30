//! RF circuits of any shape: parts between nodes, solved for S at every
//! port. Values may be variables shared by parts, have a range to be tuned
//! over and a tolerance; goals say what is wanted over which band, `tune`
//! looks for it, `yields` says how many of those made will keep it.
//!
//! A circuit is a text, one thing a line (`parse`, `text`), and may be drawn:
//! then its nodes come from where the parts and wires are (`join`).

use crate::fdtd::Cx;
use crate::filter_line::Sub;
use crate::reflectless::wave;
use crate::touchstone::Network;
use faer::c64;
use std::collections::HashMap;
use std::f64::consts::PI;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const C0: f64 = 299_792_458.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Port,
    PortPair,
    Ground,
    R,
    L,
    C,
    Line,
    Strip,
    Stub,
    Via,
    Pair,
    StripPair,
    Coil,
    Amp,
    File,
}

/// A value a kind of part has: its key, what it is, its unit, a first value
/// and the least and most that make sense.
pub struct Key {
    pub key: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub first: f64,
    pub least: f64,
    pub most: f64,
}

const fn key(
    key: &'static str,
    label: &'static str,
    unit: &'static str,
    first: f64,
    least: f64,
    most: f64,
) -> Key {
    Key {
        key,
        label,
        unit,
        first,
        least,
        most,
    }
}

const Z: Key = key("z", "Impedance", "Ω", 50.0, 0.1, 2000.0);
const DEG: Key = key("deg", "Length", "°", 90.0, 0.0, 3600.0);
const AT: Key = key("f", "at", "GHz", 4.0, 1e-6, 1000.0);
const W: Key = key("w", "Width", "mm", 1.0, 0.01, 100.0);
const LONG: Key = key("l", "Length", "mm", 10.0, 0.0, 10000.0);
const LOSS: Key = key("loss", "Loss there", "dB", 0.0, 0.0, 100.0);

impl Kind {
    /// In a text, to people, and the letter its names begin with.
    pub const ALL: [(Kind, &'static str, &'static str, &'static str); 15] = [
        (Kind::Port, "port", "Port", "P"),
        (Kind::PortPair, "port2", "Differential port", "P"),
        (Kind::Ground, "ground", "Ground", "G"),
        (Kind::R, "r", "Resistor", "R"),
        (Kind::L, "l", "Inductor", "L"),
        (Kind::C, "c", "Capacitor", "C"),
        (Kind::Line, "line", "Ideal line", "T"),
        (Kind::Strip, "strip", "Strip on the laminate", "M"),
        (Kind::Stub, "stub", "Open stub on the laminate", "S"),
        (Kind::Via, "via", "Via to ground", "V"),
        (Kind::Pair, "pair", "Ideal coupled lines", "K"),
        (
            Kind::StripPair,
            "strips",
            "Coupled strips on the laminate",
            "Q",
        ),
        (Kind::Coil, "coil", "Ideal transformer", "X"),
        (Kind::Amp, "amp", "Amplifier or pad", "A"),
        (Kind::File, "file", "Touchstone file", "N"),
    ];

    fn row(self) -> &'static (Kind, &'static str, &'static str, &'static str) {
        &Kind::ALL[self as usize]
    }
    pub fn word(self) -> &'static str {
        self.row().1
    }
    pub fn label(self) -> &'static str {
        self.row().2
    }
    pub fn letter(self) -> &'static str {
        self.row().3
    }

    pub fn keys(self) -> &'static [Key] {
        const PORT: [Key; 1] = [Z];
        const PORT2: [Key; 1] = [key("z", "Impedance", "Ω", 100.0, 0.1, 2000.0)];
        const R: [Key; 1] = [key("r", "Resistance", "Ω", 50.0, 1e-3, 1e9)];
        const L: [Key; 2] = [
            key("l", "Inductance", "nH", 2.2, 1e-6, 1e9),
            key("q", "Quality (0: no loss)", "", 0.0, 0.0, 1e6),
        ];
        const C: [Key; 2] = [
            key("c", "Capacitance", "pF", 1.0, 1e-6, 1e9),
            key("q", "Quality (0: no loss)", "", 0.0, 0.0, 1e6),
        ];
        const LINE: [Key; 4] = [Z, DEG, AT, LOSS];
        const STRIP: [Key; 2] = [W, LONG];
        const VIA: [Key; 1] = [key("d", "Hole", "mm", 0.3, 0.05, 10.0)];
        const PAIR: [Key; 5] = [
            key("ze", "Even impedance", "Ω", 60.0, 0.1, 2000.0),
            key("zo", "Odd impedance", "Ω", 42.0, 0.1, 2000.0),
            DEG,
            AT,
            LOSS,
        ];
        const STRIPS: [Key; 3] = [W, key("s", "Gap", "mm", 0.2, 0.005, 50.0), LONG];
        const COIL: [Key; 1] = [key("n", "Turns, first to second", "", 1.0, 1e-3, 1e3)];
        const AMP: [Key; 4] = [
            key("gain", "Gain", "dB", 15.0, -200.0, 200.0),
            key("back", "Backwards", "dB", -200.0, -200.0, 200.0),
            key("match", "Reflected", "dB", -200.0, -200.0, 0.0),
            Z,
        ];
        match self {
            Kind::Port => &PORT,
            Kind::PortPair => &PORT2,
            Kind::Ground | Kind::File => &[],
            Kind::R => &R,
            Kind::L => &L,
            Kind::C => &C,
            Kind::Line => &LINE,
            Kind::Strip | Kind::Stub => &STRIP,
            Kind::Via => &VIA,
            Kind::Pair => &PAIR,
            Kind::StripPair => &STRIPS,
            Kind::Coil => &COIL,
            Kind::Amp => &AMP,
        }
    }

    /// Whether its copper is on the laminate.
    pub fn laid(self) -> bool {
        matches!(self, Kind::Strip | Kind::Stub | Kind::Via | Kind::StripPair)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Num {
    Is(f64),
    /// So many times a variable.
    Of(f64, String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Val {
    pub n: Num,
    /// May be tuned from one to the other.
    pub range: Option<[f64; 2]>,
    /// Off by up to so much, %; else as `Spread` says for its kind.
    pub off: Option<f64>,
}

impl From<f64> for Val {
    fn from(v: f64) -> Val {
        Val {
            n: Num::Is(v),
            range: None,
            off: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Part {
    pub kind: Kind,
    pub name: String,
    /// By pin; "0" is ground.
    pub nodes: Vec<String>,
    /// As `Kind::keys` has them.
    pub vals: Vec<Val>,
    /// A `File`'s path, as written, and what is in it.
    pub path: String,
    pub net: Option<Arc<Network>>,
    /// Drawn there: where its first pin is, and its quarter turns.
    pub at: Option<[i32; 2]>,
    pub turn: u8,
}

impl PartialEq for Part {
    fn eq(&self, o: &Part) -> bool {
        (self.kind, &self.name, &self.nodes, &self.vals) == (o.kind, &o.name, &o.nodes, &o.vals)
            && (&self.path, self.at, self.turn) == (&o.path, o.at, o.turn)
    }
}

impl Part {
    pub fn new(kind: Kind, name: &str) -> Part {
        Part {
            kind,
            name: name.into(),
            nodes: Vec::new(),
            vals: kind.keys().iter().map(|k| k.first.into()).collect(),
            path: String::new(),
            net: None,
            at: None,
            turn: 0,
        }
    }

    /// Where its pins are, in steps from the first, before it is turned.
    pub fn pins(&self) -> Vec<[i32; 2]> {
        match self.kind {
            Kind::Port | Kind::Ground | Kind::Stub | Kind::Via => vec![[0, 0]],
            Kind::PortPair => vec![[0, 0], [0, 2]],
            Kind::Pair | Kind::StripPair => vec![[0, 0], [6, 0], [0, 2], [6, 2]],
            Kind::Coil => vec![[0, 0], [0, 4], [4, 0], [4, 4]],
            Kind::File => {
                let n = self
                    .net
                    .as_ref()
                    .map_or(self.nodes.len().max(2), |n| n.ports) as i32;
                let left = (n + 1) / 2;
                (0..n)
                    .map(|i| {
                        if i < left {
                            [0, 2 * i]
                        } else {
                            [6, 2 * (i - left)]
                        }
                    })
                    .collect()
            }
            _ => vec![[0, 0], [4, 0]],
        }
    }

    pub fn turned(&self, p: [i32; 2]) -> [i32; 2] {
        (0..self.turn % 4).fold(p, |[x, y], _| [-y, x])
    }

    /// Where its pins are on the sheet.
    pub fn places(&self) -> Vec<[i32; 2]> {
        let Some([x, y]) = self.at else {
            return Vec::new();
        };
        (self.pins().into_iter())
            .map(|p| {
                let [a, b] = self.turned(p);
                [x + a, y + b]
            })
            .collect()
    }
}

/// What is done to a wave's number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fun {
    Db,
    Mag,
    Ang,
    /// Group delay, ps.
    Delay,
    Vswr,
    /// What a port sees, Ω: real and imaginary part.
    Re,
    Im,
    /// Rollett's and Edwards' stability; over 1: no passive ends make it
    /// oscillate.
    K,
    Mu,
    /// The most gain there is, dB; where it is not stable, the most that is.
    Gmax,
}

const FUNS: [(&str, Fun, &str); 10] = [
    ("db", Fun::Db, "dB"),
    ("mag", Fun::Mag, ""),
    ("ang", Fun::Ang, "°"),
    ("delay", Fun::Delay, "ps"),
    ("vswr", Fun::Vswr, ""),
    ("re", Fun::Re, "Ω"),
    ("im", Fun::Im, "Ω"),
    ("k", Fun::K, ""),
    ("mu", Fun::Mu, ""),
    ("gmax", Fun::Gmax, "dB"),
];

/// Something read from S, such as `dB(S21)`, `ang(S21)-ang(S31)` or
/// `re(Z11)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Measure {
    pub text: String,
    terms: Vec<(f64, Fun, usize, usize)>,
}

impl Measure {
    pub fn parse(t: &str) -> Result<Measure, String> {
        let bad = || {
            format!(
                "\"{t}\": such as dB(S21), ang(S21)-ang(S31), delay(S21), vswr(S11), re(Z11), k, mu"
            )
        };
        let s: String = (t.chars().filter(|c| !c.is_whitespace()))
            .collect::<String>()
            .to_ascii_lowercase();
        let (mut terms, mut at) = (Vec::new(), 0);
        while at < s.len() {
            let r = &s[at..];
            let sign = if r.starts_with('-') { -1.0 } else { 1.0 };
            let skip = usize::from(r.starts_with(['-', '+']));
            if skip == 0 && at > 0 {
                return Err(bad());
            }
            let r = &r[skip..];
            let n = r.find(['(', '+', '-']).unwrap_or(r.len());
            let f = FUNS.iter().find(|f| f.0 == &r[..n]).ok_or_else(bad)?.1;
            if !r[n..].starts_with('(') {
                if !matches!(f, Fun::K | Fun::Mu | Fun::Gmax) {
                    return Err(bad());
                }
                terms.push((sign, f, 2, 1));
                at += skip + n;
                continue;
            }
            let end = r.find("))").map_or_else(|| r.find(')'), |e| Some(e + 1));
            // (S(10,2) has a bracket of its own.)
            let close = match r[n + 1..].find('(') {
                Some(q) if r.find(')').is_some_and(|c| n + 1 + q < c) => end,
                _ => r.find(')'),
            };
            let close = close.ok_or_else(bad)?;
            let i = r[n + 1..close].trim_start_matches(['s', 'z']);
            let i = i.trim_matches(['(', ')']);
            let (a, b) = match i.split_once([',', '_']) {
                Some(p) => p,
                None if i.len() == 2 && i.is_ascii() => i.split_at(1),
                None => return Err(bad()),
            };
            let port = |v: &str| v.parse::<usize>().ok().filter(|v| *v > 0);
            terms.push((sign, f, port(a).ok_or_else(bad)?, port(b).ok_or_else(bad)?));
            at += skip + close + 1;
        }
        if terms.is_empty() {
            return Err(bad());
        }
        Ok(Measure {
            text: t.trim().into(),
            terms,
        })
    }

    pub fn unit(&self) -> &'static str {
        FUNS.iter()
            .find(|f| f.1 == self.terms[0].1)
            .map_or("", |f| f.2)
    }

    /// How far off is as bad as 1 dB.
    fn scale(&self) -> f64 {
        match self.terms[0].1 {
            Fun::Db | Fun::Gmax => 1.0,
            Fun::Mag => 0.05,
            Fun::Ang | Fun::Delay | Fun::Re | Fun::Im => 5.0,
            Fun::Vswr => 0.2,
            Fun::K | Fun::Mu => 0.1,
        }
    }

    fn slow(&self) -> bool {
        self.terms.iter().any(|t| t.1 == Fun::Delay)
    }

    fn ports(&self) -> usize {
        self.terms.iter().map(|t| t.2.max(t.3)).max().unwrap_or(0)
    }

    pub fn of(&self, p: &Point) -> f64 {
        let v = (self.terms.iter()).fold(0.0, |v, t| v + t.0 * p.get(t.1, t.2, t.3));
        if self.terms[0].1 == Fun::Ang {
            turn(v)
        } else {
            v
        }
    }
}

/// Into -180 to 180.
fn turn(v: f64) -> f64 {
    let v = v.rem_euclid(360.0);
    if v > 180.0 {
        v - 360.0
    } else {
        v
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Want {
    Above(f64),
    Below(f64),
    /// That, give or take.
    Near(f64, f64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Goal {
    pub what: Measure,
    pub want: Want,
    /// GHz.
    pub lo: f64,
    pub hi: f64,
    pub weight: f64,
}

impl Goal {
    /// `dB(S21) > -1 from 3.8 to 4.2 weight 2`, `ang(S21)-ang(S31) = 90 +- 5
    /// from 2 to 3`.
    pub fn parse(t: &str) -> Result<Goal, String> {
        let k = t
            .find(['<', '>', '='])
            .ok_or(format!("\"{t}\": a goal has <, > or ="))?;
        let what = Measure::parse(&t[..k])?;
        let rest = t[k + 1..].trim_start_matches('=').replace("+-", " +- ");
        let w: Vec<&str> = rest.split_whitespace().collect();
        let num = |v: Option<&&str>, n: &str| -> Result<f64, String> {
            (v.and_then(|v| v.parse::<f64>().ok())
                .filter(|v| v.is_finite()))
            .ok_or(format!("\"{t}\": a number is missing after {n}"))
        };
        let v = num(w.first(), &t[k..=k])?;
        let after = |n: &str| {
            w.iter()
                .position(|q| q.eq_ignore_ascii_case(n))
                .map(|i| i + 1)
        };
        let of = |n: &str| after(n).map(|i| num(w.get(i), n)).transpose();
        let (lo, hi) = match (of("from")?, of("to")?, of("at")?) {
            (Some(a), Some(b), _) if a <= b => (a, b),
            (None, None, Some(a)) => (a, a),
            _ => {
                return Err(format!(
                    "\"{t}\": say over which band: from 3.8 to 4.2 (GHz)"
                ))
            }
        };
        let want = match &t[k..=k] {
            "<" => Want::Below(v),
            ">" => Want::Above(v),
            _ => Want::Near(v, of("+-")?.unwrap_or(0.0).abs()),
        };
        Ok(Goal {
            what,
            want,
            lo,
            hi,
            weight: of("weight")?.unwrap_or(1.0).max(0.0),
        })
    }

    pub fn text(&self) -> String {
        let mut o = match self.want {
            Want::Below(v) => format!("{} < {v}", self.what.text),
            Want::Above(v) => format!("{} > {v}", self.what.text),
            Want::Near(v, q) => format!("{} = {v} +- {q}", self.what.text),
        };
        let _ = write!(o, " from {} to {}", self.lo, self.hi);
        if self.weight != 1.0 {
            let _ = write!(o, " weight {}", self.weight);
        }
        o
    }

    /// Short of the goal, in its measure's unit; under 0: that much to spare.
    pub fn short(&self, v: f64) -> f64 {
        let s = match self.want {
            Want::Below(w) => v - w,
            Want::Above(w) => w - v,
            Want::Near(w, q) if self.what.terms[0].1 == Fun::Ang => turn(v - w).abs() - q,
            Want::Near(w, q) => (v - w).abs() - q,
        };
        if s.is_finite() {
            s
        } else {
            1e3
        }
    }

    fn fs(&self, n: usize) -> Vec<f64> {
        spread_out(self.lo, self.hi, n)
    }
}

fn spread_out(lo: f64, hi: f64, n: usize) -> Vec<f64> {
    if hi <= lo || n < 2 {
        return vec![lo];
    }
    (0..n)
        .map(|i| lo + (hi - lo) * i as f64 / (n - 1) as f64)
        .collect()
}

/// How far what is made is off, up to: % of a part's value, mm of a
/// strip's width, % of the laminate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spread {
    pub r: f64,
    pub l: f64,
    pub c: f64,
    pub w: f64,
    pub er: f64,
    pub h: f64,
}

impl Default for Spread {
    fn default() -> Spread {
        Spread {
            r: 1.0,
            l: 5.0,
            c: 5.0,
            w: 0.02,
            er: 1.5,
            h: 5.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Circuit {
    pub vars: Vec<(String, Val)>,
    pub parts: Vec<Part>,
    pub sub: Sub,
    pub spread: Spread,
    /// GHz, and how many points.
    pub lo: f64,
    pub hi: f64,
    pub points: usize,
    pub goals: Vec<Goal>,
    /// What is drawn against frequency.
    pub plots: Vec<Measure>,
    /// As drawn: from one end to the other, in steps, and nodes named.
    pub wires: Vec<[i32; 4]>,
    pub labels: Vec<([i32; 2], String)>,
}

impl Default for Circuit {
    fn default() -> Circuit {
        Circuit {
            vars: Vec::new(),
            parts: Vec::new(),
            sub: Sub {
                strip: false,
                er: 3.66,
                tand: 0.0037,
                h: 0.508,
                t: 0.035,
                rough: 0.0,
                sigma: crate::filter_line::COPPER,
            },
            spread: Spread::default(),
            lo: 1.0,
            hi: 6.0,
            points: 201,
            goals: Vec::new(),
            plots: Vec::new(),
            wires: Vec::new(),
            labels: Vec::new(),
        }
    }
}

/// A number, or a variable's name with a factor: `2.2[1..5]~5%`.
pub fn val(t: &str) -> Result<Val, String> {
    let bad =
        || format!("\"{t}\": such as 2.2, 2.2[1..5] (may be tuned), 2.2~5% (off by), W1 or 2*W1");
    let mut s = t.trim();
    let mut v = Val::from(0.0);
    if let Some((a, b)) = s.split_once('~') {
        v.off = Some(b.trim().trim_end_matches('%').parse().map_err(|_| bad())?);
        s = a.trim();
    }
    if let Some((a, b)) = s.split_once('[') {
        let (l, h) = b.trim_end_matches(']').split_once("..").ok_or_else(bad)?;
        let (l, h): (f64, f64) = (
            l.trim().parse().map_err(|_| bad())?,
            h.trim().parse().map_err(|_| bad())?,
        );
        if l >= h || l.is_nan() || h.is_nan() {
            return Err(bad());
        }
        v.range = Some([l, h]);
        s = a.trim();
    }
    let name = |n: &str| {
        n.starts_with(|c: char| c.is_ascii_alphabetic())
            && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    v.n = match (s.parse::<f64>(), s.split_once('*')) {
        (Ok(q), _) if q.is_finite() => Num::Is(q),
        (_, Some((k, n))) if name(n.trim()) => {
            Num::Of(k.trim().parse().map_err(|_| bad())?, n.trim().into())
        }
        _ if name(s) => Num::Of(1.0, s.into()),
        _ => return Err(bad()),
    };
    Ok(v)
}

/// A number, short.
fn said(v: f64) -> String {
    let t = format!("{v:.6}");
    if v != 0.0 && v.abs() < 1e-3 {
        return format!("{v:e}");
    }
    t.trim_end_matches('0').trim_end_matches('.').into()
}

pub fn val_text(v: &Val) -> String {
    let mut o = match &v.n {
        Num::Is(v) => said(*v),
        Num::Of(k, n) if *k == 1.0 => n.clone(),
        Num::Of(k, n) => format!("{}*{n}", said(*k)),
    };
    if let Some([a, b]) = v.range {
        let _ = write!(o, "[{}..{}]", said(a), said(b));
    }
    if let Some(p) = v.off {
        let _ = write!(o, "~{}%", said(p));
    }
    o
}

impl Circuit {
    /// From its text; files are looked for beside `dir`.
    pub fn parse(text: &str, dir: Option<&std::path::Path>) -> Result<Circuit, String> {
        let mut c = Circuit::default();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            c.take(line, dir)
                .map_err(|e| format!("Line {}: {e}", n + 1))?;
        }
        if !c.parts.is_empty() && c.parts.iter().all(|p| p.at.is_some()) {
            c.join();
        }
        Ok(c)
    }

    fn take(&mut self, line: &str, dir: Option<&std::path::Path>) -> Result<(), String> {
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let w: Vec<&str> = rest.split_whitespace().collect();
        let word = word.to_ascii_lowercase();
        let nums = |n: usize| -> Result<Vec<f64>, String> {
            let v: Vec<f64> = w.iter().take(n).filter_map(|v| v.parse().ok()).collect();
            if v.len() == n {
                Ok(v)
            } else {
                Err(format!("{word} takes {n} numbers"))
            }
        };
        let pairs = |f: &mut dyn FnMut(&str, &str) -> Result<bool, String>| {
            for t in &w {
                let (k, v) = t.split_once('=').ok_or(format!("{t}: key=value"))?;
                if !f(k, v)? {
                    return Err(format!("{word} has no {k}"));
                }
            }
            Ok(())
        };
        let num = |v: &str| v.parse::<f64>().map_err(|_| format!("{v}: a number"));
        match word.as_str() {
            "var" => {
                let (n, v) = rest.trim().split_once([' ', '=']).ok_or("var NAME VALUE")?;
                let v = val(v.trim_matches(['=', ' ']))?;
                if !matches!(v.n, Num::Is(_)) {
                    return Err("a variable is a number".into());
                }
                self.vars.push((n.trim().into(), v));
            }
            "sub" => {
                let s = &mut self.sub;
                pairs(&mut |k, v| {
                    match k {
                        "er" => s.er = num(v)?,
                        "tand" => s.tand = num(v)?,
                        "h" => s.h = num(v)?,
                        "t" => s.t = num(v)?,
                        "rough" => s.rough = num(v)?,
                        "strip" => s.strip = v == "yes",
                        _ => return Ok(false),
                    }
                    Ok(true)
                })?;
                if s.er < 1.0 || s.h <= 0.0 || s.t < 0.0 {
                    return Err("such a laminate there is not".into());
                }
            }
            "spread" => {
                let s = &mut self.spread;
                pairs(&mut |k, v| {
                    *match k {
                        "r" => &mut s.r,
                        "l" => &mut s.l,
                        "c" => &mut s.c,
                        "w" => &mut s.w,
                        "er" => &mut s.er,
                        "h" => &mut s.h,
                        _ => return Ok(false),
                    } = num(v)?.abs();
                    Ok(true)
                })?;
            }
            "sweep" => {
                let v = nums(3)?;
                if v[0] <= 0.0 || v[1] < v[0] {
                    return Err("sweep FROM TO POINTS (GHz)".into());
                }
                (self.lo, self.hi, self.points) = (v[0], v[1], (v[2] as usize).clamp(1, 20001));
            }
            "goal" => self.goals.push(Goal::parse(rest)?),
            "plot" => self.plots.push(Measure::parse(rest)?),
            "wire" => {
                let v = nums(4)?;
                self.wires.push([0, 1, 2, 3].map(|i| v[i] as i32));
            }
            "label" => {
                let v = nums(2)?;
                let n = w.get(2).ok_or("label X Y NAME")?;
                self.labels.push(([v[0] as i32, v[1] as i32], (*n).into()));
            }
            _ => {
                let k = (Kind::ALL.iter().find(|k| k.1 == word))
                    .ok_or(format!("\"{word}\" is no part"))?
                    .0;
                let name = w.first().ok_or(format!("{word} NAME NODES..."))?;
                if self.parts.iter().any(|p| p.name == *name) {
                    return Err(format!("there is a {name} already"));
                }
                let mut p = Part::new(k, name);
                for t in &w[1..] {
                    let Some((key, v)) = t.split_once('=') else {
                        let n = if t.eq_ignore_ascii_case("gnd") {
                            "0"
                        } else {
                            t
                        };
                        p.nodes.push(n.into());
                        continue;
                    };
                    if key == "at" {
                        let v: Vec<i32> = v.split(',').filter_map(|v| v.parse().ok()).collect();
                        let [x, y, t] = v[..] else {
                            return Err("at=X,Y,TURNS".into());
                        };
                        (p.at, p.turn) = (Some([x, y]), t.rem_euclid(4) as u8);
                    } else if key == "path" && k == Kind::File {
                        p.path = v.replace("%20", " ");
                    } else if let Some(i) = k.keys().iter().position(|q| q.key == key) {
                        p.vals[i] = val(v)?;
                    } else {
                        return Err(format!("{word} has no {key}"));
                    }
                }
                if k == Kind::File {
                    let q = std::path::Path::new(&p.path);
                    let q = dir.map_or(q.to_path_buf(), |d| d.join(q));
                    p.net = Some(Arc::new(crate::touchstone::read(&q)?));
                }
                let pins = p.pins().len();
                if p.at.is_none() && p.nodes.len() != pins && k != Kind::Ground {
                    return Err(format!(
                        "{name} has {pins} pins, {} nodes given",
                        p.nodes.len()
                    ));
                }
                self.parts.push(p);
            }
        }
        Ok(())
    }

    pub fn text(&self) -> String {
        let mut o = String::from("# RF circuit (Trace)\n");
        let s = &self.sub;
        let _ = write!(o, "sub er={} tand={} h={} t={}", s.er, s.tand, s.h, s.t);
        if s.rough != 0.0 {
            let _ = write!(o, " rough={}", s.rough);
        }
        if s.strip {
            o += " strip=yes";
        }
        let s = &self.spread;
        let _ = writeln!(
            o,
            "\nspread r={} l={} c={} w={} er={} h={}\nsweep {} {} {}",
            s.r, s.l, s.c, s.w, s.er, s.h, self.lo, self.hi, self.points
        );
        for (n, v) in &self.vars {
            let _ = writeln!(o, "var {n} {}", val_text(v));
        }
        for p in &self.parts {
            let _ = write!(o, "{} {}", p.kind.word(), p.name);
            for n in &p.nodes {
                let _ = write!(o, " {n}");
            }
            for (k, v) in p.kind.keys().iter().zip(&p.vals) {
                let _ = write!(o, " {}={}", k.key, val_text(v));
            }
            if p.kind == Kind::File {
                let _ = write!(o, " path={}", p.path.replace(' ', "%20"));
            }
            if let Some([x, y]) = p.at {
                let _ = write!(o, " at={x},{y},{}", p.turn);
            }
            o.push('\n');
        }
        for [a, b, c, d] in &self.wires {
            let _ = writeln!(o, "wire {a} {b} {c} {d}");
        }
        for ([x, y], n) in &self.labels {
            let _ = writeln!(o, "label {x} {y} {n}");
        }
        for g in &self.goals {
            let _ = writeln!(o, "goal {}", g.text());
        }
        for p in &self.plots {
            let _ = writeln!(o, "plot {}", p.text);
        }
        o
    }

    /// A name of its own for one more such part.
    pub fn free_name(&self, k: Kind) -> String {
        (1..)
            .map(|i| format!("{}{i}", k.letter()))
            .find(|n| self.parts.iter().all(|p| p.name != *n))
            .unwrap_or_default()
    }

    /// The nodes, from what touches what on the drawing.
    pub fn join(&mut self) {
        let on = |p: [i32; 2], w: &[i32; 4]| {
            let [a, b, c, d] = *w;
            let flat =
                i64::from(c - a) * i64::from(p[1] - b) == i64::from(d - b) * i64::from(p[0] - a);
            flat && (a.min(c)..=a.max(c)).contains(&p[0]) && (b.min(d)..=b.max(d)).contains(&p[1])
        };
        // Wires first, then every place of a pin or a name.
        let mut up: Vec<usize> = (0..self.wires.len()).collect();
        fn top(up: &mut [usize], mut i: usize) -> usize {
            while up[i] != i {
                up[i] = up[up[i]];
                i = up[i];
            }
            i
        }
        for i in 0..self.wires.len() {
            for j in 0..self.wires.len() {
                let [a, b, c, d] = self.wires[i];
                if i != j && (on([a, b], &self.wires[j]) || on([c, d], &self.wires[j])) {
                    let (p, q) = (top(&mut up, i), top(&mut up, j));
                    up[p] = q;
                }
            }
        }
        let mut seen: HashMap<[i32; 2], usize> = HashMap::new();
        let mut place = |up: &mut Vec<usize>, p: [i32; 2]| {
            let k = *seen.entry(p).or_insert_with(|| {
                up.push(up.len());
                up.len() - 1
            });
            for (j, w) in self.wires.iter().enumerate() {
                if on(p, w) {
                    let (a, b) = (top(up, k), top(up, j));
                    up[a] = b;
                }
            }
            k
        };
        let names: Vec<(usize, String)> = (self.labels.iter())
            .map(|(p, n)| (place(&mut up, *p), n.clone()))
            .collect();
        let pins: Vec<Vec<usize>> = (self.parts.iter())
            .map(|p| p.places().iter().map(|q| place(&mut up, *q)).collect())
            .collect();
        // Names join what they name; ground is a name too.
        let mut by: HashMap<String, usize> = HashMap::new();
        let grounds = (self.parts.iter().zip(&pins))
            .filter(|(p, _)| p.kind == Kind::Ground)
            .filter_map(|(_, q)| Some((*q.first()?, "0".to_string())));
        for (k, n) in names.into_iter().chain(grounds) {
            let n = if n.eq_ignore_ascii_case("gnd") {
                "0".into()
            } else {
                n
            };
            let k = top(&mut up, k);
            match by.get(&n) {
                Some(j) => {
                    let j = top(&mut up, *j);
                    up[k] = j;
                }
                None => {
                    by.insert(n, k);
                }
            }
        }
        let mut called: HashMap<usize, String> = HashMap::new();
        let mut named: Vec<_> = by.iter().collect();
        // (Ground wins over a name on it.)
        named.sort_by_key(|(n, _)| (*n != "0", n.to_string()));
        for (n, k) in named {
            called.entry(top(&mut up, *k)).or_insert_with(|| n.clone());
        }
        let mut next = 0;
        for (p, q) in self.parts.iter_mut().zip(&pins) {
            p.nodes = (q.iter())
                .map(|k| {
                    let k = top(&mut up, *k);
                    (called.entry(k))
                        .or_insert_with(|| loop {
                            next += 1;
                            let n = format!("n{next}");
                            if !by.contains_key(&n) {
                                break n;
                            }
                        })
                        .clone()
                })
                .collect();
        }
    }

    /// Drawn, if it is only a text: every part on its own, its nodes by name.
    pub fn lay(&mut self) {
        if self.parts.iter().all(|p| p.at.is_some()) {
            return;
        }
        self.wires.clear();
        self.labels.clear();
        self.parts.retain(|p| p.kind != Kind::Ground);
        for (i, p) in self.parts.iter_mut().enumerate() {
            p.at = Some([4 + 12 * (i % 4) as i32, 4 + 8 * (i / 4) as i32]);
            p.turn = 0;
            let n = p.nodes.clone();
            self.labels.extend(p.places().into_iter().zip(n));
        }
        self.join();
    }

    pub fn var(&self, n: &str) -> Option<f64> {
        (self.vars.iter().find(|v| v.0 == n)).and_then(|v| match v.1.n {
            Num::Is(v) => Some(v),
            Num::Of(..) => None,
        })
    }

    pub fn is(&self, v: &Val) -> Result<f64, String> {
        match &v.n {
            Num::Is(v) => Ok(*v),
            Num::Of(k, n) => (self.var(n))
                .map(|v| k * v)
                .ok_or(format!("There is no variable {n}.")),
        }
    }

    /// Everything that has a range: its name, value and range.
    pub fn knobs(&self) -> Vec<(String, f64, [f64; 2])> {
        let mut o = Vec::new();
        for (n, v) in &self.vars {
            if let (Num::Is(x), Some(r)) = (&v.n, v.range) {
                o.push((n.clone(), *x, r));
            }
        }
        for p in &self.parts {
            for (k, v) in p.kind.keys().iter().zip(&p.vals) {
                if let (Num::Is(x), Some(r)) = (&v.n, v.range) {
                    o.push((format!("{}.{}", p.name, k.key), *x, r));
                }
            }
        }
        o
    }

    /// Sets them all, in the order of `knobs`.
    pub fn set(&mut self, x: &[f64]) {
        let vals = (self.vars.iter_mut().map(|v| &mut v.1))
            .chain(self.parts.iter_mut().flat_map(|p| p.vals.iter_mut()))
            .filter(|v| v.range.is_some() && matches!(v.n, Num::Is(_)));
        for (v, x) in vals.zip(x) {
            v.n = Num::Is(*x);
        }
    }

    pub fn fs(&self) -> Vec<f64> {
        spread_out(self.lo, self.hi, self.points)
    }

    /// The ports in S's order: by the number in their names.
    pub fn ports(&self) -> Vec<&Part> {
        let mut p: Vec<&Part> = (self.parts.iter())
            .filter(|p| matches!(p.kind, Kind::Port | Kind::PortPair))
            .collect();
        let no = |p: &Part| {
            let d: String = p.name.chars().filter(|c| c.is_ascii_digit()).collect();
            d.parse::<usize>().unwrap_or(usize::MAX)
        };
        p.sort_by_key(|p| (no(p), p.name.clone()));
        p
    }

    /// To be solved; `None`: as drawn, not as made.
    pub fn ready(&self) -> Result<Ready, String> {
        Ready::new(self, None)
    }

    pub fn swept(&self) -> Result<Vec<Point>, String> {
        let slow = self
            .plots
            .iter()
            .chain(self.goals.iter().map(|g| &g.what))
            .any(|m| m.slow());
        let r = self.ready()?;
        self.known(&r)?;
        many(&self.fs(), |f| r.at(f, slow)).into_iter().collect()
    }

    /// Whether plots and goals ask for ports that are.
    fn known(&self, r: &Ready) -> Result<(), String> {
        let n = r.ports.len();
        for m in self.plots.iter().chain(self.goals.iter().map(|g| &g.what)) {
            if m.ports() > n {
                return Err(format!(
                    "{}: there {} only.",
                    m.text,
                    match n {
                        1 => "is 1 port".into(),
                        n => format!("are {n} ports"),
                    }
                ));
            }
        }
        Ok(())
    }

    pub fn touchstone(&self, p: &[Point]) -> String {
        let mut o = String::from("! RF circuit solved by Trace\n");
        for (i, q) in self.ports().iter().enumerate() {
            let z = self.is(&q.vals[0]).unwrap_or(50.0);
            let _ = writeln!(o, "! Port {} = {}, {} ohm", i + 1, q.name, said(z));
        }
        // Such a file knows one impedance only.
        let z = p.first().map_or(50.0, |p| p.z[0]);
        if p.first().is_some_and(|p| p.z.iter().any(|v| *v != z)) {
            if let Ok(mut r) = self.ready() {
                r.ports.iter_mut().for_each(|p| p.1 = z);
                let q: Result<Vec<Point>, String> = p.iter().map(|p| r.at(p.f, false)).collect();
                if let Ok(q) = q {
                    let _ = writeln!(o, "! In this file S is for {} ohm at every port", said(z));
                    return snp(&q, &o);
                }
            }
        }
        snp(p, &o)
    }
}

fn snp(p: &[Point], head: &str) -> String {
    let n = p.first().map_or(0, |p| p.n);
    let z = p.first().map_or(50.0, |p| p.z[0]);
    let mut o = format!("{head}# GHz S RI R {}\n", said(z));
    for p in p {
        let _ = write!(o, "{:.9}", p.f);
        let mut k = 0;
        for i in 0..n {
            for j in 0..n {
                // (A two-port's go S11 S21 S12 S22.)
                let v = if n == 2 {
                    p.s(j + 1, i + 1)
                } else {
                    p.s(i + 1, j + 1)
                };
                if n > 2 && k > 0 && (k % 4 == 0 || j == 0) {
                    o.push('\n');
                    k = 0;
                }
                let _ = write!(o, " {:.9} {:.9}", v.re, v.im);
                k += 1;
            }
        }
        o.push('\n');
    }
    o
}

/// For ADS: its netlist's rows, and the files it reads (a name, its text).
pub struct AdsRows {
    pub rows: Vec<String>,
    pub files: Vec<(String, String)>,
    /// Whether any strip is on the laminate (`MSub1`).
    pub laid: bool,
}

impl Circuit {
    pub fn ads_rows(&self) -> Result<AdsRows, String> {
        self.ready()?;
        let mut o = AdsRows {
            rows: Vec::new(),
            files: Vec::new(),
            laid: false,
        };
        for (i, p) in self.ports().iter().enumerate() {
            let two = p.nodes.get(1).map_or("0", |n| n.as_str());
            o.rows.push(format!(
                "Port:Term{0} {1} {two} Num={0} Z={2} Ohm Noise=yes",
                i + 1,
                p.nodes[0],
                self.is(&p.vals[0])?
            ));
        }
        let mid = (self.lo + self.hi) / 2.0;
        let sheet = if self.parts.iter().any(|p| p.kind.laid()) {
            Laminate::of(self.sub)
        } else {
            None
        };
        for p in &self.parts {
            let v: Vec<f64> = p
                .vals
                .iter()
                .map(|v| self.is(v))
                .collect::<Result<_, _>>()?;
            let (n, at) = (&p.name, &p.nodes);
            // A quality that holds at every frequency: an equation, as ADS
            // lets no resistor change with frequency.
            let lossy = |rows: &mut Vec<String>, r: String, z: String| {
                rows.push(format!(
                    "{r} {} {n}q {}",
                    at[0],
                    z.split('|').next().unwrap_or("")
                ));
                rows.push(format!(
                    "Z_Port:{n}loss {n}q {} Z[1,1]={}",
                    at[1],
                    z.split('|').nth(1).unwrap_or("")
                ));
            };
            match p.kind {
                Kind::Port | Kind::PortPair | Kind::Ground => {}
                Kind::R => (o.rows).push(format!("R:{n} {} {} R={} Ohm", at[0], at[1], v[0])),
                Kind::L if v[1] > 0.0 => {
                    let r = 2.0 * PI * v[0] * 1e-9 / v[1];
                    lossy(
                        &mut o.rows,
                        format!("L:{n}"),
                        format!("L={} nH|{r:.9e}*freq", v[0]),
                    );
                }
                Kind::C if v[1] > 0.0 => {
                    let r = 1.0 / (2.0 * PI * v[0] * 1e-12 * v[1]);
                    let z = format!("C={} pF|if freq==0 then 1e12 else {r:.9e}/freq endif", v[0]);
                    lossy(&mut o.rows, format!("C:{n}"), z);
                }
                Kind::L => (o.rows).push(format!("L:{n} {} {} L={} nH", at[0], at[1], v[0])),
                Kind::C => (o.rows).push(format!("C:{n} {} {} C={} pF", at[0], at[1], v[0])),
                Kind::Via => {
                    (o.rows).push(format!(
                        "L:{n} {} 0 L={} nH",
                        at[0],
                        self.sub.via(v[0]) * 1e9
                    ));
                }
                Kind::Line if v[3] == 0.0 => o.rows.push(format!(
                    "TLIN:{n} {} {} Z={} Ohm E={} F={} GHz",
                    at[0], at[1], v[0], v[1], v[2]
                )),
                Kind::Strip | Kind::Stub => {
                    let [z, e, ..] = sheet.as_ref().ok_or("no laminate")?.one(v[0]);
                    let open = p.kind == Kind::Stub;
                    let l = v[1]
                        + if open {
                            self.sub.open_end(v[0], e)
                        } else {
                            0.0
                        };
                    let end = if open {
                        format!("{n}end")
                    } else {
                        at[1].clone()
                    };
                    if self.sub.strip {
                        let deg = 360.0 * mid * 1e9 * e.sqrt() / C0 * l * 1e-3;
                        o.rows.push(format!(
                            "TLIN:{n} {} {end} Z={z} Ohm E={deg} F={mid} GHz",
                            at[0]
                        ));
                    } else {
                        o.laid = true;
                        o.rows.push(format!(
                            "MLIN2:{n} {} {end} Subst=\"MSub1\" W={} mm L={l} mm Wall1=1.0E+30 mm Wall2=1.0E+30 mm Mod=1",
                            at[0], v[0]
                        ));
                    }
                    if open {
                        o.rows.push(format!("R:{n}open {end} 0 R=1e12 Ohm"));
                    }
                }
                Kind::File => {
                    let t = p.net.as_ref().ok_or("no file")?;
                    let (k, name) = (t.ports, format!("{n}.s{}p", t.ports));
                    o.rows.push(format!(
                        "S{k}P:{n} {} 0 File=\"#DATA_DIR#/{name}\" Type=\"touchstone\" InterpMode=\"linear\" InterpDom=\"\" ExtrapMode=\"constant\" Temp=27.0 CheckPassivity=0",
                        at.join(" ")
                    ));
                    let q: Vec<Point> = (t.f.iter().zip(&t.s))
                        .map(|(f, s)| Point {
                            f: *f,
                            n: k,
                            s: s.iter().map(|v| wave(v.re, v.im)).collect(),
                            z: vec![t.z_ref; k],
                            delay: Vec::new(),
                        })
                        .collect();
                    o.files.push((name, snp(&q, "")));
                }
                _ => {
                    return Err(format!(
                        "{n}: Trace does not write {} for ADS yet{}.",
                        p.kind.label().to_lowercase(),
                        if p.kind == Kind::Line {
                            "s with loss"
                        } else {
                            ""
                        }
                    ))
                }
            }
        }
        Ok(o)
    }
}

/// S at one frequency.
#[derive(Clone, Debug)]
pub struct Point {
    pub f: f64,
    pub n: usize,
    /// Row by row: S11, S12, ...
    pub s: Vec<c64>,
    pub z: Vec<f64>,
    /// Group delay by S, ps, if it was asked for.
    pub delay: Vec<f64>,
}

fn db(v: c64) -> f64 {
    10.0 * v.norm_sqr().max(1e-30).log10()
}

impl Point {
    /// Ports counted from 1.
    pub fn s(&self, i: usize, j: usize) -> c64 {
        if i.max(j) > self.n || i.min(j) == 0 {
            return wave(f64::NAN, 0.0);
        }
        self.s[(i - 1) * self.n + j - 1]
    }

    pub fn get(&self, f: Fun, i: usize, j: usize) -> f64 {
        let s = self.s(i, j);
        let seen = || {
            let (o, g) = (wave(1.0, 0.0), self.s(i, i));
            (o + g) / (o - g) * self.z.get(i - 1).copied().unwrap_or(50.0)
        };
        let k = || {
            let [a, b, c, d] = [self.s(1, 1), self.s(1, 2), self.s(2, 1), self.s(2, 2)];
            let (t, m) = (a * d - b * c, (b * c).norm());
            let k = (1.0 - a.norm_sqr() - d.norm_sqr() + t.norm_sqr()) / (2.0 * m).max(1e-30);
            let mu = (1.0 - a.norm_sqr()) / ((d - t * a.conj()).norm() + m).max(1e-30);
            (k, mu, c.norm() / b.norm().max(1e-30))
        };
        match f {
            Fun::Db => db(s),
            Fun::Mag => s.norm(),
            Fun::Ang => s.im.atan2(s.re).to_degrees(),
            Fun::Delay => {
                let k = (i.max(1) - 1) * self.n + j.max(1) - 1;
                self.delay.get(k).copied().unwrap_or(f64::NAN)
            }
            Fun::Vswr => (1.0 + s.norm()) / (1.0 - s.norm()).max(1e-9),
            Fun::Re => seen().re,
            Fun::Im => seen().im,
            Fun::K => k().0,
            Fun::Mu => k().1,
            Fun::Gmax => {
                let (k, _, r) = k();
                let q = if k > 1.0 {
                    k - (k * k - 1.0).sqrt()
                } else {
                    1.0
                };
                10.0 * (r * q).max(1e-30).log10()
            }
        }
    }
}

/// The laminate's strips by width, and pairs of them by width and gap: the
/// field solver's answers, smoothly joined. Widths in heights of it.
struct Laminate {
    /// ln Z, effective permittivity, neper a metre at 1 GHz, loss tangent.
    one: Vec<[f64; 4]>,
    /// ln Ze, ln Zo, their permittivities, and neper a metre at 1 GHz; each
    /// takes a second and is found when it is wanted.
    two: Vec<std::sync::OnceLock<Option<[f64; 6]>>>,
    sub: Sub,
}

const WIDE: [f64; 2] = [0.06, 14.0];
const GAPS: [f64; 2] = [0.05, 5.0];
const ONES: usize = 25;
const TWOS: [usize; 2] = [11, 10];

/// Between even steps, by the cubic through the four round it.
fn four(t: f64, n: usize) -> (usize, [f64; 4]) {
    let i = (t.floor() as isize - 1).clamp(0, n as isize - 4) as usize;
    let x = t - i as f64;
    let mut w = [1.0; 4];
    for (a, w) in w.iter_mut().enumerate() {
        for b in (0..4).filter(|b| *b != a) {
            *w *= (x - b as f64) / (a as f64 - b as f64);
        }
    }
    (i, w)
}

fn step(v: f64, over: [f64; 2], n: usize) -> f64 {
    let v = v.clamp(over[0], over[1]);
    (v / over[0]).ln() / (over[1] / over[0]).ln() * (n - 1) as f64
}

impl Laminate {
    fn of(sub: Sub) -> Option<Arc<Laminate>> {
        type Known = Vec<(Sub, Arc<Laminate>)>;
        static KNOWN: Mutex<Known> = Mutex::new(Vec::new());
        let mut k = KNOWN.lock().ok()?;
        if let Some(l) = k.iter().find(|l| l.0 == sub) {
            return Some(l.1.clone());
        }
        let ws: Vec<f64> = (0..ONES)
            .map(|i| sub.h * WIDE[0] * (WIDE[1] / WIDE[0]).powf(i as f64 / (ONES - 1) as f64))
            .collect();
        let one = many(&ws, |w| {
            let l = sub.line(w)?;
            Some([l.z0.ln(), l.eeff, l.r_ghz / (2.0 * l.z0), l.tan_eff])
        });
        let l = Arc::new(Laminate {
            one: one.into_iter().collect::<Option<_>>()?,
            two: (0..TWOS[0] * TWOS[1]).map(|_| Default::default()).collect(),
            sub,
        });
        if k.len() > 16 {
            k.remove(0);
        }
        k.push((sub, l.clone()));
        Some(l)
    }

    fn one(&self, w: f64) -> [f64; 4] {
        let (i, q) = four(step(w / self.sub.h, WIDE, ONES), ONES);
        let mut o = [0.0; 4];
        for (k, q) in q.iter().enumerate() {
            o.iter_mut()
                .zip(&self.one[i + k])
                .for_each(|(o, v)| *o += q * v);
        }
        o[0] = o[0].exp();
        o
    }

    fn two(&self, w: f64, s: f64) -> Option<[f64; 6]> {
        const MIL: f64 = 39.370_078_74;
        let [n, m] = TWOS;
        let at = |over: [f64; 2], i: usize, n: usize| {
            self.sub.h * over[0] * (over[1] / over[0]).powf(i as f64 / (n - 1) as f64)
        };
        let find = |k: usize| {
            *self.two[k].get_or_init(|| {
                let (w, s) = (at(WIDE, k / m, n), at(GAPS, k % m, m));
                let p = crate::field::pair(&self.sub.geometry(), w * MIL, s * MIL)?;
                Some([
                    p.z_even.ln(),
                    p.z_odd.ln(),
                    p.e_even,
                    p.e_odd,
                    p.single.r_ghz / (2.0 * p.z_even),
                    p.r_odd_ghz / (2.0 * p.z_odd),
                ])
            })
        };
        let (i, a) = four(step(w / self.sub.h, WIDE, n), n);
        let (j, b) = four(step(s / self.sub.h, GAPS, m), m);
        let new: Vec<f64> = (0..16)
            .map(|q| (i + q / 4) * m + j + q % 4)
            .filter(|k| self.two[*k].get().is_none())
            .map(|k| k as f64)
            .collect();
        many(&new, |k| find(k as usize));
        let mut o = [0.0; 6];
        for (k, a) in a.iter().enumerate() {
            for (l, b) in b.iter().enumerate() {
                let v = find((i + k) * m + j + l)?;
                o.iter_mut().zip(&v).for_each(|(o, v)| *o += a * b * v);
            }
        }
        (o[0], o[1]) = (o[0].exp(), o[1].exp());
        Some(o)
    }
}

/// Over all, on every core.
fn many<T: Send>(x: &[f64], f: impl Fn(f64) -> T + Sync) -> Vec<T> {
    let n = std::thread::available_parallelism().map_or(4, |n| n.get());
    let each = x.len().div_ceil(n).max(1);
    if x.len() < 8 {
        return x.iter().map(|x| f(*x)).collect();
    }
    std::thread::scope(|s| {
        let jobs: Vec<_> = (x.chunks(each))
            .map(|c| {
                let f = &f;
                s.spawn(move || c.iter().map(|x| f(*x)).collect::<Vec<T>>())
            })
            .collect();
        jobs.into_iter()
            .flat_map(|j| match j.join() {
                Ok(v) => v,
                Err(e) => std::panic::resume_unwind(e),
            })
            .collect()
    })
}

/// How a wave goes along: neper and radian, by GHz.
#[derive(Clone, Copy)]
struct Way {
    z: f64,
    /// Radian a GHz.
    turn: f64,
    /// Neper at 1 GHz: with the root of frequency, and with it.
    skin: f64,
    diel: f64,
    rough: f64,
}

impl Way {
    fn strip(z: f64, eeff: f64, skin: f64, tan: f64, rough: f64, mm: f64) -> Way {
        let turn = 2.0 * PI * 1e9 * eeff.sqrt() / C0 * mm * 1e-3;
        Way {
            z,
            turn,
            skin: skin * mm * 1e-3,
            diel: turn * tan / 2.0,
            rough,
        }
    }

    fn ideal(z: f64, deg: f64, f: f64, loss: f64) -> Way {
        Way {
            z,
            turn: deg.to_radians() / f,
            skin: loss / 8.685_889_638 / f.sqrt(),
            diel: 0.0,
            rough: 0.0,
        }
    }

    /// What is left of a wave at the other end.
    fn left(&self, f: f64) -> c64 {
        let mut a = self.skin * f.sqrt();
        if self.rough > 0.0 {
            a *= crate::sim::loss::rough(f * 1e9, self.rough);
        }
        let m = (-a - self.diel * f).exp();
        let (s, c) = (self.turn * f).sin_cos();
        wave(m * c, -m * s)
    }
}

enum El {
    /// Between two nodes, conducting so much.
    R(f64),
    /// nH, pF; quality.
    L(f64, f64),
    C(f64, f64),
    Line(Way),
    Open(Way),
    /// Even and odd.
    Pair(Way, Way),
    Coil(f64),
    Fixed([c64; 4], f64),
    File(Arc<Network>, String),
}

/// A circuit with its numbers in.
pub struct Ready {
    /// Nodes but ground (None).
    nodes: usize,
    els: Vec<(El, Vec<Option<usize>>)>,
    ports: Vec<([Option<usize>; 2], f64)>,
    /// Rows for the currents of what is no admittance.
    more: usize,
}

/// Random numbers, -1 to 1.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

/// How each value is off: by the place in a list all of one circuit have.
type Off<'a> = &'a mut dyn FnMut(&str) -> f64;

impl Ready {
    fn new(c: &Circuit, mut off: Option<Off>) -> Result<Ready, String> {
        let mut ids: HashMap<&str, usize> = HashMap::new();
        let mut roll = |what: &str| off.as_mut().map_or(0.0, |o| o(what));
        let laid = c.parts.iter().any(|p| p.kind.laid());
        let (der, dh) = if laid {
            (
                c.spread.er / 100.0 * roll("er"),
                1.0 + c.spread.h / 100.0 * roll("h"),
            )
        } else {
            (0.0, 1.0)
        };
        let sheet = if laid {
            Some(Laminate::of(c.sub).ok_or("The laminate's lines could not be solved.")?)
        } else {
            None
        };
        // A laminate of other height is one with other widths; another
        // permittivity counts as far as the field is in it.
        let er = |e: f64| {
            if c.sub.er > 1.0 {
                e + (e - 1.0) / (c.sub.er - 1.0) * c.sub.er * der
            } else {
                e
            }
        };
        let mut o = Ready {
            nodes: 0,
            els: Vec::new(),
            ports: Vec::new(),
            more: 0,
        };
        for p in &c.parts {
            if p.kind == Kind::Ground {
                continue;
            }
            if p.nodes.len() != p.pins().len() {
                return Err(format!("{} is not joined to anything.", p.name));
            }
            let at: Vec<Option<usize>> = (p.nodes.iter())
                .map(|n| {
                    let k = ids.len();
                    (n != "0").then(|| *ids.entry(n.as_str()).or_insert(k))
                })
                .collect();
            let mut v = Vec::new();
            for (k, q) in p.kind.keys().iter().zip(&p.vals) {
                let x = c.is(q).map_err(|e| format!("{}: {e}", p.name))?;
                if !(k.least..=k.most).contains(&x) {
                    return Err(format!(
                        "{}: {} {} {} is not between {} and {}.",
                        p.name,
                        k.label,
                        said(x),
                        k.unit,
                        said(k.least),
                        said(k.most)
                    ));
                }
                let id = format!("{}.{}", p.name, k.key);
                let s = &c.spread;
                let usual = match (p.kind, k.key) {
                    (Kind::R, _) => s.r,
                    (Kind::L, "l") => s.l,
                    (Kind::C, "c") => s.c,
                    _ => 0.0,
                };
                let mut x = x * (1.0 + q.off.unwrap_or(usual) / 100.0 * roll(&id));
                if q.off.is_none() && p.kind.laid() && matches!(k.key, "w" | "s") {
                    // Etched wider is a gap narrower.
                    let d = s.w * roll(&format!("{}.w", p.name));
                    x = (x + if k.key == "w" { d } else { -d }).max(k.least);
                }
                v.push(x);
            }
            if p.kind.laid() && p.kind != Kind::Via {
                let (u, s) = (v[0] / c.sub.h, v[1] / c.sub.h);
                if !(WIDE[0]..=WIDE[1]).contains(&u) {
                    return Err(format!(
                        "{}: a strip on this laminate is {} to {} mm wide.",
                        p.name,
                        said((WIDE[0] * c.sub.h * 1e3).round() / 1e3),
                        said((WIDE[1] * c.sub.h * 1e2).round() / 1e2)
                    ));
                }
                if p.kind == Kind::StripPair && !(GAPS[0]..=GAPS[1]).contains(&s) {
                    return Err(format!(
                        "{}: a gap on this laminate is {} to {} mm.",
                        p.name,
                        said((GAPS[0] * c.sub.h * 1e3).round() / 1e3),
                        said((GAPS[1] * c.sub.h * 1e2).round() / 1e2)
                    ));
                }
            }
            let strip = |w: f64, l: f64| {
                sheet.as_ref().map(|s| {
                    let [z, e, a, t] = s.one(w / dh);
                    let n = er(e);
                    let z = z * (e / n).sqrt();
                    (Way::strip(z, n, a / dh, t, c.sub.rough, l), n)
                })
            };
            let e = match p.kind {
                Kind::Port => {
                    o.ports.push(([at[0], None], v[0]));
                    continue;
                }
                Kind::PortPair => {
                    o.ports.push(([at[0], at[1]], v[0]));
                    continue;
                }
                Kind::Ground => continue,
                Kind::R => El::R(1.0 / v[0]),
                Kind::L => El::L(v[0], v[1]),
                Kind::C => El::C(v[0], v[1]),
                Kind::Line => El::Line(Way::ideal(v[0], v[1], v[2], v[3])),
                Kind::Strip => El::Line(strip(v[0], v[1]).ok_or("no laminate")?.0),
                Kind::Stub => {
                    let e = strip(v[0], 1.0).ok_or("no laminate")?.1;
                    let more = c.sub.open_end(v[0], e);
                    El::Open(strip(v[0], v[1] + more).ok_or("no laminate")?.0)
                }
                Kind::Via => El::L(c.sub.via(v[0]) * 1e9 * dh, 0.0),
                Kind::Pair => El::Pair(
                    Way::ideal(v[0], v[2], v[3], v[4]),
                    Way::ideal(v[1], v[2], v[3], v[4]),
                ),
                Kind::StripPair => {
                    let s = sheet.as_ref().ok_or("no laminate")?;
                    let t = (s.two(v[0] / dh, v[1] / dh))
                        .ok_or("The coupled strips could not be solved.")?;
                    let tan = s.one(v[0] / dh)[3];
                    let way = |z: f64, e: f64, a: f64| {
                        let n = er(e);
                        Way::strip(z * (e / n).sqrt(), n, a / dh, tan, c.sub.rough, v[2])
                    };
                    El::Pair(way(t[0], t[2], t[4]), way(t[1], t[3], t[5]))
                }
                Kind::Coil => El::Coil(v[0]),
                Kind::Amp => {
                    let g = |d: f64| {
                        wave(
                            if d <= -200.0 {
                                0.0
                            } else {
                                10f64.powf(d / 20.0)
                            },
                            0.0,
                        )
                    };
                    El::Fixed([g(v[2]), g(v[1]), g(v[0]), g(v[2])], v[3])
                }
                Kind::File => {
                    let n = p.net.clone().ok_or(format!("{} has no file.", p.name))?;
                    El::File(n, p.name.clone())
                }
            };
            o.more += match e {
                El::R(_) | El::L(..) | El::C(..) => 0,
                _ => at.len().min(if matches!(e, El::Coil(_)) {
                    2
                } else {
                    usize::MAX
                }),
            };
            o.els.push((e, at));
        }
        o.nodes = ids.len();
        if o.ports.is_empty() {
            return Err("It has no port.".into());
        }
        // In the order of their numbers.
        let names: Vec<&str> = c.ports().iter().map(|p| p.name.as_str()).collect();
        let given = (c.parts.iter()).filter(|p| matches!(p.kind, Kind::Port | Kind::PortPair));
        let mut p: Vec<_> = given.zip(o.ports).collect();
        p.sort_by_key(|(p, _)| names.iter().position(|n| *n == p.name));
        o.ports = p.into_iter().map(|p| p.1).collect();
        Ok(o)
    }

    fn s(&self, f: f64) -> Result<Vec<c64>, String> {
        let (nil, one) = (wave(0.0, 0.0), wave(1.0, 0.0));
        let (n, m) = (self.nodes + self.more, self.ports.len());
        let mut a = vec![nil; n * n];
        let w = 2.0 * PI * f;
        let mut put = |i: Option<usize>, j: Option<usize>, v: c64| {
            if let (Some(i), Some(j)) = (i, j) {
                a[i * n + j] += v;
            }
        };
        // Nothing floats quite free.
        for i in 0..self.nodes {
            put(Some(i), Some(i), wave(1e-12, 0.0));
        }
        let two = |put: &mut dyn FnMut(Option<usize>, Option<usize>, c64),
                   p: &[Option<usize>],
                   y: c64| {
            put(p[0], p[0], y);
            put(p[1], p[1], y);
            put(p[0], p[1], -y);
            put(p[1], p[0], -y);
        };
        for (p, z) in &self.ports {
            two(&mut put, p, wave(1.0 / z, 0.0));
        }
        let mut row = self.nodes;
        for (e, at) in &self.els {
            match e {
                El::R(g) => two(&mut put, at, wave(*g, 0.0)),
                El::L(l, q) => {
                    let x = w * l;
                    let r = if *q > 0.0 { x / q } else { 0.0 };
                    let y = one / wave(r, x);
                    if at.len() > 1 {
                        two(&mut put, at, y);
                    } else {
                        put(at[0], at[0], y);
                    }
                }
                El::C(c, q) => {
                    let b = w * c * 1e-3;
                    two(&mut put, at, wave(if *q > 0.0 { b / q } else { 0.0 }, b));
                }
                El::Coil(t) => {
                    // i into the first winding, j into the second.
                    let (i, j) = (Some(row), Some(row + 1));
                    put(at[0], i, one);
                    put(at[1], i, -one);
                    put(at[2], j, one);
                    put(at[3], j, -one);
                    put(i, at[0], one);
                    put(i, at[1], -one);
                    put(i, at[2], wave(-t, 0.0));
                    put(i, at[3], wave(*t, 0.0));
                    put(j, i, wave(*t, 0.0));
                    put(j, j, one);
                    row += 2;
                }
                _ => {
                    // What goes in at each pin is one more unknown; for every
                    // one an equation: what comes back is S times what goes.
                    let k = at.len();
                    let (mut s, mut z) = (vec![nil; k * k], 50.0);
                    match e {
                        El::Line(g) => {
                            let l = g.left(f);
                            (s, z) = (vec![nil, l, l, nil], g.z);
                        }
                        El::Open(g) => {
                            let l = g.left(f);
                            (s, z) = (vec![l * l], g.z);
                        }
                        El::Fixed(q, r) => (s, z) = (q.to_vec(), *r),
                        El::File(q, name) => {
                            let v = q.at(f).ok_or_else(|| {
                                let (a, b) = (q.f.first(), q.f.last());
                                format!(
                                    "{name}'s file goes from {} to {} GHz only.",
                                    said(*a.unwrap_or(&0.0)),
                                    said(*b.unwrap_or(&0.0))
                                )
                            })?;
                            s = v.iter().map(|v: &Cx| wave(v.re, v.im)).collect();
                            z = q.z_ref;
                        }
                        _ => {}
                    }
                    for (i, a) in at.iter().enumerate() {
                        put(*a, Some(row + i), one);
                    }
                    if let El::Pair(even, odd) = e {
                        // Each mode a line of its own: the sum of both
                        // strips, and the difference.
                        for (q, (g, sign)) in [(even, 1.0), (odd, -1.0)].into_iter().enumerate() {
                            let l = g.left(f);
                            for (r, (a, b)) in [(0, 1), (1, 0)].into_iter().enumerate() {
                                let eq = Some(row + 2 * q + r);
                                for (d, sg) in [(0, 1.0), (2, sign)] {
                                    put(eq, at[a + d], wave(sg, 0.0));
                                    put(eq, Some(row + a + d), wave(-g.z * sg, 0.0));
                                    put(eq, at[b + d], l * -sg);
                                    put(eq, Some(row + b + d), l * (-g.z * sg));
                                }
                            }
                        }
                    } else {
                        for i in 0..k {
                            for j in 0..k {
                                let d = if i == j { one } else { nil };
                                put(Some(row + i), at[j], d - s[i * k + j]);
                                put(Some(row + i), Some(row + j), (d + s[i * k + j]) * -z);
                            }
                        }
                    }
                    row += k;
                }
            }
        }
        let mut b = vec![nil; n * m];
        for (j, (p, z)) in self.ports.iter().enumerate() {
            for (p, g) in p.iter().zip([2.0, -2.0]) {
                if let Some(p) = p {
                    b[p * m + j] += wave(g / z, 0.0);
                }
            }
        }
        solve(n, m, &mut a, &mut b);
        let mut o = vec![nil; m * m];
        for (i, (p, zi)) in self.ports.iter().enumerate() {
            for (j, (_, zj)) in self.ports.iter().enumerate() {
                let v = |p: Option<usize>| p.map_or(nil, |p| b[p * m + j]);
                let d = if i == j { one } else { nil };
                o[i * m + j] = (v(p[0]) - v(p[1])) * (zj / zi).sqrt() - d;
            }
        }
        Ok(o)
    }

    pub fn at(&self, f: f64, delay: bool) -> Result<Point, String> {
        let s = self.s(f)?;
        let delay = if delay {
            // (Inside a file's band, on one side at its ends.)
            let (a, b) = (f * (1.0 - 5e-4), f * (1.0 + 5e-4));
            let (a, p) = self.s(a).map_or_else(|_| (f, s.clone()), |v| (a, v));
            let (b, q) = self.s(b).map_or_else(|_| (f, s.clone()), |v| (b, v));
            (p.iter().zip(&q))
                .map(|(p, q)| {
                    let r = q * p.conj();
                    -r.im.atan2(r.re) / (2.0 * PI * (b - a)) * 1e3
                })
                .collect()
        } else {
            Vec::new()
        };
        Ok(Point {
            f,
            n: self.ports.len(),
            s,
            z: self.ports.iter().map(|p| p.1).collect(),
            delay,
        })
    }
}

/// Gauss with row pivots, `m` right sides at once.
fn solve(n: usize, m: usize, a: &mut [c64], b: &mut [c64]) {
    for k in 0..n {
        let p = (k..n)
            .max_by(|&i, &j| a[i * n + k].norm_sqr().total_cmp(&a[j * n + k].norm_sqr()))
            .unwrap_or(k);
        if p != k {
            (k..n).for_each(|j| a.swap(k * n + j, p * n + j));
            (0..m).for_each(|j| b.swap(k * m + j, p * m + j));
        }
        let d = wave(1.0, 0.0) / a[k * n + k];
        let (up, down) = a.split_at_mut((k + 1) * n);
        let top = &up[k * n + k + 1..];
        let (bu, bd) = b.split_at_mut((k + 1) * m);
        let bt = &bu[k * m..];
        for (r, br) in down.chunks_mut(n).zip(bd.chunks_mut(m)) {
            let q = r[k] * d;
            if q.norm_sqr() == 0.0 {
                continue;
            }
            r[k + 1..]
                .iter_mut()
                .zip(top)
                .for_each(|(r, t)| *r -= q * t);
            br.iter_mut().zip(bt).for_each(|(r, t)| *r -= q * t);
        }
    }
    for k in (0..n).rev() {
        for j in 0..m {
            let mut s = b[k * m + j];
            for i in k + 1..n {
                s -= a[k * n + i] * b[i * m + j];
            }
            b[k * m + j] = s / a[k * n + k];
        }
    }
}

/// How the goals stand: by goal, the most it is short of (under 0: to
/// spare), in its unit, and where.
pub type Stand = Vec<(f64, f64)>;

impl Circuit {
    fn look(&self, r: &Ready, n: usize) -> Result<Vec<Vec<f64>>, String> {
        // (Goals over one band share their points.)
        let mut known: HashMap<u64, Point> = HashMap::new();
        (self.goals.iter())
            .map(|g| {
                (g.fs(n).iter())
                    .map(|f| {
                        let slow = g.what.slow();
                        let k = f.to_bits();
                        if !known.get(&k).is_some_and(|p| !slow || !p.delay.is_empty()) {
                            known.insert(k, r.at(*f, slow)?);
                        }
                        Ok(g.short(g.what.of(&known[&k])))
                    })
                    .collect()
            })
            .collect()
    }

    pub fn stands(&self) -> Result<Stand, String> {
        let r = self.ready()?;
        self.known(&r)?;
        let all = self.look(&r, 41)?;
        Ok((self.goals.iter().zip(all))
            .map(|(g, v)| {
                (g.fs(41).into_iter().zip(v)).fold((f64::NEG_INFINITY, 0.0), |w, (f, v)| {
                    if v > w.0 {
                        (v, f)
                    } else {
                        w
                    }
                })
            })
            .collect())
    }

    /// The goal kept worst, weighed: at or under 0 all are kept.
    fn worst(&self, n: usize) -> f64 {
        let Ok(all) = self.ready().and_then(|r| self.look(&r, n)) else {
            return 1e6;
        };
        (self.goals.iter().zip(all))
            .filter(|(g, _)| g.weight > 0.0)
            .flat_map(|(g, v)| {
                v.into_iter()
                    .map(|v| v / g.what.scale() * g.weight)
                    .collect::<Vec<_>>()
            })
            .fold(f64::NEG_INFINITY, f64::max)
    }

    /// Every value that has a range moved to where the goals are kept, and
    /// then with the most to spare. `told` gets how far it is.
    pub fn tune(&self, stop: &AtomicBool, told: &(dyn Fn(f64) + Sync)) -> Result<Circuit, String> {
        let knobs = self.knobs();
        if knobs.is_empty() {
            return Err("Nothing may be tuned: give a value a range, such as 2.2[1..5].".into());
        }
        if self.goals.iter().all(|g| g.weight <= 0.0) {
            return Err("There is no goal.".into());
        }
        let r = self.ready()?;
        self.known(&r)?;
        self.look(&r, 3)?;
        const N: usize = 13;
        // Each between its ends whatever x is; by ratio where it can be.
        let put = |x: &[f64]| -> Circuit {
            let v: Vec<f64> = (x.iter().zip(&knobs))
                .map(|(x, (_, _, [a, b]))| {
                    let u = (1.0 + x.sin()) / 2.0;
                    if *a > 0.0 {
                        a * (b / a).powf(u)
                    } else {
                        a + (b - a) * u
                    }
                })
                .collect();
            let mut c = self.clone();
            c.set(&v);
            c
        };
        let back: Vec<f64> = (knobs.iter())
            .map(|(_, v, [a, b])| {
                let v = v.clamp(*a, *b);
                let u = if *a > 0.0 {
                    (v / a).ln() / (b / a).ln()
                } else {
                    (v - a) / (b - a)
                };
                // (At an end nothing would pull it off.)
                (2.0 * u.clamp(0.01, 0.99) - 1.0).asin()
            })
            .collect();
        let miss = |x: &[f64], spare: f64| -> Vec<f64> {
            let c = put(x);
            let Ok(all) = c.ready().and_then(|r| c.look(&r, N)) else {
                return vec![1e3; N * self.goals.len()];
            };
            (self.goals.iter().zip(all))
                .flat_map(|(g, v)| {
                    let k = g.weight / g.what.scale();
                    v.into_iter()
                        .map(move |v| (v * k + spare * f64::from(u8::from(k > 0.0))).max(0.0))
                })
                .collect()
        };
        let halted = || stop.load(Ordering::Relaxed);
        let from = |x: Vec<f64>, spare: f64, rounds: usize| {
            let mut x = x;
            // (In short runs, to stop in between.)
            for _ in 0..rounds.div_ceil(6) {
                if halted() || miss(&x, spare).iter().all(|v| *v == 0.0) {
                    break;
                }
                x = crate::coupler::least_squares(&|x| miss(x, spare), x, 6);
            }
            let w = put(&x).worst(2 * N - 1);
            (w, x)
        };
        let start = (self.worst(2 * N - 1), back.clone());
        let mut best = from(back, 0.0, 24);
        if start.0 < best.0 {
            best = start;
        }
        told(best.0);
        if best.0 > 0.0 && !halted() {
            let seeds: Vec<f64> = (0..48).map(f64::from).collect();
            let mut tries: Vec<(f64, Vec<f64>)> = many(&seeds, |s| {
                let mut d = Dice(0x2545_F491_4F6C_DD1D ^ ((s as u64 + 1) << 32));
                (0..7).for_each(|_| {
                    d.next();
                });
                // The better of a few places, then downhill.
                (0..8)
                    .map(|_| {
                        let x: Vec<f64> = knobs.iter().map(|_| d.next() * PI / 2.0).collect();
                        let m = miss(&x, 0.0).iter().map(|v| v * v).sum::<f64>();
                        (m, x)
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map_or((1e6, Vec::new()), |(_, x)| from(x, 0.0, 12))
            });
            tries.push(best);
            tries.sort_by(|a, b| a.0.total_cmp(&b.0));
            tries.truncate(4);
            best = tries[0].clone();
            told(best.0);
            let four: Vec<f64> = (0..tries.len()).map(|i| i as f64).collect();
            let tries = &tries;
            for t in many_few(&four, |i| from(tries[i as usize].1.clone(), 0.0, 42)) {
                if t.0 < best.0 {
                    best = t;
                }
            }
            told(best.0);
        }
        // More to spare, as long as there is some to be had.
        let mut step = 1.0;
        while step > 0.04 && !halted() {
            let t = from(best.1.clone(), step - best.0, 12);
            if t.0 < best.0 - 0.01 {
                best = t;
                told(best.0);
            } else {
                step /= 2.5;
            }
        }
        Ok(put(&best.1))
    }

    /// Lumped parts at values that are sold (E24), those with a range only.
    pub fn sold(&self) -> Circuit {
        let mut c = self.clone();
        for p in &mut c.parts {
            if matches!(p.kind, Kind::R | Kind::L | Kind::C) {
                let v = &mut p.vals[0];
                if let (Num::Is(x), Some(_)) = (&v.n, v.range) {
                    v.n = Num::Is(crate::divider::e24(*x));
                }
            }
        }
        let used: Vec<String> = (c.parts.iter())
            .filter(|p| matches!(p.kind, Kind::R | Kind::L | Kind::C))
            .filter_map(|p| match &p.vals[0].n {
                Num::Of(k, n) if *k == 1.0 => Some(n.clone()),
                _ => None,
            })
            .collect();
        for (n, v) in &mut c.vars {
            if let (Num::Is(x), true, true) = (&v.n, v.range.is_some(), used.contains(n)) {
                v.n = Num::Is(crate::divider::e24(*x));
            }
        }
        c
    }

    /// Made `n` times, everything off by up to what `spread` and the values
    /// themselves say.
    pub fn yields(&self, n: usize) -> Result<Yield, String> {
        let r = self.ready()?;
        self.known(&r)?;
        let fs = spread_out(self.lo, self.hi, 81.min(self.points.max(2)));
        let slow = self.plots.iter().any(Measure::slow);
        let made: Vec<f64> = (0..n).map(|i| i as f64).collect();
        type One = (Vec<bool>, Vec<Vec<f64>>);
        let all: Vec<One> = many(&made, |i| -> Result<One, String> {
            let mut d = Dice(0x9E37_79B9_7F4A_7C15 ^ ((i as u64 + 1) << 24));
            (0..7).for_each(|_| {
                d.next();
            });
            let mut known: HashMap<String, f64> = HashMap::new();
            let mut off = |w: &str| *known.entry(w.into()).or_insert_with(|| d.next());
            let r = Ready::new(self, Some(&mut off))?;
            let ok = (self.look(&r, 13)?.iter())
                .map(|v| v.iter().all(|v| *v <= 1e-9))
                .collect();
            // Curves of the first few hundred.
            let curves = if i < 200.0 && !self.plots.is_empty() {
                let p: Vec<Point> = fs
                    .iter()
                    .map(|f| r.at(*f, slow))
                    .collect::<Result<_, _>>()?;
                self.plots
                    .iter()
                    .map(|m| p.iter().map(|p| m.of(p)).collect())
                    .collect()
            } else {
                Vec::new()
            };
            Ok((ok, curves))
        })
        .into_iter()
        .collect::<Result<_, _>>()?;
        let share = |f: &dyn Fn(&One) -> bool| {
            100.0 * all.iter().filter(|a| f(a)).count() as f64 / n.max(1) as f64
        };
        let goals = (0..self.goals.len()).map(|g| share(&|a| a.0[g])).collect();
        let bands = (0..self.plots.len())
            .map(|m| {
                (0..fs.len())
                    .map(|k| {
                        let mut v: Vec<f64> = (all.iter())
                            .filter_map(|a| Some(a.1.get(m)?[k]))
                            .filter(|v| v.is_finite())
                            .collect();
                        v.sort_by(f64::total_cmp);
                        let at = |q: f64| {
                            let i = (q * v.len().saturating_sub(1) as f64).round() as usize;
                            v.get(i).copied().unwrap_or(f64::NAN)
                        };
                        [at(0.05), at(0.95)]
                    })
                    .collect()
            })
            .collect();
        // Each on its own, as far off as it goes either way.
        let mut each: Vec<String> = Vec::new();
        Ready::new(
            self,
            Some(&mut |w| {
                if !each.iter().any(|e| e == w) {
                    each.push(w.into());
                }
                0.0
            }),
        )?;
        let score = |w: &str, by: f64| -> f64 {
            let Ok(all) = Ready::new(self, Some(&mut |q| if q == w { by } else { 0.0 }))
                .and_then(|r| self.look(&r, 13))
            else {
                return 1e3;
            };
            (self.goals.iter().zip(all))
                .flat_map(|(g, v)| {
                    v.into_iter()
                        .map(|v| v / g.what.scale())
                        .collect::<Vec<_>>()
                })
                .fold(-1e6, f64::max)
        };
        let base = score("", 0.0);
        let mut most: Vec<(String, f64)> = if self.goals.is_empty() {
            Vec::new()
        } else {
            (each.into_iter())
                .map(|w| {
                    let d = score(&w, 1.0).max(score(&w, -1.0)) - base;
                    (w, d)
                })
                .filter(|w| w.1 > 1e-3)
                .collect()
        };
        most.sort_by(|a, b| b.1.total_cmp(&a.1));
        Ok(Yield {
            n,
            all: share(&|a| a.0.iter().all(|v| *v)),
            goals,
            fs,
            bands,
            most,
        })
    }
}

/// As `many`, for a few long ones.
fn many_few<T: Send>(x: &[f64], f: impl Fn(f64) -> T + Sync) -> Vec<T> {
    std::thread::scope(|s| {
        let jobs: Vec<_> = (x.iter())
            .map(|x| {
                let (f, x) = (&f, *x);
                s.spawn(move || f(x))
            })
            .collect();
        jobs.into_iter()
            .map(|j| match j.join() {
                Ok(v) => v,
                Err(e) => std::panic::resume_unwind(e),
            })
            .collect()
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Yield {
    pub n: usize,
    /// % that keep every goal, and each goal.
    pub all: f64,
    pub goals: Vec<f64>,
    /// By plot, where nine in ten are, at `fs`.
    pub fs: Vec<f64>,
    pub bands: Vec<Vec<[f64; 2]>>,
    /// What costs most when it alone is off, and how much (as dB).
    pub most: Vec<(String, f64)>,
}

/// To begin with: a name, what it is, its text.
pub const EXAMPLES: [(&str, &str, &str); 4] = [
    (
        "Low-pass filter",
        "Five lumped parts, 2 GHz",
        "sweep 0.1 6 201
var La 5[1..20]
var Ca 1.5[0.3..6]
port P1 z=50 at=4,8,0
l L1 l=La q=60 at=4,8,0
c C1 c=Ca q=300 at=8,8,1
ground G1 at=8,12,0
l L2 l=7[1..20] q=60 at=8,8,0
c C2 c=Ca q=300 at=12,8,1
ground G2 at=12,12,0
l L3 l=La q=60 at=12,8,0
port P2 z=50 at=16,8,2
goal dB(S11) < -15 from 0.1 to 2
goal dB(S21) < -30 from 4.5 to 6
plot dB(S21)
plot dB(S11)",
    ),
    (
        "Splitter",
        "Wilkinson in two steps, 2 to 6 GHz, isolated outputs",
        "sweep 1 8 201
var Za 85[50..120]
var Zb 60[45..100]
port P1 z=50 at=2,8,0
wire 2 8 4 8
wire 4 4 4 12
line T1 z=Za deg=90 f=4 at=4,4,0
line T2 z=Za deg=90 f=4 at=4,12,0
wire 8 4 11 4
wire 8 12 11 12
wire 9 4 9 6
wire 9 10 9 12
r R1 r=100[50..500] at=9,6,1
line T3 z=Zb deg=90 f=4 at=11,4,0
line T4 z=Zb deg=90 f=4 at=11,12,0
wire 15 4 20 4
wire 15 12 20 12
wire 16 4 16 6
wire 16 10 16 12
r R2 r=200[50..500] at=16,6,1
port P2 z=50 at=20,4,2
port P3 z=50 at=20,12,2
goal dB(S11) < -18 from 2 to 6
goal dB(S22) < -18 from 2 to 6
goal dB(S32) < -20 from 2 to 6
plot dB(S21)
plot dB(S11)
plot dB(S22)
plot dB(S32)",
    ),
    (
        "90° hybrid",
        "Branch-line on the laminate, 4 GHz",
        "sweep 2 6 201
var Wa 1.7[0.8..3]
var La 11[8..14]
var Wb 1.1[0.5..2]
var Lb 11[8..14]
port P1 z=50 at=2,4,0
port P2 z=50 at=14,4,2
port P3 z=50 at=14,12,2
port P4 z=50 at=2,12,0
wire 2 4 6 4
wire 10 4 14 4
wire 2 12 6 12
wire 10 12 14 12
strip M1 w=Wa l=La at=6,4,0
strip M2 w=Wa l=La at=6,12,0
wire 5 4 5 6
wire 5 10 5 12
strip M3 w=Wb l=Lb at=5,6,1
wire 11 4 11 6
wire 11 10 11 12
strip M4 w=Wb l=Lb at=11,6,1
goal dB(S11) < -20 from 3.85 to 4.15
goal dB(S41) < -20 from 3.85 to 4.15
goal dB(S21)-dB(S31) = 0 +- 0.4 from 3.85 to 4.15
goal ang(S21)-ang(S31) = 90 +- 2 from 3.85 to 4.15
plot dB(S11)
plot dB(S21)
plot dB(S31)
plot dB(S41)",
    ),
    (
        "Open-stub match",
        "A 20 - j30 ohm load to 50 ohm with strips, 3.8 to 4.2 GHz",
        "sweep 2 6 201
port P1 z=50 at=4,8,0
wire 4 8 6 8
stub S1 w=1.1 l=6[1..20] at=6,8,3
wire 6 8 11 8
strip M1 w=1.1 l=6[1..24] at=11,8,0
wire 15 8 16 8
c C1 c=1.326 at=16,8,0
r R1 r=20 at=20,8,1
ground G1 at=20,12,0
goal dB(S11) < -14 from 3.8 to 4.2
plot dB(S11)",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn of(t: &str) -> Circuit {
        Circuit::parse(t, None).unwrap()
    }

    fn close(a: c64, b: [f64; 2]) -> bool {
        (a - wave(b[0], b[1])).norm() < 1e-6
    }

    /// Against what each is on paper.
    #[test]
    fn known_circuits() {
        // 50 ohm across the way: -1/3 back, 2/3 on.
        let c = of("port P1 a\nport P2 a\nr R1 a 0 r=50\nsweep 1 2 2");
        let p = &c.swept().unwrap()[0];
        assert!(close(p.s(1, 1), [-1.0 / 3.0, 0.0]) && close(p.s(2, 1), [2.0 / 3.0, 0.0]));
        // 1 nH and 1 pF at 5 GHz: j31.4159 along, j31.4159 mS across.
        let c = of("port P1 a\nport P2 b\nl L1 a b l=1\nc C1 b 0 c=1");
        let p = c.ready().unwrap().at(5.0, false).unwrap();
        let (x, y) = (10.0 * PI, 0.01 * PI);
        let zin = wave(0.0, x) + wave(1.0, 0.0) / wave(0.02, y);
        let g = (zin - wave(50.0, 0.0)) / (zin + wave(50.0, 0.0));
        assert!((p.s(1, 1) - g).norm() < 1e-9);
        // A quarter wave turns 100 into 25 ohm; half of one is not there
        // (where admittances would not be finite).
        let c = of("port P1 a\nline T1 a b z=50 deg=90 f=2\nr R1 b 0 r=100\nplot re(Z11)");
        let r = c.ready().unwrap();
        for (f, z) in [(2.0, 25.0), (4.0, 100.0)] {
            let v = c.plots[0].of(&r.at(f, false).unwrap());
            assert!((v - z).abs() < 1e-6, "{v}");
        }
        // 1.8 ns of line.
        let c = of("port P1 a\nport P2 b\nline T1 a b deg=360 f=2");
        let v = c
            .ready()
            .unwrap()
            .at(1.234, true)
            .unwrap()
            .get(Fun::Delay, 2, 1);
        assert!((v - 500.0).abs() < 1e-3, "{v}");
        // Coupled quarter waves: C back, nothing at the far end of the
        // other, in quadrature.
        let c = of("port P1 a\nport P2 b\nport P3 c\nport P4 d\n\
                    pair K1 a b c d ze=86.602540378 zo=28.867513459 f=3");
        let p = c.ready().unwrap().at(3.0, false).unwrap();
        assert!(close(p.s(1, 1), [0.0, 0.0]) && close(p.s(4, 1), [0.0, 0.0]));
        assert!(close(p.s(3, 1), [0.5, 0.0]), "{:?}", p.s(3, 1));
        assert!(close(p.s(2, 1), [0.0, -(0.75f64.sqrt())]));
        // Two to one in turns, four to one in ohm; and a pair as one port.
        let c = of("port P1 a z=200\nport2 P2 b c z=50\ncoil X1 a 0 b c n=2");
        let p = c.ready().unwrap().at(1.0, false).unwrap();
        assert!(
            p.s(1, 1).norm() < 1e-6 && close(p.s(2, 1), [1.0, 0.0]),
            "{:?}",
            p.s
        );
        let t = crate::touchstone::parse(&c.touchstone(&c.swept().unwrap()), 2).unwrap();
        assert!(
            (t.z_ref, (t.s[0][0].re * 1e6).round()) == (200.0, 6e5),
            "{:?}",
            t.s[0]
        );
        // An amplifier goes one way.
        let c = of("port P1 a\nport P2 b\namp A1 a b gain=20");
        let p = c.ready().unwrap().at(1.0, false).unwrap();
        assert!(close(p.s(2, 1), [10.0, 0.0]) && close(p.s(1, 2), [0.0, 0.0]));
    }

    /// The strips are the field solver's.
    #[test]
    fn strips_are_the_laminates() {
        let c = Circuit::default();
        let l = Laminate::of(c.sub).unwrap();
        for w in [0.2, 0.7, 1.13, 3.1] {
            let (t, [z, e, a, _]) = (c.sub.line(w).unwrap(), l.one(w));
            assert!((z / t.z0 - 1.0).abs() < 4e-3, "{w}: {z} {}", t.z0);
            assert!((e / t.eeff - 1.0).abs() < 4e-3, "{w}: {e} {}", t.eeff);
            assert!((a * 2.0 * t.z0 / t.r_ghz - 1.0).abs() < 0.03);
        }
        const MIL: f64 = 39.370_078_74;
        for (w, s) in [(0.9, 0.11), (1.4, 0.35)] {
            let p = crate::field::pair(&c.sub.geometry(), w * MIL, s * MIL).unwrap();
            let t = l.two(w, s).unwrap();
            assert!((t[0] / p.z_even - 1.0).abs() < 0.01, "{t:?} {p:?}");
            assert!((t[1] / p.z_odd - 1.0).abs() < 0.01, "{t:?} {p:?}");
        }
    }

    /// Text, drawing and back are one circuit; tuned, each example keeps
    /// its goals, and none gives out more than goes in.
    #[test]
    fn examples_do_what_they_say() {
        for (n, _, t) in EXAMPLES {
            let c = of(t);
            assert_eq!(of(&c.text()), c, "{n}");
            let stop = AtomicBool::new(false);
            let c = c.tune(&stop, &|_| ()).unwrap();
            let s = c.stands().unwrap();
            assert!(s.iter().all(|s| s.0 <= 0.0), "{n}: {s:?}\n{}", c.text());
            for p in c.swept().unwrap() {
                for j in 1..=p.n {
                    let out: f64 = (1..=p.n).map(|i| p.s(i, j).norm_sqr()).sum();
                    assert!(out < 1.0 + 1e-6, "{n} {} GHz: {out}", p.f);
                }
            }
            // And in a file, the same.
            let p = c.swept().unwrap();
            let t = crate::touchstone::parse(&c.touchstone(&p), p[0].n).unwrap();
            for (a, b) in p.iter().zip(&t.s) {
                for (a, b) in a.s.iter().zip(b) {
                    assert!((a - wave(b.re, b.im)).norm() < 1e-8);
                }
            }
            let y = c.yields(200).unwrap();
            assert!(y.all > 20.0 && !y.most.is_empty(), "{n}: {y:?}");
        }
    }

    #[test]
    fn what_is_drawn_is_joined() {
        // A crossing is no joint, an end on a wire is; names join.
        let c = of(
            "port P1 at=0,0,0\nwire 0 0 8 0\nwire 4 -2 4 2\nwire 6 0 6 4\n\
                    r R1 at=6,4,0\nr R2 at=4,2,1\nlabel 10 4 x\nport P2 at=20,20,0\nlabel 20 20 x",
        );
        let n = |p: &str| &c.parts.iter().find(|q| q.name == p).unwrap().nodes;
        assert_eq!(n("P1")[0], n("R1")[0]);
        assert_ne!(n("P1")[0], n("R2")[0]);
        assert_eq!((n("R1")[1].as_str(), n("P2")[0].as_str()), ("x", "x"));
        // Only a text: drawn, the same.
        let mut c = of("port P1 a\nport P2 b\nl L1 a b\nc C1 b 0");
        let was = c.ready().unwrap().at(2.0, false).unwrap().s;
        c.lay();
        assert_eq!(c.ready().unwrap().at(2.0, false).unwrap().s, was);
    }

    #[test]
    fn measures_and_goals_read() {
        for t in [
            "dB(S21)",
            "ang(S21)-ang(S31)",
            "dB(S(10,2))+dB(S(1,2))",
            "k",
            "re(Z11)",
        ] {
            assert!(Measure::parse(t).is_ok(), "{t}");
        }
        for t in ["", "S21", "dB(S2)", "dB(S21)dB(S11)", "dB(S01)"] {
            assert!(Measure::parse(t).is_err(), "{t}");
        }
        let g = Goal::parse("ang(S21)-ang(S31) = -170 +- 5 from 1 to 2 weight 3").unwrap();
        assert_eq!(Goal::parse(&g.text()).unwrap(), g);
        assert!((g.short(178.0) - 7.0).abs() < 1e-9);
        assert!(Goal::parse("dB(S11) < -10").is_err());
    }
}
